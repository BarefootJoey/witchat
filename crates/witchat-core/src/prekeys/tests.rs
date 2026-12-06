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
    let pending = dave.ingest_packet(bob.build_prekey_bundle(false).unwrap());
    assert!(pending.relay.is_none());
    assert!(!pending.accepted);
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
    let rejected = dave.ingest_packet(resigned);
    assert!(!rejected.accepted);
    assert!(rejected.relay.is_none());
    assert!(dave.prekeys.bundles.is_empty(), "packet signature must be the owner's");

    let mut rehomed = genuine.clone();
    rehomed.sender_id = thief.identity.sender_id();
    rehomed.timestamp += 2;
    sign_packet(&mut rehomed, thief.identity.signing_key());
    let rejected = dave.ingest_packet(rehomed);
    assert!(!rejected.accepted);
    assert!(rejected.relay.is_none());
    assert!(dave.prekeys.bundles.is_empty(), "only the owner may publish its bundle");

    let mut bundle = PrekeyBundle::decode(&genuine.payload).unwrap();
    bundle.generated_at += 1;
    let mut tampered = genuine.clone();
    tampered.payload = bundle.encode().unwrap();
    tampered.timestamp += 3;
    sign_packet(&mut tampered, bob.identity.signing_key());
    let rejected = dave.ingest_packet(tampered);
    assert!(!rejected.accepted);
    assert!(rejected.relay.is_none());
    assert!(dave.prekeys.bundles.is_empty(), "bundle signature covers its contents");

    dave.ingest_packet(genuine);
    assert_eq!(dave.prekeys.bundles.len(), 1);
}

#[test]
fn neighbors_learn_bundles_by_gossip_sync() {
    let (mut alice, _, bob) = mesh();
    let mut eve = router("eve");
    let asks = of_type(&meet(&alice, &mut eve).outbox, MessageType::RequestSync);
    assert_eq!(asks.len(), 3, "public, prekey and fragment rounds");
    let mut to_eve = Vec::new();
    for ask in asks {
        to_eve.extend(alice.ingest_packet(ask).outbox);
    }
    assert!(!of_type(&to_eve, MessageType::PrekeyBundle).is_empty());
    for p in to_eve {
        eve.ingest_packet(p);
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
    assert!(store.ingest(&bundle(&[1, 2, 3], 10), 10));
    assert!(!store.ingest(&bundle(&[1, 2, 3], 10), 11), "not newer");
    assert_eq!(store.assign("M1", &key, 20).unwrap().id, 1);
    assert!(store.ingest(&bundle(&[1, 2, 3, 4], 30), 30));
    assert_eq!(store.assign("M2", &key, 40).unwrap().id, 2, "1 stays used");
    assert_eq!(store.assign("M1", &key, 40).unwrap().id, 1);
    assert!(store.assign("M3", &key, 30 + bundles::MAX_AGE_FOR_SEALING_MS + 1).is_none(), "stale");
    let reloaded = BundleStore::from_saved(store.saved());
    assert_eq!(reloaded.len(), 1);
}

#[test]
fn unverified_bundle_does_not_complete_its_fragment_stream() {
    let (mut bob, thief, mut dave) = (publisher("bob"), router("thief"), router("dave"));
    meet(&bob, &mut dave);
    let genuine = bob.build_prekey_bundle(false).unwrap();
    let mut forged = genuine.clone();
    sign_packet(&mut forged, thief.identity.signing_key());
    let pieces = witchat_protocol::split_packet(&forged, Some(64)).unwrap();
    let id = witchat_protocol::Fragment::decode(&pieces[0].payload).unwrap().id;
    for piece in pieces {
        let rejected = dave.ingest_packet(piece);
        assert!(!rejected.accepted);
        assert!(rejected.relay.is_none());
    }
    assert!(!dave.completed_streams.contains(&(genuine.sender_id, id)));
    for mut piece in witchat_protocol::split_packet(&genuine, Some(64)).unwrap() {
        let mut fragment = witchat_protocol::Fragment::decode(&piece.payload).unwrap();
        fragment.id = id;
        piece.payload = fragment.encode();
        dave.ingest_packet(piece);
    }
    assert_eq!(dave.prekeys.bundles.len(), 1);
    assert!(dave.completed_streams.contains(&(genuine.sender_id, id)));
}

#[test]
fn a_deferred_live_bundle_is_relayed_once_its_announce_verifies() {
    let (mut bob, mut dave) = (publisher("bob"), router("dave"));
    let bundle = bob.build_prekey_bundle(false).unwrap();
    let parked = dave.ingest_packet(bundle.clone());
    assert!(!parked.accepted && parked.relay.is_none(), "unverified bundles wait for their owner");
    let announce = dave.ingest_packet(bob.build_announce().unwrap());
    let relayed = of_type(&announce.relays, MessageType::PrekeyBundle);
    assert_eq!(relayed.len(), 1, "a peer that can only hear us still gets the publication");
    assert_eq!(dave.prekeys.bundles.len(), 1);
    let live = dave.ingest_packet(bundle);
    assert!(live.relay.is_none(), "the live copy is already accounted for");
}

#[test]
fn a_sync_response_bundle_does_not_shadow_the_live_relay() {
    let (mut bob, mut dave) = (publisher("bob"), router("dave"));
    meet(&bob, &mut dave);
    let live = bob.build_prekey_bundle(false).unwrap();
    let mut historical = live.clone();
    historical.is_rsr = true;
    let replay = dave.ingest_packet(historical);
    assert!(replay.accepted, "a historical bundle is still verified and cached");
    assert!(replay.relay.is_none() && replay.duplicate.is_none(), "ttl 0 cannot be relayed");
    let forwarded = dave.ingest_packet(live);
    assert!(forwarded.relay.is_some(), "the first live copy still reaches the relay path");
}

#[test]
fn an_equal_historical_copy_does_not_replace_a_parked_live_bundle() {
    let (mut bob, mut dave) = (publisher("bob"), router("dave"));
    let live = bob.build_prekey_bundle(false).unwrap();
    let parked = dave.ingest_packet(live.clone());
    assert!(!parked.accepted && parked.relay.is_none(), "unverified bundles wait for their owner");
    let mut historical = live.clone();
    historical.is_rsr = true;
    dave.ingest_packet(historical);
    let announce = dave.ingest_packet(bob.build_announce().unwrap());
    assert_eq!(of_type(&announce.relays, MessageType::PrekeyBundle).len(), 1, "the parked live copy relays");
    assert_eq!(dave.prekeys.bundles.len(), 1);
}

#[test]
fn an_older_live_publication_cannot_replace_a_parked_newer_bundle() {
    let (mut bob, mut dave) = (publisher("bob"), router("dave"));
    let newer = bob.build_prekey_bundle(false).unwrap();
    let mut older = newer.clone();
    let mut old_bundle = PrekeyBundle::decode(&older.payload).unwrap();
    old_bundle.generated_at -= 1;
    prekey::sign_bundle(&mut old_bundle, bob.identity.signing_key());
    older.payload = old_bundle.encode().unwrap();
    sign_packet(&mut older, bob.identity.signing_key());

    dave.ingest_packet(newer.clone());
    dave.ingest_packet(older);
    let completed = dave.ingest_packet(bob.build_announce().unwrap());
    let relays = of_type(&completed.relays, MessageType::PrekeyBundle);
    assert_eq!(relays.len(), 1);
    assert_eq!(relays[0].payload, newer.payload);
}

#[test]
fn an_equal_live_copy_replaces_a_parked_historical_bundle() {
    let (mut bob, mut dave) = (publisher("bob"), router("dave"));
    let live = bob.build_prekey_bundle(false).unwrap();
    let mut historical = live.clone();
    historical.is_rsr = true;
    historical.ttl = 0;
    dave.ingest_packet(historical);
    dave.ingest_packet(live);
    let completed = dave.ingest_packet(bob.build_announce().unwrap());
    assert_eq!(of_type(&completed.relays, MessageType::PrekeyBundle).len(), 1);
}

#[test]
fn a_parked_historical_bundle_caches_without_relaying() {
    let (mut bob, mut dave) = (publisher("bob"), router("dave"));
    let mut historical = bob.build_prekey_bundle(false).unwrap();
    historical.is_rsr = true;
    dave.ingest_packet(historical);
    let announce = dave.ingest_packet(bob.build_announce().unwrap());
    assert_eq!(dave.prekeys.bundles.len(), 1, "the historical copy is still cached");
    assert!(of_type(&announce.relays, MessageType::PrekeyBundle).is_empty(), "ttl 0 cannot be relayed");
    assert!(of_type(&announce.outbox, MessageType::PrekeyBundle).is_empty(), "not the ordinary outbound path");
}

#[test]
fn a_deferred_bundle_relay_rides_the_relay_path_not_the_outbox() {
    let (mut bob, mut dave) = (publisher("bob"), router("dave"));
    let bundle = bob.build_prekey_bundle(false).unwrap();
    dave.ingest_packet(bundle);
    let announce = dave.ingest_packet(bob.build_announce().unwrap());
    let deferred = of_type(&announce.relays, MessageType::PrekeyBundle);
    assert_eq!(deferred.len(), 1, "the deferred bundle rides the ingest's extra relays");
    assert!(of_type(&announce.outbox, MessageType::PrekeyBundle).is_empty(), "not the ordinary outbound path");
    let first = announce.relay.expect("the announce itself still relays");
    assert_eq!(first.type_id, MessageType::Announce as u8, "the announce keeps the relay slot");
}
