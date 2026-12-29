use super::*;
use crate::public_message::PUBLIC_MESSAGE_MAX_AGE_MS;
use witchat_crypto::Identity;
use witchat_protocol::request_sync::PUBLIC_MESSAGES;
use witchat_protocol::{MessageType, RequestSync, DEFAULT_TTL};

fn router(nick: &str) -> MeshRouter {
    MeshRouter::new(Identity::generate(nick))
}

fn envelope(ciphertext_len: usize, seed: u8) -> Vec<u8> {
    GroupMessageEnvelope {
        group_id: [seed; 16],
        epoch: 1,
        nonce: [seed; 12],
        ciphertext: vec![seed; ciphertext_len],
        silent_telemetry: false,
    }
    .encode()
    .unwrap()
}

/// An unsigned `0x25` broadcast from `from`, as iOS `broadcastGroupMessage`.
fn group_packet(from: &MeshRouter, payload: Vec<u8>, timestamp: u64) -> Packet {
    let mut packet = Packet::new(MessageType::GroupMessage as u8, from.identity.sender_id(), payload);
    packet.timestamp = timestamp;
    packet.ttl = DEFAULT_TTL;
    packet
}

fn held(r: &MeshRouter) -> usize {
    r.sync_stats().held_group_messages
}

#[test]
fn a_non_member_carries_relays_and_keeps_a_sealed_message() {
    let (alice, mut relay) = (router("alice"), router("relay"));
    let ingest = relay.ingest_packet(group_packet(&alice, envelope(40, 1), now_millis()));
    assert_eq!(ingest.relay.map(|p| p.ttl), Some(DEFAULT_TTL - 1), "relayed like public chat");
    assert_eq!(held(&relay), 1, "kept for gossip sync with no sender announce and no membership");
    assert!(relay.take_public_archive().is_none(), "memory only, never archived (upstream #2320)");
}

#[test]
fn malformed_or_out_of_window_group_messages_are_not_carried() {
    let (alice, mut relay) = (router("alice"), router("relay"));
    let now = now_millis();
    let mut directed = group_packet(&alice, envelope(40, 2), now);
    directed.recipient_id = Some([7; 8]);
    // Only a sync reply can be hours old: a live one is dropped past 2 min.
    assert!(relay.build_request_sync(&alice.local_peer_id()).is_some());
    let replayed = |mut packet: Packet| {
        packet.ttl = 0;
        packet.is_rsr = true;
        packet
    };
    let cases = [
        (directed, "directed"),
        (replayed(group_packet(&alice, envelope(40, 3), now - PUBLIC_MESSAGE_MAX_AGE_MS - 1_000)), "older than 6 h"),
        (group_packet(&alice, envelope(40, 4), now + MAX_FUTURE_MS + 5_000), "too far ahead"),
        (group_packet(&alice, b"plain text".to_vec(), now), "not an envelope"),
        (group_packet(&alice, envelope(16, 5), now), "a bare tag"),
        (group_packet(&alice, Vec::new(), now), "empty"),
    ];
    for (packet, why) in cases {
        let ingest = relay.ingest_packet(packet);
        assert!(ingest.relay.is_none(), "{why}: relayed");
        assert_eq!(held(&relay), 0, "{why}: kept");
    }
    let edge = replayed(group_packet(&alice, envelope(17, 6), now - PUBLIC_MESSAGE_MAX_AGE_MS + 60_000));
    relay.ingest_packet(edge);
    assert_eq!(held(&relay), 1, "one byte past the tag, inside the window");
    let live = group_packet(&alice, envelope(17, 7), now);
    assert!(relay.ingest_packet(live).relay.is_some(), "a live one is relayed");
}

#[test]
fn the_public_round_asks_for_group_messages_with_a_two_byte_types_field() {
    let (alice, mut bob) = (router("alice"), router("bob"));
    let ask = bob.build_request_sync(&alice.local_peer_id()).unwrap();
    let req = RequestSync::decode(&ask.payload).unwrap();
    assert!(req.wants(MessageType::GroupMessage) && req.wants(MessageType::Message));
    let types = req.encode();
    let at = types.windows(3).position(|w| w == [0x04, 0x00, 0x02]).expect("types TLV");
    assert_eq!(&types[at + 3..at + 5], &[0x03, 0x04], "as iOS SyncTypeFlagsGroupTests");
}

#[test]
fn sync_answers_group_messages_only_to_a_request_with_bit_ten() {
    let (alice, mut holder) = (router("alice"), router("holder"));
    holder.ingest_packet(group_packet(&alice, envelope(40, 7), now_millis()));
    let ask = |types| RequestSync { types: Some(types), ..RequestSync::empty_ask() };
    let now = now_millis();
    let old_client = holder.gossip.answer(&ask(PUBLIC_MESSAGES), now);
    assert!(old_client.iter().all(|p| p.type_id != MessageType::GroupMessage as u8));
    let reply = holder.gossip.answer(&ask(crate::gossip::core_types()), now);
    let sent = reply.iter().find(|p| p.type_id == MessageType::GroupMessage as u8).expect("group message offered");
    assert!(sent.is_rsr && sent.ttl == 0, "a sync reply, not a live flood");
}

#[test]
fn restore_drops_group_messages_an_older_build_archived() {
    let alice = router("alice");
    let now = now_millis();
    let archived: Vec<Packet> =
        (0..3).map(|i| group_packet(&alice, envelope(40, i + 1), now - 1_000 + u64::from(i))).collect();
    let mut restarted = router("restarted");
    assert!(restarted.restore_public_messages(archived), "the file is rewritten without them");
    assert_eq!(held(&restarted), 0);
    assert_eq!(restarted.take_public_archive(), Some(Vec::new()), "an empty rewrite deletes the file");
}

#[test]
fn held_group_messages_go_in_our_filter_and_age_out_after_six_hours() {
    let (alice, mut holder) = (router("alice"), router("holder"));
    let packet = group_packet(&alice, envelope(40, 8), now_millis());
    holder.ingest_packet(packet.clone());
    let ask = holder.build_request_sync(&alice.local_peer_id()).unwrap();
    let req = RequestSync::decode(&ask.payload).unwrap();
    let have = witchat_protocol::gcs::Membership::new(req.p, req.m, &req.data);
    assert!(have.might_contain(&witchat_protocol::gcs::packet_id(&packet)), "so a neighbor does not resend it");
    holder.gossip.ask(now_millis() + PUBLIC_MESSAGE_MAX_AGE_MS + 60_000);
    assert_eq!(held(&holder), 0, "pruned with the public window");
}
