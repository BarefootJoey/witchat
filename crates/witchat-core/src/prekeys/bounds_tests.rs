//! Exact edges of the prekey stores and the bundle handler: iOS
//! constants, the rebroadcast interval, the parking and peer caps, the
//! sealing age, and when the local batch tops up, changes and saves.

use super::bundles::{MAX_AGE_FOR_SEALING_MS, MAX_FUTURE_SKEW_MS};
use super::local::GRACE_MS;
use super::*;
use witchat_crypto::Identity;

const KEY: &[u8] = &[0xaa; 32];

fn bundle(noise: [u8; 32], generated_at: u64) -> PrekeyBundle {
    PrekeyBundle {
        noise_static: noise,
        prekeys: vec![Prekey { id: 1, public: [1; 32] }],
        generated_at,
        signature: [0; 64],
    }
}

#[test]
fn constants_match_ios() {
    assert_eq!(REBROADCAST, Duration::from_secs(3_600));
    assert_eq!(MAX_AGE_FOR_SEALING_MS, 604_800_000);
    assert_eq!(MAX_FUTURE_SKEW_MS, 300_000);
    assert_eq!(GRACE_MS, 172_800_000);
}

#[test]
fn the_bundle_is_rebroadcast_once_the_hour_is_up() {
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    bob.enable_prekeys(LocalPrekeys::default());
    let start = Instant::now();
    assert!(bob.build_prekey_bundle_at(false, start).is_some());
    assert!(bob.build_prekey_bundle_at(false, start + REBROADCAST - Duration::from_millis(1)).is_none());
    assert!(bob.build_prekey_bundle_at(false, start + REBROADCAST).is_some(), "due at the hour");
}

#[test]
fn bundles_park_up_to_the_cap_and_a_parked_owner_can_update() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let unbound = |r: &MeshRouter| r.stats().drops.get("prekey bundle unbound").copied().unwrap_or(0);
    let send = |alice: &mut MeshRouter, owner: u8, at: u64| {
        let b = bundle([owner; 32], at);
        let packet = Packet::new(MessageType::PrekeyBundle as u8, [owner; 8], b.encode().unwrap());
        alice.handle_prekey_bundle(&PeerId::from_noise_public_key(&b.noise_static), &packet, &mut Ingest::default());
    };
    for owner in 1..=u8::try_from(PENDING_CAP).unwrap() {
        send(&mut alice, owner, 1);
    }
    assert_eq!((alice.prekeys.pending.len(), unbound(&alice)), (PENDING_CAP, 0));
    send(&mut alice, 200, 1);
    assert_eq!((alice.prekeys.pending.len(), unbound(&alice)), (PENDING_CAP, 1), "a new owner past the cap");
    send(&mut alice, 1, 2);
    assert_eq!(unbound(&alice), 1, "an owner already parked replaces its bundle");
    let owner = PeerId::from_noise_public_key(&[1; 32]);
    let parked = PrekeyBundle::decode(&alice.prekeys.pending[&owner.hex].payload).unwrap();
    assert_eq!(parked.generated_at, 2);
}

#[test]
fn a_signing_key_is_bound_only_to_the_announced_noise_key() {
    let bob = MeshRouter::new(Identity::generate("bob"));
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    alice.ingest_packet(bob.build_announce().unwrap());
    let id = bob.local_peer_id();
    assert_eq!(
        alice.bound_signing_key(&id, &bob.identity.noise_public()),
        Some(bob.identity.signing_public().to_vec())
    );
    assert_eq!(alice.bound_signing_key(&id, &[9; 32]), None);
}

#[test]
fn the_bundle_store_holds_two_hundred_peers() {
    let mut store = BundleStore::default();
    assert!(store.is_empty());
    assert!(!store.take_dirty());
    for owner in 0..200u16 {
        let mut noise = [0; 32];
        noise[..2].copy_from_slice(&owner.to_be_bytes());
        assert!(store.ingest(&bundle(noise, 10), KEY, 10 + u64::from(owner)));
    }
    assert_eq!(store.len(), 200, "the cap itself is kept");
    assert!(!store.is_empty());
    assert!(store.take_dirty());
    assert!(!store.take_dirty(), "once per change");
    assert!(store.ingest(&bundle([0xff; 32], 10), KEY, 500));
    assert_eq!(store.len(), 200);
    assert!(store.assign("m", &[0; 32], 500).is_none(), "the least recently used went");
}

#[test]
fn a_bundle_seals_until_exactly_the_sealing_age() {
    let mut store = BundleStore::default();
    assert!(store.ingest(&bundle([4; 32], 1_000), KEY, 1_000));
    assert!(store.assign("m1", &[4; 32], 1_000 + MAX_AGE_FOR_SEALING_MS).is_some(), "the age is inclusive");
    assert!(store.assign("m2", &[4; 32], 1_001 + MAX_AGE_FOR_SEALING_MS).is_none());
}

#[test]
fn a_consumed_key_stays_through_the_grace() {
    let mut local = LocalPrekeys::default();
    let (keys, _) = local.current(0);
    assert!(local.mark_consumed(keys[0].id, 0));
    local.replenish(1);
    assert!(local.secret_for(keys[0].id, 1).is_some());
}

#[test]
fn exactly_three_unconsumed_keys_do_not_top_up() {
    let mut local = LocalPrekeys::default();
    let (keys, _) = local.current(0);
    for key in &keys[..keys.len() - 3] {
        assert!(local.mark_consumed(key.id, 0));
    }
    assert!(!local.replenish(1), "three left, nothing to add");
    assert_eq!(local.unconsumed(), 3);
    assert!(local.mark_consumed(keys[keys.len() - 1].id, 1));
    assert!(local.replenish(2));
    assert_eq!(local.unconsumed(), keys.len());
}

#[test]
fn replenish_reports_changes_and_saves_dropped_records() {
    let mut local = LocalPrekeys::default();
    let (keys, _) = local.current(0);
    let _ = local.take_dirty();
    assert!(!local.replenish(1));
    assert!(!local.take_dirty(), "nothing changed, nothing to save");

    // Retire one key; once its grace is over the record goes, the published set does not change.
    assert!(local.mark_consumed(keys[0].id, 1));
    let _ = local.take_dirty();
    let after_grace = 2 + GRACE_MS;
    assert!(!local.replenish(after_grace));
    assert!(local.take_dirty(), "the dropped record is saved");
    assert!(local.secret_for(keys[0].id, 1).is_none());
}

#[test]
fn keys_aging_out_change_the_bundle_without_a_top_up() {
    let mut local = LocalPrekeys::default();
    let (keys, _) = local.current(0);
    // Six consumed at 0 leave two; the top-up at 1 mints six more.
    for key in &keys[..keys.len() - 2] {
        assert!(local.mark_consumed(key.id, 0));
    }
    let later = 1_000_000;
    assert!(local.replenish(later));
    assert_eq!(local.unconsumed(), keys.len());
    // The two minted at 0 age out; six minted later remain, so no top-up.
    let thirty_days = 30 * 24 * 60 * 60 * 1000;
    assert!(local.replenish(thirty_days + 1), "the published set shrank");
    assert_eq!(local.unconsumed(), keys.len() - 2);
    assert!(!local.replenish(thirty_days + 1));
}
