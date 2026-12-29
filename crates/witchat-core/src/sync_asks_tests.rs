//! Sync replies are taken only as answers to our own asks (iOS
//! `RequestSyncManager`, `validatePayload`).

use super::*;
use crate::events::MeshEvent;
use crate::router::Ingest;
use witchat_crypto::{sign_packet, Identity};
use witchat_protocol::split_packet;

fn router(nick: &str) -> MeshRouter {
    MeshRouter::new(Identity::generate(nick))
}

/// Bob knows Alice and Carol by relayed announces. A direct one would
/// make Bob ask its sender for sync at once, as iOS does.
fn bob_knows(alice: &MeshRouter, carol: &MeshRouter) -> MeshRouter {
    let mut bob = router("bob");
    for peer in [alice, carol] {
        let mut relayed = peer.build_announce().unwrap();
        relayed.ttl -= 1;
        assert!(bob.ingest_packet(relayed).outbox.is_empty(), "no ask yet");
    }
    bob
}

/// One of `author`'s `#mesh` lines as a sync answer carries it.
fn replayed_line(author: &MeshRouter, text: &str) -> Packet {
    let mut packet = author.build_public_message(text).unwrap();
    packet.ttl = 0;
    packet.is_rsr = true;
    packet
}

fn lines(ingest: Ingest) -> Vec<String> {
    ingest
        .events
        .into_iter()
        .filter_map(|e| match e {
            MeshEvent::PublicMessage(line) => Some(line.content),
            _ => None,
        })
        .collect()
}

fn ask(bob: &mut MeshRouter, peer: &MeshRouter) {
    assert!(bob.build_request_sync(&peer.local_peer_id()).is_some());
}

#[test]
fn a_sync_reply_is_taken_only_from_a_neighbor_we_asked() {
    let (alice, carol) = (router("alice"), router("carol"));
    let mut bob = bob_knows(&alice, &carol);
    let line = replayed_line(&alice, "from the archive");
    let wire = line.encode(true).unwrap();

    assert!(lines(bob.ingest_via(&wire, Some(&carol.local_peer_id()))).is_empty(), "unasked");
    ask(&mut bob, &alice);
    assert!(lines(bob.ingest_via(&wire, Some(&carol.local_peer_id()))).is_empty(), "asked someone else");
    assert_eq!(bob.stats.drops.get("sync reply refused"), Some(&2));

    ask(&mut bob, &carol);
    let got = lines(bob.ingest_via(&wire, Some(&carol.local_peer_id())));
    assert_eq!(got, ["from the archive"], "a refused copy must not count as seen");
}

#[test]
fn on_a_link_not_yet_bound_the_claimed_sender_must_be_the_one_asked() {
    let (alice, carol) = (router("alice"), router("carol"));
    let mut bob = bob_knows(&alice, &carol);
    ask(&mut bob, &carol);
    let first = replayed_line(&alice, "carol relays alice");
    assert!(lines(bob.ingest_via(&first.encode(true).unwrap(), None)).is_empty());
    let own = replayed_line(&carol, "carol's own line");
    assert_eq!(lines(bob.ingest_via(&own.encode(true).unwrap(), None)), ["carol's own line"]);
}

#[test]
fn a_live_packet_needs_no_ask() {
    let (alice, carol) = (router("alice"), router("carol"));
    let mut bob = bob_knows(&alice, &carol);
    let live = alice.build_public_message("live").unwrap();
    assert_eq!(lines(bob.ingest_via(&live.encode(true).unwrap(), Some(&carol.local_peer_id()))), ["live"]);
}

/// iOS `isPermittedRSRPacket`: even from a peer we asked, only a type sync
/// serves, sent to everyone.
#[test]
fn an_asked_neighbor_may_not_replay_a_type_sync_does_not_serve_or_a_directed_packet() {
    let (alice, carol) = (router("alice"), router("carol"));
    let mut bob = bob_knows(&alice, &carol);
    ask(&mut bob, &carol);
    let via = Some(carol.local_peer_id());

    let mut directed = replayed_line(&alice, "for bob only");
    directed.recipient_id = Some(bob.identity.sender_id());
    assert!(sign_packet(&mut directed, alice.identity.signing_key()));
    assert!(lines(bob.ingest_via(&directed.encode(true).unwrap(), via.as_ref())).is_empty());

    let mut leave = Packet::new(MessageType::Leave as u8, alice.identity.sender_id(), Vec::new());
    leave.is_rsr = true;
    assert!(sign_packet(&mut leave, alice.identity.signing_key()));
    assert!(bob.ingest_via(&leave.encode(true).unwrap(), via.as_ref()).events.is_empty());

    let mut to_everyone = replayed_line(&alice, "to everyone");
    to_everyone.recipient_id = Some([0xff; 8]);
    assert!(sign_packet(&mut to_everyone, alice.identity.signing_key()));
    assert_eq!(lines(bob.ingest_via(&to_everyone.encode(true).unwrap(), via.as_ref())), ["to everyone"]);
    assert_eq!(bob.stats.drops.get("sync reply refused"), Some(&2));
}

fn replayed_pieces(packet: &Packet) -> Vec<Vec<u8>> {
    let parts = split_packet(packet, Some(48)).unwrap();
    assert!(parts.len() > 1);
    parts
        .into_iter()
        .map(|mut piece| {
            piece.ttl = 0;
            piece.is_rsr = true;
            piece.encode(true).unwrap()
        })
        .collect()
}

#[test]
fn replayed_fragments_are_judged_by_the_type_they_carry_and_the_whole_again() {
    let (alice, carol) = (router("alice"), router("carol"));
    let mut bob = bob_knows(&alice, &carol);
    let via = carol.local_peer_id();
    let line = alice.build_public_message(&"a long archived line ".repeat(6)).unwrap();

    let unasked: Vec<String> =
        replayed_pieces(&line).iter().flat_map(|piece| lines(bob.ingest_via(piece, Some(&via)))).collect();
    assert!(unasked.is_empty());
    assert_eq!(bob.sync_stats().held_fragments, 0, "refused pieces are not kept");

    ask(&mut bob, &carol);
    let asked: Vec<String> =
        replayed_pieces(&line).iter().flat_map(|piece| lines(bob.ingest_via(piece, Some(&via)))).collect();
    assert_eq!(asked.len(), 1);

    // A served-type fragment train whose inner packet is not one sync may serve.
    let mut directed = alice.build_public_message(&"a long private-looking line ".repeat(6)).unwrap();
    directed.recipient_id = Some(bob.identity.sender_id());
    assert!(sign_packet(&mut directed, alice.identity.signing_key()));
    let refused_before = bob.stats.drops.get("sync reply refused").copied().unwrap_or(0);
    let whole: Vec<String> =
        replayed_pieces(&directed).iter().flat_map(|piece| lines(bob.ingest_via(piece, Some(&via)))).collect();
    assert!(whole.is_empty());
    assert_eq!(bob.stats.drops.get("sync reply refused"), Some(&(refused_before + 1)), "the reassembled packet");
}

#[test]
fn a_fragment_carrying_a_type_sync_does_not_serve_is_refused_even_when_asked() {
    let (alice, carol) = (router("alice"), router("carol"));
    let mut bob = bob_knows(&alice, &carol);
    ask(&mut bob, &carol);
    let mut leave = Packet::new(MessageType::Leave as u8, alice.identity.sender_id(), vec![0; 120]);
    assert!(sign_packet(&mut leave, alice.identity.signing_key()));
    for piece in replayed_pieces(&leave) {
        bob.ingest_via(&piece, Some(&carol.local_peer_id()));
    }
    assert_eq!(bob.sync_stats().held_fragments, 0);
    assert!(bob.stats.drops.get("sync reply refused").is_some_and(|n| *n > 1));
}

mod window {
    use super::super::*;

    fn peer(hex: &str) -> PeerId {
        PeerId::from_hex(hex.repeat(8))
    }

    #[test]
    fn the_window_constants_match_ios() {
        assert_eq!(RESPONSE_WINDOW, Duration::from_secs(30));
        assert_eq!(MAX_RESPONSE_LIFETIME, Duration::from_secs(300));
    }

    #[test]
    fn an_ask_answers_for_thirty_seconds_after_the_last_reply() {
        let t0 = Instant::now();
        let mut asks = SyncAsks::default();
        assert!(!asks.accepts(&peer("aa"), t0), "never asked");
        asks.asked(&peer("aa"), t0);
        assert!(!asks.accepts(&peer("bb"), t0), "per peer");
        assert!(asks.accepts(&peer("aa"), t0 + RESPONSE_WINDOW), "the edge is inside");
        assert!(asks.accepts(&peer("aa"), t0 + RESPONSE_WINDOW * 2), "a reply slid it");
        let quiet = t0 + RESPONSE_WINDOW * 3 + Duration::from_millis(1);
        assert!(!asks.accepts(&peer("aa"), quiet), "quiet too long");
    }

    #[test]
    fn a_busy_ask_still_ends_five_minutes_after_it_was_sent() {
        let t0 = Instant::now();
        let mut asks = SyncAsks::default();
        asks.asked(&peer("aa"), t0);
        let mut t = t0;
        while t + Duration::from_secs(20) <= t0 + MAX_RESPONSE_LIFETIME {
            t += Duration::from_secs(20);
            assert!(asks.accepts(&peer("aa"), t));
        }
        assert!(asks.accepts(&peer("aa"), t0 + MAX_RESPONSE_LIFETIME));
        assert!(!asks.accepts(&peer("aa"), t0 + MAX_RESPONSE_LIFETIME + Duration::from_millis(1)));
        asks.asked(&peer("aa"), t0 + MAX_RESPONSE_LIFETIME * 2);
        assert!(asks.accepts(&peer("aa"), t0 + MAX_RESPONSE_LIFETIME * 2), "a new ask starts over");
    }

    #[test]
    fn a_reply_from_the_past_does_not_rewind_the_window() {
        let t0 = Instant::now() + Duration::from_secs(1);
        let mut asks = SyncAsks::default();
        asks.asked(&peer("aa"), t0);
        assert!(asks.accepts(&peer("aa"), t0 + RESPONSE_WINDOW));
        assert!(asks.accepts(&peer("aa"), t0), "earlier instant, still live");
        assert!(asks.accepts(&peer("aa"), t0 + RESPONSE_WINDOW * 2), "last stayed at the later reply");
    }

    #[test]
    fn spent_asks_are_pruned_when_a_new_one_goes_out() {
        let t0 = Instant::now();
        let mut asks = SyncAsks::default();
        asks.asked(&peer("aa"), t0);
        asks.asked(&peer("bb"), t0 + RESPONSE_WINDOW);
        assert_eq!(asks.pending.len(), 2, "aa is still live at the edge");
        asks.asked(&peer("cc"), t0 + RESPONSE_WINDOW + Duration::from_millis(1));
        assert_eq!(asks.pending.len(), 2, "aa went");
        assert!(!asks.pending.contains_key(&peer("aa").hex));
    }
}
