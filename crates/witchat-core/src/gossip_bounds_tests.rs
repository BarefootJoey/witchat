//! Exact edges of the gossip store: freshness, replacement, restore caps,
//! the request cursor, ask and answer rate limits, and the counters.

use super::*;
use witchat_crypto::Identity;
use witchat_protocol::packet::now_millis;
use witchat_protocol::Prekey;

fn typed(ty: MessageType, payload: Vec<u8>, ts: u64) -> Packet {
    let mut packet = Packet::new(ty as u8, [7; 8], payload);
    packet.timestamp = ts;
    packet
}

fn bundle(owner: u8, generated_at: u64, ts: u64) -> Packet {
    let bundle = PrekeyBundle {
        noise_static: [owner; 32],
        prekeys: vec![Prekey { id: 1, public: [1; 32] }],
        generated_at,
        signature: [0; 64],
    };
    typed(MessageType::PrekeyBundle, bundle.encode().unwrap(), ts)
}

#[test]
fn constants_match_ios() {
    assert_eq!(GROUP_MESSAGE_BYTE_BUDGET, 4_194_304);
    assert_eq!(BUNDLE_MAX_AGE_MS, 86_400_000);
}

#[test]
fn freshness_edges() {
    let now = 10_000_000;
    let at = |ts| typed(MessageType::Message, vec![1], ts);
    assert!(Gossip::fresh(&at(now + MAX_FUTURE_MS), now, MAX_AGE_MS), "the future bound is inclusive");
    assert!(!Gossip::fresh(&at(now + MAX_FUTURE_MS + 1), now, MAX_AGE_MS));
    assert!(Gossip::fresh(&at(now - MAX_AGE_MS), now, MAX_AGE_MS), "the age bound is inclusive");
    assert!(!Gossip::fresh(&at(now - MAX_AGE_MS - 1), now, MAX_AGE_MS));
    // A clock younger than the window: nothing can be too old, and nothing underflows.
    assert!(Gossip::fresh(&at(0), 1_000, MAX_AGE_MS));
}

#[test]
fn stale_group_messages_bundles_and_fragments_are_not_kept() {
    let now = now_millis();
    let mut gossip = Gossip::default();
    gossip.seen(&typed(MessageType::GroupMessage, vec![1], now - PUBLIC_MESSAGE_MAX_AGE_MS - 1), now);
    gossip.seen(&bundle(1, 1, now - BUNDLE_MAX_AGE_MS - 1), now);
    gossip.seen(&typed(MessageType::Fragment, vec![2; 16], now - MAX_AGE_MS - 1), now);
    assert_eq!((gossip.group_messages.len(), gossip.bundles.len(), gossip.fragments.len()), (0, 0, 0));
    gossip.seen(&typed(MessageType::GroupMessage, vec![1], now), now);
    gossip.seen(&bundle(1, 1, now), now);
    gossip.seen(&typed(MessageType::Fragment, vec![2; 16], now), now);
    assert_eq!((gossip.group_messages.len(), gossip.bundles.len(), gossip.fragments.len()), (1, 1, 1));
}

/// iOS `isGossipServedPayloadType` (upstream #2440): a fragment is held for
/// sync only when the type in its header (byte 12) is one sync serves.
#[test]
fn only_fragments_of_gossip_served_types_are_kept() {
    let now = now_millis();
    let piece = |carried: u8| {
        let mut payload = vec![7; 16];
        payload[12] = carried;
        typed(MessageType::Fragment, payload, now)
    };
    let mut gossip = Gossip::default();
    for carried in [0x03, 0x11, 0x21, 0x29, 0x2C, 0xEE] {
        gossip.seen(&piece(carried), now);
    }
    gossip.seen(&typed(MessageType::Fragment, vec![2; 12], now), now);
    assert_eq!(gossip.fragments.len(), 0, "leave, noise, sync, voice, announce v2, unknown, no header");
    gossip.seen(&piece(MessageType::FileTransfer as u8), now);
    assert_eq!(gossip.fragments.len(), 1, "a file piece is served");
}

#[test]
fn an_announce_is_replaced_only_by_one_as_new_or_newer() {
    let now = now_millis();
    let mut gossip = Gossip::default();
    let announce = |ts, payload: u8| typed(MessageType::Announce, vec![payload], ts);
    gossip.seen(&announce(now - 10, 1), now);
    gossip.seen(&announce(now - 11, 2), now);
    assert_eq!(gossip.announces.values().next().unwrap().payload, [1], "an older announce is ignored");
    gossip.seen(&announce(now - 10, 3), now);
    assert_eq!(gossip.announces.values().next().unwrap().payload, [3], "the same time replaces");
    gossip.forget_peer(&[7; 8]);
    assert!(gossip.announces.is_empty());
}

#[test]
fn a_bundle_is_replaced_only_by_a_newer_one_and_owners_are_capped() {
    let now = now_millis();
    let mut gossip = Gossip::default();
    let held = |g: &Gossip| PrekeyBundle::decode(&g.bundles[&[1; 32]].payload).unwrap().generated_at;
    gossip.seen(&bundle(1, 10, now - 10), now);
    gossip.seen(&bundle(1, 11, now - 10), now);
    assert_eq!(held(&gossip), 10, "the same packet time keeps the held bundle");
    gossip.seen(&bundle(1, 12, now - 11), now);
    assert_eq!(held(&gossip), 10, "an older packet keeps the held bundle");
    gossip.seen(&bundle(1, 13, now - 9), now);
    assert_eq!(held(&gossip), 13);

    for owner in 2..=u8::try_from(BUNDLE_CAP).unwrap() {
        gossip.seen(&bundle(owner, 1, now), now);
    }
    assert_eq!(gossip.bundles.len(), BUNDLE_CAP);
    gossip.seen(&bundle(250, 1, now), now);
    assert_eq!(gossip.bundles.len(), BUNDLE_CAP, "a new owner past the cap is refused");
    gossip.seen(&bundle(1, 14, now), now);
    assert_eq!(held(&gossip), 14, "a held owner still updates at the cap");
}

#[test]
fn restore_fills_the_public_byte_budget_exactly_and_no_further() {
    let now = now_millis();
    let half = MESSAGE_BYTE_BUDGET / 2;
    let public = |fill: u8, len, ts| typed(MessageType::Message, vec![fill; len], ts);

    let mut gossip = Gossip::default();
    let exact = vec![public(1, half, now - 2), public(2, half, now - 1)];
    assert!(!gossip.restore_public(exact, now), "two halves fit, nothing dropped");
    assert_eq!(gossip.messages.len(), 2);

    let mut gossip = Gossip::default();
    assert!(
        !gossip.restore_public(vec![public(1, MESSAGE_BYTE_BUDGET, now)], now),
        "one packet the size of the budget fits"
    );

    let mut gossip = Gossip::default();
    let over = vec![public(1, half + 1, now - 2), public(2, half + 1, now - 1)];
    assert!(gossip.restore_public(over, now), "the older one is dropped");
    assert_eq!(gossip.messages.back().unwrap().1.payload[0], 2);
}

#[test]
fn restore_caps_the_public_message_count() {
    let now = now_millis();
    let packets: Vec<Packet> = (0..=MESSAGE_CAP as u64)
        .map(|i| typed(MessageType::Message, i.to_be_bytes().to_vec(), now - 10_000 + i))
        .collect();
    let mut gossip = Gossip::default();
    assert!(gossip.restore_public(packets, now), "one over the cap is dropped and reported");
    assert_eq!(gossip.messages.len(), MESSAGE_CAP);
    assert_eq!(gossip.messages.front().unwrap().1.payload, 1u64.to_be_bytes(), "the oldest goes");
}

/// Upstream #2320: group messages are memory only. One an older build
/// archived is dropped on restore, and the rewrite leaves the public ones.
#[test]
fn restore_purges_archived_group_messages() {
    let now = now_millis();
    let packets = vec![
        typed(MessageType::GroupMessage, vec![1; 40], now - 2),
        typed(MessageType::Message, b"hi".to_vec(), now - 1),
    ];
    let mut gossip = Gossip::default();
    assert!(gossip.restore_public(packets, now), "a group message is dropped and the file rewritten");
    assert_eq!((gossip.messages.len(), gossip.group_messages.len()), (1, 0));
    let archive = gossip.take_public_archive().expect("rewrite due");
    assert_eq!(archive.len(), 1);
    assert_eq!(Packet::decode(&archive[0]).unwrap().type_id, MessageType::Message as u8);
}

/// A live group message is held for sync but never written, and its
/// arrival or expiry is no reason to rewrite the file.
#[test]
fn group_messages_never_reach_the_archive() {
    let now = now_millis();
    let mut gossip = Gossip::default();
    gossip.seen(&typed(MessageType::GroupMessage, vec![1; 40], now), now);
    assert_eq!(gossip.group_messages.len(), 1);
    assert!(gossip.take_public_archive().is_none(), "nothing to write");
    gossip.prune(now + PUBLIC_MESSAGE_MAX_AGE_MS + 1);
    assert_eq!(gossip.group_messages.len(), 0);
    assert!(gossip.take_public_archive().is_none(), "expiry is no write either");
    gossip.seen(&typed(MessageType::Message, b"hi".to_vec(), now), now);
    gossip.seen(&typed(MessageType::GroupMessage, vec![2; 40], now), now);
    let archive = gossip.take_public_archive().expect("a public line is written");
    assert_eq!(archive.len(), 1);
}

#[test]
fn marking_dirty_brings_the_archive_back() {
    let mut router = MeshRouter::new(Identity::generate("holder"));
    router.remember_public(&typed(MessageType::Message, b"hi".to_vec(), now_millis()));
    assert!(router.take_public_archive().is_some());
    assert!(router.take_public_archive().is_none());
    router.mark_public_dirty();
    assert_eq!(router.take_public_archive().map(|a| a.len()), Some(1));
}

/// `n` packets, newest first, with distinct ids and timestamps.
fn newest_first(n: u64) -> Vec<Packet> {
    (0..n).map(|i| typed(MessageType::Message, i.to_be_bytes().to_vec(), 1_000_000 - i)).collect()
}

#[test]
fn the_cursor_is_set_only_when_the_filter_overflows() {
    let few = newest_first(3);
    let refs: Vec<&Packet> = few.iter().collect();
    assert_eq!(request(&refs, 1, true).since, None, "everything fit");
    assert_eq!(request(&[], 1, true).since, None);

    let many = newest_first(2_000);
    let refs: Vec<&Packet> = many.iter().collect();
    let ask = request(&refs, 1, true);
    let included = gcs::build(
        &refs
            .iter()
            .take(gcs::estimate_max_elements(GCS_MAX_BYTES, gcs::derive_p(GCS_FPR)))
            .map(|p| gcs::packet_id(p))
            .collect::<Vec<_>>(),
        GCS_MAX_BYTES,
        GCS_FPR,
    )
    .included;
    assert!(included > 0 && included < many.len());
    assert_eq!(ask.since, Some(many[included - 1].timestamp), "the oldest packet that fit");
    assert_eq!(request(&refs, 1, false).since, None, "no cursor was asked for");
}

#[test]
fn a_fragment_ask_carries_the_stalled_ids() {
    let mut gossip = Gossip::default();
    let ids = vec![[3; 8], [4; 8]];
    assert_eq!(gossip.ask_fragments(now_millis(), Some(ids.clone())).fragment_ids, Some(ids));
    assert_eq!(gossip.ask_fragments(now_millis(), None).fragment_ids, None);
}

#[test]
fn answers_reopen_only_after_the_full_window() {
    let mut gossip = Gossip::default();
    let start = Instant::now();
    assert!((0..ANSWERS_PER_WINDOW).all(|_| gossip.may_answer("p", start)));
    assert!(!gossip.may_answer("p", start + ANSWER_WINDOW), "the window is inclusive");
    assert!(gossip.may_answer("p", start + ANSWER_WINDOW + Duration::from_millis(1)));
    assert!(gossip.may_answer("q", start), "per peer");
}

#[test]
fn asks_reopen_exactly_after_the_interval() {
    let mut asked = HashMap::new();
    let start = Instant::now();
    assert!(due(&mut asked, "p", start, ASK_EVERY));
    assert!(!due(&mut asked, "p", start + ASK_EVERY - Duration::from_millis(1), ASK_EVERY));
    assert!(due(&mut asked, "p", start + ASK_EVERY, ASK_EVERY), "due at the interval");
    assert!(!due(&mut asked, "p", start + ASK_EVERY, ASK_EVERY), "stamped by the last ask");
    assert!(due(&mut asked, "q", start, ASK_EVERY));
}

#[test]
fn each_round_asks_a_neighbor_once_and_counts_it() {
    let mut asker = MeshRouter::new(Identity::generate("asker"));
    let peer = MeshRouter::new(Identity::generate("peer")).local_peer_id();
    assert!(asker.maybe_request_sync(&peer).is_some());
    assert!(asker.maybe_request_sync(&peer).is_none());
    assert!(asker.maybe_request_prekey_sync(&peer).is_some());
    assert!(asker.maybe_request_prekey_sync(&peer).is_none());
    assert!(asker.maybe_request_fragment_sync(&peer).is_some());
    assert!(asker.maybe_request_fragment_sync(&peer).is_none());
    assert_eq!(asker.sync_stats().asked, 3);
}

#[test]
fn announces_held_by_the_asker_or_too_old_to_offer_are_not_sent() {
    let now = now_millis();
    let mut gossip = Gossip::default();
    let offered = typed(MessageType::Announce, vec![1], now);
    let mut stale = typed(MessageType::Announce, vec![2], now - ANNOUNCE_FRESH_MS - 1);
    stale.sender_id = [8; 8];
    gossip.seen(&offered, now);
    gossip.seen(&stale, now);
    assert_eq!(gossip.announces.len(), 2, "both still held for the 15 min window");
    let all = RequestSync { types: Some(1 << sync_bit(MessageType::Announce).unwrap()), ..RequestSync::empty_ask() };
    let sent = gossip.answer(&all, now);
    assert_eq!(sent.iter().map(|p| p.payload.clone()).collect::<Vec<_>>(), vec![vec![1]]);
    let holds = RequestSync { types: all.types, ..request(&[&offered], 0, false) };
    assert!(gossip.answer(&holds, now).is_empty());
}

/// `holder` knows `asker`, and `asker` sees `holder` as a direct neighbor.
fn linked() -> (MeshRouter, MeshRouter) {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let mut asker = MeshRouter::new(Identity::generate("asker"));
    holder.ingest_packet(asker.build_announce().unwrap());
    asker.ingest_packet(holder.build_announce().unwrap());
    (holder, asker)
}

#[test]
fn a_stalled_stream_is_asked_of_every_neighbor() {
    let (holder, mut asker) = linked();
    let mut message = Packet::new(MessageType::Message as u8, holder.identity.sender_id(), vec![0x5a; 400]);
    message.payload.iter_mut().enumerate().for_each(|(i, b)| *b = u8::try_from(i * 37 % 251).unwrap());
    let pieces = witchat_protocol::split_packet(&message, Some(64)).unwrap();
    for piece in &pieces[1..] {
        asker.ingest_packet(piece.clone());
    }
    assert!(asker.resync_fragments_at(Instant::now()).is_empty(), "not stalled yet");
    let asks = asker.resync_fragments_at(Instant::now() + FRAGMENT_STALL);
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].recipient_id, holder.local_peer_id().routing_bytes());
    let ask = RequestSync::decode(&asks[0].payload).unwrap();
    assert_eq!(ask.fragment_ids, Some(vec![pieces[0].payload[..8].try_into().unwrap()]));
}

#[test]
fn an_unsigned_request_counts_a_drop_and_a_genuine_one_does_not() {
    let (mut holder, mut asker) = linked();
    let unsigned_drops = |r: &MeshRouter| r.stats().drops.get("sync request unsigned").copied().unwrap_or(0);
    let ask = asker.build_request_sync(&holder.local_peer_id()).unwrap();
    let mut out = Ingest::default();
    holder.handle_request_sync(&asker.local_peer_id(), &ask, &mut out);
    assert_eq!(unsigned_drops(&holder), 0);
    let mut unsigned = ask;
    unsigned.signature = None;
    holder.handle_request_sync(&asker.local_peer_id(), &unsigned, &mut Ingest::default());
    assert_eq!(unsigned_drops(&holder), 1);
}

#[test]
fn the_sent_counter_and_held_counts_follow_the_store() {
    let (mut holder, mut asker) = linked();
    let now = now_millis();
    for i in 0..3u8 {
        holder.remember_public(&typed(MessageType::Message, vec![i], now - u64::from(i)));
    }
    holder.post_board("notice", "", false, Duration::from_secs(600)).unwrap();
    let stats = holder.sync_stats();
    assert_eq!((stats.held_announces, stats.held_boards), (1, 1));

    let mut ask = RequestSync::empty_ask();
    ask.types = Some(core_types() | sync_bit(MessageType::BoardPost).map_or(0, |bit| 1 << bit));
    let ask = asker.sync_packet(&holder.local_peer_id(), ask).unwrap();
    let mut out = Ingest::default();
    holder.handle_request_sync(&asker.local_peer_id(), &ask, &mut out);
    let replies = out.outbox.iter().filter(|p| p.type_id != MessageType::RequestSync as u8).count();
    assert_eq!(replies, 5, "the asker's announce, three messages and the notice");
    assert_eq!(holder.sync_stats().sent, 5);
}

#[test]
fn board_replies_honour_since_and_the_filter() {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    holder.post_board("notice", "", false, Duration::from_secs(600)).unwrap();
    let now = now_millis();
    let post = holder.board.sync_packets().next().unwrap().clone();
    let types = Some(sync_bit(MessageType::BoardPost).map_or(0, |bit| 1 << bit));
    let all = RequestSync { types, ..RequestSync::empty_ask() };
    assert_eq!(holder.board_replies(&all, now).len(), 1);
    let at = RequestSync { since: Some(post.timestamp), ..all.clone() };
    assert_eq!(holder.board_replies(&at, now).len(), 1, "since is inclusive");
    let later = RequestSync { since: Some(post.timestamp + 1), ..all.clone() };
    assert!(holder.board_replies(&later, now).is_empty());
    let holds = RequestSync { types, ..request(&[&post], 0, false) };
    assert!(holder.board_replies(&holds, now).is_empty());
}
