//! Exact edges of courier routing: the key and deposit memories, which
//! peers may carry, what an opened envelope may hold, and the counters.

use super::*;
use crate::peers::AnnounceTrust;
use witchat_crypto::Identity;
use witchat_protocol::Announcement;

fn router(nick: &str) -> MeshRouter {
    MeshRouter::new(Identity::generate(nick))
}

fn peer(i: usize) -> PeerId {
    PeerId::from_hex(format!("{i:016x}"))
}

#[test]
fn the_remote_handover_cooldown_matches_ios() {
    assert_eq!(REMOTE_HANDOVER_COOLDOWN_MS, 600_000);
}

#[test]
fn known_keys_hold_exactly_their_cap() {
    let mut state = CourierState::default();
    for i in 0..KNOWN_KEYS_CAP {
        state.remember_key(&peer(i), [1; 32]);
    }
    assert_eq!(state.known_keys().len(), KNOWN_KEYS_CAP);
    assert!(state.keys.contains_key(&peer(0).hex), "the cap itself is kept");
    state.remember_key(&peer(KNOWN_KEYS_CAP), [1; 32]);
    assert_eq!(state.known_keys().len(), KNOWN_KEYS_CAP);
    assert!(!state.keys.contains_key(&peer(0).hex), "the oldest went");
}

#[test]
fn deposits_are_remembered_up_to_their_cap() {
    let mut state = CourierState::default();
    let id = |i: usize| format!("m{i}");
    state.record_deposit(&id(0), [[1; 32]]);
    state.record_deposit(&id(0), [[2; 32]]);
    assert_eq!(state.deposited[&id(0)], vec![[1; 32], [2; 32]], "a second courier joins the first");
    for i in 1..DEPOSITED_CAP {
        state.record_deposit(&id(i), [[1; 32]]);
    }
    assert_eq!(state.deposited.len(), DEPOSITED_CAP);
    assert!(state.deposited.contains_key(&id(0)), "the cap itself is kept, and a repeat took no extra slot");
    state.record_deposit(&id(DEPOSITED_CAP), [[1; 32]]);
    assert_eq!(state.deposited.len(), DEPOSITED_CAP);
    assert!(!state.deposited.contains_key(&id(0)));
}

/// `sender` knows `bob` (the recipient) and `carol` with the given trust.
fn sender_with_courier(bob: &MeshRouter, carol: &MeshRouter, trust: AnnounceTrust) -> MeshRouter {
    let mut sender = router("sender");
    sender.ingest_packet(bob.build_announce().unwrap());
    let announcement = Announcement::decode(&carol.build_announce().unwrap().payload).unwrap();
    sender.peers.upsert_announce(carol.local_peer_id(), announcement, trust);
    sender
}

#[test]
fn a_courier_must_be_connected_direct_and_verified() {
    let (bob, carol) = (router("bob"), router("carol"));
    let deposit = |sender: &mut MeshRouter| sender.courier_deposit(&bob.local_peer_id(), "M1", "x").len();

    let mut trusted = sender_with_courier(&bob, &carol, AnnounceTrust { verified: true, direct: true });
    assert_eq!(deposit(&mut trusted), 1);

    let mut gone = sender_with_courier(&bob, &carol, AnnounceTrust { verified: true, direct: true });
    gone.peers.set_connected(&carol.local_peer_id(), false);
    assert_eq!(deposit(&mut gone), 0, "not connected");

    let mut relayed = sender_with_courier(&bob, &carol, AnnounceTrust { verified: true, direct: false });
    assert_eq!(deposit(&mut relayed), 0, "heard through a relay");

    let mut unverified = sender_with_courier(&bob, &carol, AnnounceTrust { verified: false, direct: true });
    assert_eq!(deposit(&mut unverified), 0, "announce not verified");
}

#[test]
fn an_envelope_that_is_not_a_private_message_shows_nothing() {
    let (alice, mut bob) = (router("alice"), router("bob"));
    bob.ingest_packet(alice.build_announce().unwrap());
    let inner = PrivateMessage { message_id: "M1".into(), content: "hi".into() }.encode().unwrap();
    let mut typed = vec![NoisePayloadType::Delivered as u8];
    typed.extend_from_slice(&inner);
    let bob_key = bob.identity.noise_public();
    let sealed = oneway::seal_courier(&typed, &bob_key, &alice.identity.noise_secret_bytes()).unwrap();
    let now = now_millis();
    let env = CourierEnvelope::new(wire::recipient_tag(&bob_key, wire::epoch_day(now)), now + 60_000, sealed, 1);
    let packet = alice.courier_packet(&env, &bob.local_peer_id()).unwrap();
    let events = bob.ingest_packet(packet).events;
    assert!(!events.iter().any(|e| matches!(e, MeshEvent::PrivateMessage(_))));
}

#[test]
fn a_session_teaches_the_peers_key_for_later_sealing() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    let bob_id = bob.local_peer_id();
    assert!(!alice.can_seal_to(&bob_id));
    let mut to_bob = vec![alice.ensure_session(&bob_id).unwrap()];
    for _ in 0..5 {
        let back: Vec<Packet> = to_bob.drain(..).flat_map(|p| bob.ingest_packet(p).outbox).collect();
        to_bob = back.into_iter().flat_map(|p| alice.ingest_packet(p).outbox).collect();
    }
    assert!(alice.sessions.is_ready(&bob_id));
    assert!(alice.peers.get(&bob_id).is_none(), "no announce heard");
    assert!(alice.can_seal_to(&bob_id));
}
