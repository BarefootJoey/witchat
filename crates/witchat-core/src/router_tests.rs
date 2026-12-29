use super::*;
use witchat_crypto::Identity;
use witchat_protocol::RequestSync;

#[test]
fn announce_and_public_message_roundtrip_two_routers() {
    let a = MeshRouter::new(Identity::generate("alice"));
    let mut b = MeshRouter::new(Identity::generate("bob"));
    let announce = a.build_announce().unwrap();
    let ingest = b.ingest(&announce.encode(true).unwrap());
    assert!(ingest.events.iter().any(|e| matches!(e, MeshEvent::PeerDiscovered(_, nick) if nick == "alice")));

    let msg = a.build_public_message("hello from alice").unwrap();
    let ingest = b.ingest(&msg.encode(true).unwrap());
    let found = ingest.events.iter().find_map(|e| match e {
        MeshEvent::PublicMessage(line) => Some(line.content.clone()),
        _ => None,
    });
    assert_eq!(found.as_deref(), Some("hello from alice"));
    let frames = a.outbound_frames(&msg);
    assert!(frames[0].len() < 256, "BLE writes stay unpadded so they fit Windows ATT MTU; phones still decode");
    assert!(Packet::decode(&frames[0]).is_some());
}

#[test]
fn ttl_decrements_on_relay() {
    let mut a = MeshRouter::new(Identity::generate("alice"));
    let mut packet = a.build_public_message("hop").unwrap();
    packet.ttl = 3;
    let ingest = a.ingest_packet(packet.clone());
    assert!(ingest.relay.is_none()); // self is ignored
    let mut b = MeshRouter::new(Identity::generate("bob"));
    let _ = b.ingest_packet(a.build_announce().unwrap());
    let ingest = b.ingest_packet(packet);
    assert_eq!(ingest.relay.unwrap().ttl, 2);
}

#[test]
fn official_utf8_payload_is_not_bitchat_message_binary() {
    let a = MeshRouter::new(Identity::generate("alice"));
    let mut b = MeshRouter::new(Identity::generate("bob"));
    let _ = b.ingest_packet(a.build_announce().unwrap());
    let mut packet = Packet::new(MessageType::Message as u8, a.identity.sender_id(), b"hello mesh".to_vec());
    packet.ttl = 7;
    assert!(sign_packet(&mut packet, a.identity.signing_key()));
    let ingest = b.ingest_packet(packet);
    let found = ingest.events.iter().find_map(|e| match e {
        MeshEvent::PublicMessage(line) => Some(line.content.clone()),
        _ => None,
    });
    assert_eq!(found.as_deref(), Some("hello mesh"));
    assert!(witchat_protocol::ChatMessage::decode(b"hello mesh").is_none());
}

#[test]
fn sync_replayed_announce_does_not_mark_peer_reachable() {
    let a = MeshRouter::new(Identity::generate("ghost"));
    let mut b = MeshRouter::new(Identity::generate("bob"));
    let mut replay = a.build_announce().unwrap();
    replay.ttl = 0;
    replay.is_rsr = true;
    assert!(b.build_request_sync(&a.local_peer_id()).is_some(), "a sync reply must be asked for");
    let ingest = b.ingest_packet(replay);
    assert!(
        matches!(ingest.events.as_slice(), [MeshEvent::PeerKnown(_, nick)] if nick == "ghost"),
        "a cached announce is known-but-offline, not PeerDiscovered"
    );
    assert!(ingest.outbox.is_empty(), "do not ask an absent peer to sync");
    let known = b.peers.get(&a.local_peer_id()).expect("identity is still learned");
    assert_eq!(known.nickname, "ghost");
    assert!(!known.connected);
}

#[test]
fn direct_announce_asks_for_gossip_sync_with_a_filter() {
    let a = MeshRouter::new(Identity::generate("alice"));
    let mut b = MeshRouter::new(Identity::generate("bob"));
    let announce = a.build_announce().unwrap();
    let ingest = b.ingest_packet(announce.clone());
    let ask = ingest
        .outbox
        .iter()
        .find(|p| p.type_id == MessageType::RequestSync as u8)
        .expect("a direct peer is asked to sync");
    assert_eq!(ask.ttl, 0);
    let sync = RequestSync::decode(&ask.payload).unwrap();
    assert_eq!(sync.types, Some(crate::gossip::core_types()), "public messages plus group messages, as iOS");
    let have = witchat_protocol::gcs::Membership::new(sync.p, sync.m, &sync.data);
    assert!(have.might_contain(&witchat_protocol::gcs::packet_id(&announce)), "we hold alice's announce");
}

#[test]
fn relayed_announce_is_not_asked_to_sync() {
    let a = MeshRouter::new(Identity::generate("alice"));
    let mut b = MeshRouter::new(Identity::generate("bob"));
    let mut announce = a.build_announce().unwrap();
    announce.ttl = DEFAULT_TTL - 2;
    let ingest = b.ingest_packet(announce);
    assert!(ingest.outbox.iter().all(|p| p.type_id != MessageType::RequestSync as u8), "requests are one hop");
}
