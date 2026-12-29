use super::*;
use witchat_crypto::Identity;
use witchat_nostr::favorite_binding::signed_favorited;
use witchat_nostr::Keys;

fn secured_pair() -> (MeshRouter, MeshRouter) {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    let mut to_bob = vec![alice.ensure_session(&bob.local_peer_id()).unwrap()];
    for _ in 0..5 {
        let to_alice: Vec<Packet> = to_bob.drain(..).flat_map(|p| bob.ingest_packet(p).outbox).collect();
        to_bob = to_alice.into_iter().flat_map(|p| alice.ingest_packet(p).outbox).collect();
    }
    assert!(alice.sessions.is_ready(&bob.local_peer_id()));
    (alice, bob)
}

#[test]
fn a_route_counts_only_for_the_key_its_session_proved() {
    let keys = Keys::generate();
    let (noise, signing) = ([7u8; 32], [8u8; 32]);
    let text = signed_favorited(&keys, &noise, &signing).unwrap();
    let npub = verified_route(&noise, &text).expect("signed over this session's key");
    assert!(witchat_nostr::npub_is(&npub, &keys.public_key().to_hex()));
    assert_eq!(verified_route(&[9u8; 32], &text), None, "replayed into someone else's session");
    assert_eq!(verified_route(&noise, "[FAVORITED]:npub1x:a:b:c"), None, "unsigned");
}

#[test]
fn a_verified_route_becomes_an_event_unless_blocked() {
    let keys = Keys::generate();
    let noise = [7u8; 32];
    let text = signed_favorited(&keys, &noise, &[8u8; 32]).unwrap();
    let peer = PeerId::from_hex("0102030405060708");
    let fingerprint = witchat_protocol::fingerprint_hex(&noise);
    let mut blocked = HashSet::new();
    match route_event(&blocked, &peer, &noise, &text) {
        Some(UiEvent::NostrRoute { id, fingerprint: fp, npub }) => {
            assert_eq!(id, peer.hex);
            assert_eq!(fp, fingerprint);
            assert!(witchat_nostr::npub_is(&npub, &keys.public_key().to_hex()));
        }
        _ => panic!("expected a route event"),
    }
    assert!(route_event(&blocked, &peer, &[9u8; 32], &text).is_none(), "wrong session key");
    blocked.insert(fingerprint);
    assert!(route_event(&blocked, &peer, &noise, &text).is_none(), "blocked");
}

#[test]
fn the_gate_sends_once_per_connection_and_only_over_a_session() {
    let (mut alice, bob) = secured_pair();
    let bob_id = bob.local_peer_id();
    let text = signed_favorited(&Keys::generate(), &[1u8; 32], &[2u8; 32]).unwrap();
    let mut gate = RouteGate::default();

    let stranger = MeshRouter::new(Identity::generate("carol")).local_peer_id();
    assert!(gate.build(&mut alice, &stranger, &text).is_none(), "no session");
    assert!(gate.build(&mut alice, &stranger, &text).is_none());

    assert!(gate.build(&mut alice, &bob_id, &text).is_some());
    assert!(gate.build(&mut alice, &bob_id, &text).is_none(), "once per connection");
    gate.forget(&bob_id);
    assert!(gate.build(&mut alice, &bob_id, &text).is_some(), "again after the peer left");
    gate.clear();
    assert!(gate.build(&mut alice, &bob_id, &text).is_some(), "again after a wipe");
}

#[test]
fn a_peer_without_a_session_is_not_marked_sent() {
    let (mut alice, bob) = secured_pair();
    let text = signed_favorited(&Keys::generate(), &[1u8; 32], &[2u8; 32]).unwrap();
    let mut gate = RouteGate::default();
    let mut fresh = MeshRouter::new(Identity::generate("alice2"));
    assert!(gate.build(&mut fresh, &bob.local_peer_id(), &text).is_none());
    assert!(gate.build(&mut alice, &bob.local_peer_id(), &text).is_some(), "the failed try did not use the turn");
}
