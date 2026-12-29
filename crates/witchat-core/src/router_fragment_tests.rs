//! Fragment ingress guards, as iOS `BLEFragmentHandler` (v2.1.3).

use super::*;
use std::time::{Duration, Instant};
use witchat_crypto::Identity;

fn pieces(packet: &Packet) -> Vec<Packet> {
    let parts = split_packet(packet, Some(32)).unwrap();
    assert!(parts.len() > 1);
    parts
}

#[test]
fn a_fragmented_sync_replay_does_not_mark_its_sender_reachable() {
    let ghost = MeshRouter::new(Identity::generate("ghost"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    assert!(bob.build_request_sync(&ghost.local_peer_id()).is_some(), "a sync reply must be asked for");
    let events: Vec<MeshEvent> = pieces(&ghost.build_announce().unwrap())
        .into_iter()
        .flat_map(|mut piece| {
            piece.ttl = 0;
            piece.is_rsr = true;
            bob.ingest_packet(piece).events
        })
        .collect();
    assert!(matches!(events.as_slice(), [MeshEvent::PeerKnown(_, nick)] if nick == "ghost"));
    assert!(!bob.peers.get(&ghost.local_peer_id()).unwrap().connected);
}

#[test]
fn our_own_fragments_are_kept_for_gossip_but_not_reassembled() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let message = alice.build_public_message(&"echo ".repeat(20)).unwrap();
    let mut parts = pieces(&message);
    parts.pop();
    let count = parts.len();
    for piece in parts {
        assert!(alice.ingest_packet(piece).events.is_empty());
    }
    assert_eq!(alice.sync_stats().held_fragments, count);
    // No stream was opened for them, so there is nothing to ask peers for.
    assert!(alice.assembler.stalled_broadcast(Duration::ZERO, Duration::ZERO, Instant::now()).is_empty());
}

#[test]
fn nested_and_relayed_request_sync_fragments_are_dropped_unstored() {
    let alice = MeshRouter::new(Identity::generate("alice"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    let nested = Fragment { id: [1; 8], index: 0, total: 2, original_type: MessageType::Fragment as u8, data: vec![1] };
    let sync = Fragment { original_type: MessageType::RequestSync as u8, id: [2; 8], ..nested.clone() };
    let mut relayed_sync = Packet::new(MessageType::Fragment as u8, alice.identity.sender_id(), sync.encode());
    relayed_sync.ttl = 3;
    let mut nested_packet = Packet::new(MessageType::Fragment as u8, alice.identity.sender_id(), nested.encode());
    nested_packet.ttl = 3;
    bob.ingest_packet(relayed_sync);
    bob.ingest_packet(nested_packet);
    assert_eq!(bob.stats.drops.get("fragment not allowed"), Some(&2));
    assert_eq!(bob.sync_stats().held_fragments, 0);
}

/// Issue #13: two senders whose streams share a fragment id. With
/// streams keyed by id alone, B's pieces took A's slot and A's message was
/// lost. Both orders, and texts of different lengths.
#[test]
fn two_senders_sharing_a_fragment_id_both_get_through() {
    let alice = MeshRouter::new(Identity::generate("alice"));
    let bob = MeshRouter::new(Identity::generate("bob"));
    let split_shared = |sender: &MeshRouter, text: &str| {
        let mut parts = split_packet(&sender.build_public_message(text).unwrap(), Some(64)).unwrap();
        assert_eq!(parts.len(), 2, "{text} must take two pieces");
        for part in &mut parts {
            let mut frag = Fragment::decode(&part.payload).unwrap();
            frag.id = [0x13; 8];
            part.payload = frag.encode();
        }
        parts
    };
    let (a, b) = (split_shared(&alice, "apple"), split_shared(&bob, "berry, a little longer"));
    for (first, second, expected) in
        [(&a, &b, ["berry, a little longer", "apple"]), (&b, &a, ["apple", "berry, a little longer"])]
    {
        let mut receiver = MeshRouter::new(Identity::generate("carol"));
        receiver.ingest_packet(alice.build_announce().unwrap());
        receiver.ingest_packet(bob.build_announce().unwrap());
        let order = [&first[0], &second[0], &second[1], &first[1]];
        let texts: Vec<String> = order
            .into_iter()
            .flat_map(|piece| receiver.ingest_via(&piece.encode(true).unwrap(), None).events)
            .filter_map(|e| match e {
                MeshEvent::PublicMessage(line) => Some(line.content),
                _ => None,
            })
            .collect();
        assert_eq!(texts, expected);
    }
}

fn big(type_id: MessageType) -> Packet {
    let mut packet = public_big(type_id);
    packet.recipient_id = Some([2; 8]);
    packet
}

fn public_big(type_id: MessageType) -> Packet {
    let mut packet = Packet::new(
        type_id as u8,
        [1; 8],
        (0..157_026u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect(),
    );
    packet.version = 2; // a payload over 64 KiB needs the 4-byte length
    packet
}

#[test]
fn private_media_goes_in_link_sized_pieces_past_256() {
    // The lab's 157 KB file on the iPhone's 524-byte link.
    let frames = frames_for_link(&big(MessageType::NoiseEncrypted), Some(524));
    assert!(frames.len() > witchat_protocol::fragment::MAX_FRAGMENTS);
    assert!(frames.iter().all(|f| f.len() <= 524), "every piece fits one write");
}

#[test]
fn a_public_photo_goes_in_link_sized_pieces_past_256() {
    // The lab's 139 KB #mesh photo; iOS applies no 256 cap to public media.
    let frames = frames_for_link(&public_big(MessageType::FileTransfer), Some(524));
    assert!(frames.len() > witchat_protocol::fragment::MAX_FRAGMENTS);
    assert!(frames.iter().all(|f| f.len() <= 524), "every piece fits one write");
}

#[test]
fn a_directed_plain_file_keeps_the_256_piece_ceiling() {
    let frames = frames_for_link(&big(MessageType::FileTransfer), Some(524));
    assert_eq!(frames.len(), witchat_protocol::fragment::MAX_FRAGMENTS);
    assert!(frames.iter().any(|f| f.len() > 524), "a long write is the price of fitting old receivers");
}
