//! Exact edges of the router: the dedup memory, dedup keys, the relay
//! counters and their per-sender set, and which types are relayed at all.

use super::*;
use witchat_crypto::Identity;

fn numbered(i: u64) -> Packet {
    let mut packet = Packet::new(MessageType::Message as u8, [3; 8], b"x".to_vec());
    packet.timestamp = i;
    packet
}

#[test]
fn the_dedup_memory_holds_exactly_its_cap() {
    let mut router = MeshRouter::new(Identity::generate("r"));
    let mut dup = None;
    for i in 0..DEDUP_CAP as u64 {
        assert!(router.mark_seen(&numbered(i), &mut dup));
    }
    assert!(!router.mark_seen(&numbered(0), &mut dup), "the cap itself is remembered");
    assert!(router.mark_seen(&numbered(DEDUP_CAP as u64), &mut dup));
    assert!(router.mark_seen(&numbered(0), &mut dup), "the oldest was forgotten");
}

#[test]
fn the_dedup_key_names_the_sender() {
    let a = numbered(5);
    let mut b = numbered(5);
    b.sender_id = [4; 8];
    assert_ne!(MeshRouter::dedup_key(&a), MeshRouter::dedup_key(&b));
    assert!(MeshRouter::dedup_key(&a).contains(&"03".repeat(8)));
}

#[test]
fn relays_are_counted_and_their_senders_kept_up_to_a_cap() {
    let mut relay = MeshRouter::new(Identity::generate("relay"));
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    let carol = MeshRouter::new(Identity::generate("carol")).local_peer_id();
    relay.relayed_for.extend((1..RELAYED_FOR_CAP).map(|i| format!("filler{i}")));
    let out = relay.ingest_packet(alice.send_private(&carol, "one").unwrap().packets.remove(0));
    assert!(out.relay.is_some(), "a handshake for someone else is relayed");
    assert_eq!(relay.stats.relayed, 1);
    assert_eq!(relay.stats.relayed_by_type.values().sum::<u64>(), 1);
    assert!(relay.relayed_for.contains(&alice.local_peer_id().hex), "one under the cap");
    assert_eq!(relay.relayed_for.len(), RELAYED_FOR_CAP);
    relay.ingest_packet(bob.send_private(&carol, "two").unwrap().packets.remove(0));
    assert_eq!(relay.stats.relayed, 2);
    assert_eq!(relay.stats.relayed_by_type.values().sum::<u64>(), 2);
    assert_eq!(relay.relayed_for.len(), RELAYED_FOR_CAP, "full: no more senders");
}

#[test]
fn an_unknown_type_is_dropped_and_announce_v2_still_relayed() {
    let mut relay = MeshRouter::new(Identity::generate("relay"));
    let packet = |type_id: u8| {
        let mut p = Packet::new(type_id, [5; 8], vec![1; 64]);
        p.ttl = DEFAULT_TTL;
        p
    };
    let unknown = relay.ingest_packet(packet(0x7F));
    assert!(unknown.relay.is_none(), "unknown: not relayed");
    assert_eq!(relay.stats.relayed, 0);
    let v2 = relay.ingest_packet(packet(MessageType::AnnounceV2 as u8));
    assert!(v2.relay.is_some(), "announce v2: relayed, as iOS");
}
