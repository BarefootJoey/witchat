use super::*;
use crate::events::MeshEvent;
use witchat_crypto::Identity;
use witchat_protocol::CourierEnvelope;

fn router(nick: &str) -> MeshRouter {
    MeshRouter::new(Identity::generate(nick))
}

fn publisher(nick: &str) -> MeshRouter {
    let mut r = router(nick);
    r.enable_prekeys(LocalPrekeys::default());
    r
}

fn meet(a: &MeshRouter, b: &mut MeshRouter) -> Ingest {
    b.ingest_packet(a.build_announce().unwrap())
}

fn of_type(packets: &[Packet], ty: MessageType) -> Vec<Packet> {
    packets.iter().filter(|p| p.type_id == ty as u8).cloned().collect()
}

fn dm_texts(events: &[MeshEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::PrivateMessage(line) => Some(line.content.clone()),
            _ => None,
        })
        .collect()
}

/// Bob publishes; Alice has his verified announce and bundle; Carol can carry.
fn mesh() -> (MeshRouter, MeshRouter, MeshRouter) {
    let (mut alice, mut carol, mut bob) = (router("alice"), router("carol"), publisher("bob"));
    meet(&bob, &mut alice);
    meet(&carol, &mut alice);
    meet(&alice, &mut carol);
    alice.ingest_packet(bob.build_prekey_bundle(false).unwrap());
    assert_eq!(alice.prekeys.bundles.len(), 1);
    (alice, carol, bob)
}

#[test]
fn publishers_advertise_the_capability_and_throttle_rebroadcasts() {
    let (mut bob, plain) = (publisher("bob"), router("plain"));
    assert!(bob.local_capabilities().contains(PeerCapabilities::PREKEYS));
    assert!(!plain.local_capabilities().contains(PeerCapabilities::PREKEYS));
    assert!(bob.build_prekey_bundle(false).is_some());
    assert!(bob.build_prekey_bundle(false).is_none(), "hourly");
    assert!(bob.build_prekey_bundle(true).is_some());
    let mut plain = plain;
    assert!(plain.build_prekey_bundle(true).is_none(), "nothing to publish");
}

#[test]
fn couriered_mail_is_sealed_to_a_prekey_and_retires_it() {
    let (mut alice, mut carol, mut bob) = mesh();
    let deposit = alice.courier_deposit(&bob.local_peer_id(), "M1", "forward secret");
    assert_eq!(deposit.len(), 1);
    let env = CourierEnvelope::decode(&deposit[0].payload).unwrap();
    assert!(env.prekey_id.is_some(), "a fresh bundle means envelope v2");

    carol.ingest_packet(deposit[0].clone());
    let flooded = of_type(&meet(&bob, &mut carol).outbox, MessageType::CourierEnvelope);
    assert_eq!(flooded.len(), 1);
    let before = bob.prekeys.local.as_ref().unwrap().unconsumed();
    let opened = bob.ingest_packet(flooded[0].clone());
    assert_eq!(dm_texts(&opened.events), ["forward secret"]);
    assert_eq!(bob.prekeys.local.as_ref().unwrap().unconsumed(), before - 1);
}

#[test]
fn each_message_gets_its_own_prekey_and_redeposits_keep_theirs() {
    let (mut alice, _, bob) = mesh();
    let bob_key = bob.identity.noise_public();
    let first = alice.assign_prekey("M1", &bob_key).unwrap();
    let second = alice.assign_prekey("M2", &bob_key).unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(alice.assign_prekey("M1", &bob_key).unwrap().id, first.id);
}

#[test]
fn a_peer_seen_without_the_capability_gets_static_sealing() {
    let (mut alice, _, mut bob) = mesh();
    bob.prekeys.local = None;
    let mut downgraded = bob.build_announce().unwrap();
    downgraded.timestamp += 5;
    sign_packet(&mut downgraded, bob.identity.signing_key());
    alice.ingest_packet(downgraded);
    assert!(alice.assign_prekey("M1", &bob.identity.noise_public()).is_none());
}

#[test]
fn bundles_wait_for_their_owners_announce() {
    let (mut bob, mut dave) = (publisher("bob"), router("dave"));
    dave.ingest_packet(bob.build_prekey_bundle(false).unwrap());
    assert!(dave.prekeys.bundles.is_empty(), "no announce-bound key yet");
    meet(&bob, &mut dave);
    assert_eq!(dave.prekeys.bundles.len(), 1);
}

#[test]
fn forged_bundles_are_dropped() {
    let (mut bob, thief, mut dave) = (publisher("bob"), router("thief"), router("dave"));
    meet(&bob, &mut dave);
    meet(&thief, &mut dave);
    let genuine = bob.build_prekey_bundle(false).unwrap();

    let mut resigned = genuine.clone();
    resigned.timestamp += 1;
    sign_packet(&mut resigned, thief.identity.signing_key());
    dave.ingest_packet(resigned);
    assert!(dave.prekeys.bundles.is_empty(), "packet signature must be the owner's");

    let mut rehomed = genuine.clone();
    rehomed.sender_id = thief.identity.sender_id();
    rehomed.timestamp += 2;
    sign_packet(&mut rehomed, thief.identity.signing_key());
    dave.ingest_packet(rehomed);
    assert!(dave.prekeys.bundles.is_empty(), "only the owner may publish its bundle");

    let mut bundle = PrekeyBundle::decode(&genuine.payload).unwrap();
    bundle.generated_at += 1;
    let mut tampered = genuine.clone();
    tampered.payload = bundle.encode().unwrap();
    tampered.timestamp += 3;
    sign_packet(&mut tampered, bob.identity.signing_key());
    dave.ingest_packet(tampered);
    assert!(dave.prekeys.bundles.is_empty(), "bundle signature covers its contents");

    dave.ingest_packet(genuine);
    assert_eq!(dave.prekeys.bundles.len(), 1);
}

#[test]
fn only_verified_bundles_are_relayed() {
    let (mut bob, thief, mut dave) = (publisher("bob"), router("thief"), router("dave"));
    let genuine = bob.build_prekey_bundle(false).unwrap();
    assert!(dave.ingest_packet(genuine.clone()).relay.is_none(), "parked for the announce, not relayed");
    meet(&bob, &mut dave);
    assert_eq!(dave.prekeys.bundles.len(), 1, "the drained bundle is cached");
    meet(&thief, &mut dave);

    let mut resigned = genuine.clone();
    resigned.timestamp += 1;
    sign_packet(&mut resigned, thief.identity.signing_key());
    assert!(dave.ingest_packet(resigned).relay.is_none(), "bad packet signature");

    let mut rehomed = genuine.clone();
    rehomed.sender_id = thief.identity.sender_id();
    rehomed.timestamp += 2;
    sign_packet(&mut rehomed, thief.identity.signing_key());
    assert!(dave.ingest_packet(rehomed).relay.is_none(), "not from the owner");

    let mut garbled = genuine.clone();
    garbled.payload = vec![1, 2, 3];
    garbled.timestamp += 3;
    sign_packet(&mut garbled, bob.identity.signing_key());
    assert!(dave.ingest_packet(garbled).relay.is_none(), "undecodable");

    let fresh = bob.build_prekey_bundle(true).unwrap();
    let relay = dave.ingest_packet(fresh.clone()).relay.expect("a verified bundle relays");
    assert_eq!(relay.payload, fresh.payload);
    assert!(relay.ttl < fresh.ttl);
}

fn filter_claims(asks: &[Packet], packet: &Packet) -> bool {
    let id = witchat_protocol::gcs::packet_id(packet);
    asks.iter().any(|ask| {
        let req = witchat_protocol::RequestSync::decode(&ask.payload).unwrap();
        witchat_protocol::gcs::Membership::new(req.p, req.m, &req.data).might_contain(&id)
    })
}

/// Alice holds Bob's announce and bundle; Eve has just met Alice and asks.
/// Packet ids hash the wall-clock timestamp, so about 1 run in 128 Eve's
/// 1% filter wrongly claims Bob's announce and Alice rightly withholds it
/// (the next round brings it). Those runs start over with fresh keys.
fn eve_asks_alice() -> (MeshRouter, MeshRouter, MeshRouter, Vec<Packet>) {
    for _ in 0..16 {
        let (mut alice, _, bob) = mesh();
        let bob_announce = bob.build_announce().unwrap();
        alice.ingest_packet(bob_announce.clone());
        let mut eve = router("eve");
        alice.ingest_packet(eve.build_announce().unwrap());
        let asks = of_type(&meet(&alice, &mut eve).outbox, MessageType::RequestSync);
        if !filter_claims(&asks, &bob_announce) {
            return (alice, eve, bob, asks);
        }
    }
    panic!("16 filter false positives in a row");
}

#[test]
fn neighbors_learn_bundles_by_gossip_sync() {
    let (mut alice, mut eve, bob, asks) = eve_asks_alice();
    assert_eq!(asks.len(), 4, "public, prekey, fragment and board rounds");
    let mut to_eve = Vec::new();
    for ask in asks {
        to_eve.extend(alice.ingest_packet(ask).outbox);
    }
    assert!(!of_type(&to_eve, MessageType::PrekeyBundle).is_empty());
    // Over Alice's link: she is the one Eve asked, not Bob.
    let via = alice.local_peer_id();
    for p in to_eve {
        eve.ingest_via(&p.encode(true).unwrap(), Some(&via));
    }
    assert_eq!(eve.prekeys.bundles.len(), 1, "bob's announce came along and bound the bundle");
    assert!(eve.peers.get(&bob.local_peer_id()).is_some());
    assert_eq!(eve.sync_stats().held_bundles, 1);
}

#[test]
fn a_forged_sync_replay_cannot_rebind_a_known_peer() {
    let (mut alice, _, bob) = mesh();
    let thief = router("thief");
    let mut forged = bob.build_announce().unwrap();
    let mut ann = witchat_protocol::Announcement::decode(&forged.payload).unwrap();
    ann.signing_public_key = thief.identity.signing_public().to_vec();
    forged.payload = ann.encode().unwrap();
    forged.is_rsr = true;
    forged.ttl = 0;
    forged.timestamp += 7;
    sign_packet(&mut forged, thief.identity.signing_key());
    alice.ingest_packet(forged);
    let peer = alice.peers.get(&bob.local_peer_id()).unwrap();
    assert_eq!(peer.signing_public_key, bob.identity.signing_public().to_vec());
    assert!(peer.verified);
}

#[test]
fn local_store_retires_tops_up_and_moves_forward() {
    let mut local = LocalPrekeys::default();
    let (keys, t0) = local.current(1_000);
    assert_eq!(keys.len(), 8);
    assert!(local.take_dirty());
    let id = keys[0].id;
    assert!(local.mark_consumed(id, 2_000));
    assert!(!local.mark_consumed(id, 2_001), "redelivery");
    assert!(local.secret_for(id, 2_000 + local::GRACE_MS).is_some(), "grace");
    let (keys, t1) = local.current(2_000);
    assert_eq!(keys.len(), 7);
    assert!(t1 > t0);
    for k in &keys[..5] {
        local.mark_consumed(k.id, 3_000);
    }
    assert!(local.replenish(3_000), "below three tops up");
    assert_eq!(local.unconsumed(), 8);
    local.replenish(3_000 + local::GRACE_MS + 1);
    assert!(local.secret_for(id, 3_000 + local::GRACE_MS + 1).is_none(), "grace over");
}

#[test]
fn bundle_store_keeps_used_ids_across_updates() {
    let mut store = BundleStore::default();
    let key = [7; 32];
    let prekeys = |ids: &[u32]| ids.iter().map(|&id| Prekey { id, public: [id as u8; 32] }).collect();
    let bundle = |ids: &[u32], at| PrekeyBundle {
        noise_static: key,
        prekeys: prekeys(ids),
        generated_at: at,
        signature: [0; 64],
    };
    assert!(store.ingest(&bundle(&[1, 2, 3], 10), KEY, 10));
    assert!(!store.ingest(&bundle(&[1, 2, 3], 10), KEY, 11), "not newer");
    assert_eq!(store.assign("M1", &key, 20).unwrap().id, 1);
    assert!(store.ingest(&bundle(&[1, 2, 3, 4], 30), KEY, 30));
    assert_eq!(store.assign("M2", &key, 40).unwrap().id, 2, "1 stays used");
    assert_eq!(store.assign("M1", &key, 40).unwrap().id, 1);
    assert!(store.assign("M3", &key, 30 + bundles::MAX_AGE_FOR_SEALING_MS + 1).is_none(), "stale");
    let reloaded = BundleStore::from_saved(store.saved());
    assert_eq!(reloaded.len(), 1);
}

#[test]
fn bundle_store_refuses_bundles_outside_the_clock_window() {
    let mut store = BundleStore::default();
    let key = [9; 32];
    let bundle =
        |at, keys: Vec<Prekey>| PrekeyBundle { noise_static: key, prekeys: keys, generated_at: at, signature: [0; 64] };
    let one = || vec![Prekey { id: 1, public: [1; 32] }];
    let now = 100 * bundles::MAX_AGE_FOR_SEALING_MS;
    assert!(!store.ingest(&bundle(now, Vec::new()), KEY, now), "no keys");
    assert!(!store.ingest(&bundle(now - bundles::MAX_AGE_FOR_SEALING_MS - 1, one()), KEY, now), "too old");
    assert!(!store.ingest(&bundle(now + bundles::MAX_FUTURE_SKEW_MS + 1, one()), KEY, now), "too far ahead");
    assert!(store.ingest(&bundle(now + bundles::MAX_FUTURE_SKEW_MS, one()), KEY, now), "within drift");
    assert!(!store.ingest(&bundle(now, one()), KEY, now), "an older generation of a fresh bundle");
    // Clocks settle back: the held generation is now beyond drift, so a
    // genuine later bundle with a smaller generation replaces it.
    let later = now - 2 * bundles::MAX_FUTURE_SKEW_MS;
    assert!(store.ingest(&bundle(later - 1, one()), KEY, later), "a held bundle outside the window yields");
    assert!(store.assign("M1", &key, later).is_some());
}

#[test]
fn bundle_store_forgets_usage_of_regenerated_keys() {
    let mut store = BundleStore::default();
    let key = [8; 32];
    let bundle = |at, keys: &[(u32, u8)]| PrekeyBundle {
        noise_static: key,
        prekeys: keys.iter().map(|&(id, k)| Prekey { id, public: [k; 32] }).collect(),
        generated_at: at,
        signature: [0; 64],
    };
    assert!(store.ingest(&bundle(10, &[(1, 1), (2, 2)]), KEY, 10));
    assert_eq!(store.assign("M1", &key, 10).unwrap().id, 1);
    assert_eq!(store.assign("M2", &key, 10).unwrap().id, 2);
    // A restore minted a fresh key at id 1; id 2 is unchanged.
    assert!(store.ingest(&bundle(20, &[(1, 9), (2, 2)]), KEY, 20));
    let reused = store.assign("M3", &key, 20).unwrap();
    assert_eq!((reused.id, reused.public), (1, [9; 32]), "the new key at id 1 is unused");
    assert_eq!(store.assign("M2", &key, 20).unwrap().id, 2, "id 2 keeps its message");
    assert!(store.assign("M4", &key, 20).is_none(), "both keys spent");
}

/// The signing key a test bundle store verified with.
const KEY: &[u8] = &[0xaa; 32];

#[test]
fn a_new_signing_key_replaces_the_held_bundle_and_its_record() {
    let mut store = BundleStore::default();
    let noise = [6; 32];
    let bundle = |at| PrekeyBundle {
        noise_static: noise,
        prekeys: vec![Prekey { id: 1, public: [1; 32] }, Prekey { id: 2, public: [2; 32] }],
        generated_at: at,
        signature: [0; 64],
    };
    let rotated: &[u8] = &[0xbb; 32];
    assert!(store.ingest(&bundle(20), KEY, 20));
    assert_eq!(store.assign("M1", &noise, 20).unwrap().id, 1);
    assert!(store.ingest(&bundle(10), rotated, 21), "an older generation under a new key still replaces");
    assert_eq!(store.assign("M2", &noise, 21).unwrap().id, 1, "the old sealing record is gone");
    assert!(!store.ingest(&bundle(10), rotated, 22), "same key, not newer");
}

#[test]
fn a_session_proven_signing_key_purges_bundles_verified_under_another() {
    let mut store = BundleStore::default();
    let noise = [5; 32];
    let bundle = PrekeyBundle {
        noise_static: noise,
        prekeys: vec![Prekey { id: 1, public: [1; 32] }],
        generated_at: 10,
        signature: [0; 64],
    };
    assert!(store.ingest(&bundle, KEY, 10));
    assert!(!store.invalidate(&noise, KEY), "the proven key verified it");
    assert_eq!(store.len(), 1);
    assert!(store.invalidate(&noise, &[0xbb; 32]));
    assert!(store.is_empty());
    assert!(store.assign("M1", &noise, 10).is_none());
}

/// Run a Noise handshake from `a` to `b` until both outboxes drain.
fn secure(a: &mut MeshRouter, b: &mut MeshRouter) {
    let mut to_b = vec![a.ensure_session(&b.local_peer_id()).unwrap()];
    for _ in 0..10 {
        let mut to_a = Vec::new();
        for p in std::mem::take(&mut to_b) {
            to_a.extend(b.ingest_packet(p).outbox);
        }
        for p in to_a {
            to_b.extend(a.ingest_packet(p).outbox);
        }
        if to_b.is_empty() {
            break;
        }
    }
    assert!(a.sessions.is_ready(&b.local_peer_id()));
}

#[test]
fn a_session_keeps_the_owners_bundle_and_drops_one_signed_by_another_key() {
    let (mut alice, _, mut bob) = mesh();
    secure(&mut alice, &mut bob);
    assert_eq!(alice.prekeys.bundles.len(), 1, "bob's own key verified it");

    let (mut alice, _, mut bob) = mesh();
    let packet = bob.build_prekey_bundle(true).unwrap();
    let held = PrekeyBundle::decode(&packet.payload).unwrap();
    assert!(alice.prekeys.bundles.ingest(&held, &[0xbb; 32], now_millis()), "as if verified by another key");
    secure(&mut alice, &mut bob);
    assert!(alice.prekeys.bundles.is_empty(), "the session named bob's real key");
}
