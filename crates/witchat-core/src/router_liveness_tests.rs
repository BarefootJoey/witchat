//! Who a frame proves is live. iOS refreshes `lastSeen` for the neighbor a
//! packet arrived from and through verified announces, never for whatever
//! sender id a frame claims. Also what a sync-replayed announce may change.

use super::*;
use witchat_crypto::Identity;

/// `bob` knows `peer` from a sync-replayed announce: known, not reachable.
fn known_offline(bob: &mut MeshRouter, peer: &MeshRouter) {
    let mut replay = peer.build_announce().unwrap();
    replay.ttl = 0;
    replay.is_rsr = true;
    assert!(bob.build_request_sync(&peer.local_peer_id()).is_some(), "a sync reply must be asked for");
    let _ = bob.ingest_packet(replay);
    let known = bob.peers.get(&peer.local_peer_id()).expect("learned");
    assert!(known.verified);
    assert!(!bob.peers.is_reachable(&peer.local_peer_id()));
}

fn claiming(sender: &MeshRouter, type_id: u8, recipient: Option<[u8; 8]>) -> Packet {
    let mut packet = Packet::new(type_id, sender.identity.sender_id(), b"i am here".to_vec());
    packet.ttl = DEFAULT_TTL;
    packet.recipient_id = recipient;
    packet
}

#[test]
fn a_frame_naming_a_known_peer_does_not_make_it_reachable() {
    let alice = MeshRouter::new(Identity::generate("alice"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    known_offline(&mut bob, &alice);
    let to_bob = Some(bob.identity.sender_id());
    let forged = [
        claiming(&alice, MessageType::Message as u8, None),
        claiming(&alice, MessageType::Ping as u8, to_bob),
        claiming(&alice, MessageType::NoiseEncrypted as u8, to_bob),
        claiming(&alice, MessageType::NoiseHandshake as u8, to_bob),
        claiming(&alice, 0x7f, None),
    ];
    for packet in forged {
        let ty = packet.type_id;
        let _ = bob.ingest_packet(packet);
        assert!(!bob.peers.is_reachable(&alice.local_peer_id()), "type {ty:#04x} vouched for alice");
    }
}

#[test]
fn the_link_a_frame_arrived_on_vouches_for_its_neighbor_only() {
    let alice = MeshRouter::new(Identity::generate("alice"));
    let carol = MeshRouter::new(Identity::generate("carol"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    known_offline(&mut bob, &alice);
    known_offline(&mut bob, &carol);
    let frame = claiming(&alice, MessageType::Message as u8, None).encode(true).unwrap();
    let _ = bob.ingest_via(&frame, Some(&carol.local_peer_id()));
    assert!(bob.peers.is_reachable(&carol.local_peer_id()), "carol's link carried a frame");
    assert!(!bob.peers.is_reachable(&alice.local_peer_id()), "alice only named in it");
}

#[test]
fn a_verified_relayed_announce_makes_its_sender_reachable() {
    let alice = MeshRouter::new(Identity::generate("alice"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    known_offline(&mut bob, &alice);
    let mut announce = alice.build_announce().unwrap();
    announce.ttl = DEFAULT_TTL - 2;
    let _ = bob.ingest_packet(announce);
    assert!(bob.peers.is_reachable(&alice.local_peer_id()));
}

#[test]
fn an_unverified_announce_is_ignored_outright() {
    let stranger = MeshRouter::new(Identity::generate("stranger"));
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));

    let mut unsigned = stranger.build_announce().unwrap();
    unsigned.signature = None;
    let ingest = bob.ingest_packet(unsigned.clone());
    assert!(ingest.events.is_empty() && ingest.relay.is_none(), "not listed, not relayed");
    assert!(bob.peers.get(&stranger.local_peer_id()).is_none(), "a new id");
    unsigned.ttl = 0;
    unsigned.is_rsr = true;
    unsigned.timestamp += 1;
    assert!(bob.build_request_sync(&stranger.local_peer_id()).is_some());
    assert!(bob.ingest_packet(unsigned).events.is_empty(), "nor when replayed by sync");
    assert!(bob.peers.get(&stranger.local_peer_id()).is_none(), "still unknown");
    assert_eq!(bob.stats.drops.get("announce unverified"), Some(&2), "both counted as drops");

    known_offline(&mut bob, &alice);
    let seen = bob.peers.get(&alice.local_peer_id()).unwrap().last_seen;
    alice.identity.nickname = "alice again".into();
    let mut unsigned = alice.build_announce().unwrap();
    unsigned.signature = None;
    let _ = bob.ingest_packet(unsigned);
    let held = bob.peers.get(&alice.local_peer_id()).unwrap();
    assert_eq!(held.nickname, "alice", "the announce was not taken");
    assert!(!held.connected && held.verified, "a held id");
    assert_eq!(held.last_seen, seen, "nor kept from expiring");
}

/// A stranger announcing alice's Noise key under an id of its own, with its
/// own signing key, leaves no entry for vouches, invites or drops to find.
#[test]
fn a_decoy_announce_with_a_borrowed_noise_key_plants_nothing() {
    let alice = MeshRouter::new(Identity::generate("alice"));
    let mallory = MeshRouter::new(Identity::generate("!"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    let mut decoy = mallory.build_announce().unwrap();
    let mut ann = Announcement::decode(&decoy.payload).unwrap();
    ann.noise_public_key = alice.identity.noise_public().to_vec();
    decoy.payload = ann.encode().unwrap();
    sign_packet(&mut decoy, mallory.identity.signing_key());
    let _ = bob.ingest_packet(decoy);
    assert!(bob.peers.get(&mallory.local_peer_id()).is_none());
    let fingerprint = witchat_protocol::fingerprint_hex(&alice.identity.noise_public());
    assert_eq!(bob.signing_key_for(&fingerprint), None, "no key for alice's fingerprint");
}

#[test]
fn a_verified_replay_renames_a_known_peer_and_says_so() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    known_offline(&mut bob, &alice);
    alice.identity.nickname = "alice2".into();
    let mut replay = alice.build_announce().unwrap();
    replay.ttl = 0;
    replay.is_rsr = true;
    let ingest = bob.ingest_packet(replay.clone());
    assert!(matches!(ingest.events.as_slice(), [MeshEvent::PeerKnown(_, nick)] if nick == "alice2"));
    assert!(!bob.peers.is_reachable(&alice.local_peer_id()), "still not live");
    replay.timestamp += 1;
    assert!(bob.ingest_packet(replay).events.is_empty(), "the same name again says nothing");
}

/// Issue #15: a public voice frame the handler rejects (stale,
/// unsigned) or cannot read (a one-byte body) says nothing about whether
/// its sender is here. Neither does a valid one that did not arrive on the
/// sender's own link.
#[test]
fn a_voice_frame_does_not_make_its_named_sender_reachable() {
    use witchat_protocol::voice_burst::{BurstKind, VoiceBurst, CODEC_AAC_LC_16K_MONO};
    let alice = MeshRouter::new(Identity::generate("alice"));
    let frame = |age_ms: u64, signed: bool, truncate: bool| {
        let mut body =
            VoiceBurst { burst_id: [5; 8], seq: 0, kind: BurstKind::Start { codec: CODEC_AAC_LC_16K_MONO } }.encode();
        if truncate {
            body.truncate(1);
        }
        let mut packet = Packet::new(MessageType::VoiceFrame as u8, alice.identity.sender_id(), body);
        packet.ttl = DEFAULT_TTL;
        packet.timestamp -= age_ms;
        if signed {
            assert!(sign_packet(&mut packet, alice.identity.signing_key()));
        }
        packet
    };
    for (name, packet) in [
        ("stale", frame(60_000, true, false)),
        ("unsigned", frame(0, false, false)),
        ("short", frame(0, true, true)),
        ("valid", frame(0, true, false)),
    ] {
        let mut bob = MeshRouter::new(Identity::generate("bob"));
        known_offline(&mut bob, &alice);
        let _ = bob.ingest_packet(packet);
        assert!(!bob.peers.is_reachable(&alice.local_peer_id()), "{name} frame vouched for alice");
    }
}
