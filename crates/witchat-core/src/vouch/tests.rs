use super::*;
use witchat_crypto::{sign_packet, Identity};
use witchat_protocol::vouch::{VouchAttestation, MAX_AGE_MS};
use witchat_protocol::{Announcement, MessageType, Packet, DEFAULT_TTL};

const DAY: u64 = 24 * 60 * 60 * 1000;

fn router(name: &str) -> MeshRouter {
    MeshRouter::new(Identity::generate(name))
}

fn fp(r: &MeshRouter) -> String {
    r.local_fingerprint()
}

fn verify(r: &mut MeshRouter, who: &[&MeshRouter]) {
    r.set_trust(who.iter().map(|p| (fp(p), 1)).collect(), VouchBook::default());
}

/// Deliver packets back and forth until both outboxes drain.
fn pump(a: &mut MeshRouter, b: &mut MeshRouter, first: Vec<Packet>) -> (Vec<MeshEvent>, Vec<MeshEvent>) {
    let (mut a_events, mut b_events) = (Vec::new(), Vec::new());
    let (mut to_b, mut to_a) = (first, Vec::new());
    for _ in 0..10 {
        for pkt in std::mem::take(&mut to_b) {
            let ing = b.ingest_packet(pkt);
            b_events.extend(ing.events);
            to_a.extend(ing.outbox);
        }
        for pkt in std::mem::take(&mut to_a) {
            let ing = a.ingest_packet(pkt);
            a_events.extend(ing.events);
            to_b.extend(ing.outbox);
        }
        if to_b.is_empty() {
            break;
        }
    }
    (a_events, b_events)
}

fn secure(a: &mut MeshRouter, b: &mut MeshRouter) -> (Vec<MeshEvent>, Vec<MeshEvent>) {
    let hs = a.ensure_session(&b.local_peer_id()).unwrap();
    let events = pump(a, b, vec![hs]);
    assert!(a.sessions.is_ready(&b.local_peer_id()));
    events
}

fn book_events(events: &[MeshEvent]) -> usize {
    events.iter().filter(|e| matches!(e, MeshEvent::VouchBook(_))).count()
}

/// Alice verified Bob and Carol and has heard Carol; Bob verified Alice.
fn scene() -> (MeshRouter, MeshRouter, MeshRouter) {
    let (mut alice, mut bob, carol) = (router("alice"), router("bob"), router("carol"));
    verify(&mut alice, &[&bob, &carol]);
    verify(&mut bob, &[&alice]);
    alice.ingest_packet(carol.build_announce().unwrap());
    (alice, bob, carol)
}

fn deliver_vouch(from: &mut MeshRouter, to: &mut MeshRouter, attestations: &[VouchAttestation]) -> Ingest {
    let payload = encode_batch(attestations).unwrap();
    let packet = from.encrypt_typed(&to.local_peer_id(), NoisePayloadType::Vouch, &payload).unwrap();
    to.ingest_packet(packet)
}

#[test]
fn a_session_with_a_verified_peer_carries_a_vouch_that_makes_the_vouchee_vouched() {
    let (mut alice, mut bob, carol) = scene();
    assert!(!bob.is_vouched(&fp(&carol)));
    let (alice_events, bob_events) = secure(&mut alice, &mut bob);
    assert!(bob.is_vouched(&fp(&carol)));
    assert!(!bob.is_vouched(&fp(&alice)), "verified is not also vouched");
    assert!(bob.vouch_book().bound_keys.contains_key(&fp(&carol)), "the attested key is bound");
    assert!(alice.vouch_book().batch_sent.contains_key(&fp(&bob)));
    assert!(book_events(&alice_events) > 0 && book_events(&bob_events) > 0, "both sides seal the change");
}

#[test]
fn no_vouch_goes_to_a_peer_we_did_not_verify() {
    let (mut alice, mut bob, carol) = scene();
    verify(&mut alice, &[&carol]);
    secure(&mut alice, &mut bob);
    assert!(!bob.is_vouched(&fp(&carol)));
    assert!(alice.vouch_book().batch_sent.is_empty());
}

#[test]
fn a_batch_from_a_peer_we_did_not_verify_is_ignored() {
    let (mut alice, mut bob, carol) = scene();
    verify(&mut bob, &[]);
    secure(&mut alice, &mut bob);
    assert!(!bob.is_vouched(&fp(&carol)));
    assert!(bob.vouch_book().vouches.is_empty());
}

#[test]
fn a_peer_gets_one_batch_a_day() {
    let (mut alice, mut bob, _carol) = scene();
    secure(&mut alice, &mut bob);
    let bob_id = bob.local_peer_id();
    assert!(!alice.attempt_vouch(&bob_id, &mut Ingest::default()));
    *alice.vouch.book.batch_sent.get_mut(&fp(&bob)).unwrap() -= DAY;
    assert!(alice.attempt_vouch(&bob_id, &mut Ingest::default()));
}

#[test]
fn a_peer_announcing_capabilities_without_vouch_gets_none() {
    let (mut alice, mut bob, carol) = scene();
    let mut ann =
        Announcement::new("bob", bob.identity.noise_public().to_vec(), bob.identity.signing_public().to_vec());
    ann.capabilities = Some(PeerCapabilities { raw: PeerCapabilities::BOARD });
    let mut packet = Packet::new(MessageType::Announce as u8, bob.identity.sender_id(), ann.encode().unwrap());
    packet.ttl = DEFAULT_TTL;
    sign_packet(&mut packet, bob.identity.signing_key());
    alice.ingest_packet(packet);
    secure(&mut alice, &mut bob);
    assert!(!bob.is_vouched(&fp(&carol)));
}

#[test]
fn an_unknown_capability_set_still_gets_a_batch() {
    let (mut alice, mut bob, carol) = scene();
    assert!(alice.peers.get(&bob.local_peer_id()).is_none());
    secure(&mut alice, &mut bob);
    assert!(bob.is_vouched(&fp(&carol)));
}

#[test]
fn a_forged_or_expired_attestation_is_dropped() {
    let (mut alice, mut bob, carol) = scene();
    verify(&mut alice, &[&carol]);
    secure(&mut alice, &mut bob);
    let carol_fp = <[u8; 32]>::try_from(hexutil::decode(&fp(&carol)).unwrap()).unwrap();
    let now = now_millis();
    let forger = Identity::generate("mallory");
    let forged = sign_vouch(carol_fp, carol.identity.signing_public(), now, forger.signing_key());
    let stale =
        sign_vouch(carol_fp, carol.identity.signing_public(), now - MAX_AGE_MS - DAY, alice.identity.signing_key());
    let ing = deliver_vouch(&mut alice, &mut bob, &[forged, stale]);
    assert_eq!(book_events(&ing.events), 0);
    assert!(!bob.is_vouched(&fp(&carol)));
    let good = sign_vouch(carol_fp, carol.identity.signing_public(), now, alice.identity.signing_key());
    let ing = deliver_vouch(&mut alice, &mut bob, &[good]);
    assert_eq!(book_events(&ing.events), 1, "one book update for the accepted batch");
    assert!(bob.is_vouched(&fp(&carol)), "the same path accepts a genuine one");
}

#[test]
fn a_batch_is_due_a_full_day_after_the_last() {
    assert_eq!(BATCH_INTERVAL_MS, 86_400_000);
    assert!(batch_due(None, 0));
    assert!(!batch_due(Some(1_000), 999 + BATCH_INTERVAL_MS));
    assert!(batch_due(Some(1_000), 1_000 + BATCH_INTERVAL_MS));
    assert!(!batch_due(Some(5_000), 1_000), "a batch stamped ahead of our clock still waits");
}

#[test]
fn each_fingerprint_finds_its_own_announced_signing_key() {
    let (mut alice, bob, carol) = scene();
    alice.ingest_packet(bob.build_announce().unwrap());
    assert_eq!(alice.signing_key_for(&fp(&bob)), Some(bob.identity.signing_public().to_vec()));
    assert_eq!(alice.signing_key_for(&fp(&carol)), Some(carol.identity.signing_public().to_vec()));
    assert_eq!(alice.signing_key_for(&"00".repeat(32)), None);
}

#[test]
fn an_attestation_off_the_key_a_session_proved_is_rejected() {
    let (mut alice, mut bob, carol) = scene();
    verify(&mut alice, &[&carol]);
    let mut book = VouchBook::default();
    book.bind(&fp(&carol), &hexutil::encode(&Identity::generate("other").signing_public()));
    bob.set_trust(vec![(fp(&alice), 1)], book);
    secure(&mut alice, &mut bob);
    let carol_fp = <[u8; 32]>::try_from(hexutil::decode(&fp(&carol)).unwrap()).unwrap();
    let a = sign_vouch(carol_fp, carol.identity.signing_public(), now_millis(), alice.identity.signing_key());
    deliver_vouch(&mut alice, &mut bob, &[a]);
    assert!(!bob.is_vouched(&fp(&carol)));
}

#[test]
fn a_vouchee_key_off_the_curve_is_rejected() {
    let (mut alice, mut bob, carol) = scene();
    verify(&mut alice, &[&carol]);
    secure(&mut alice, &mut bob);
    let carol_fp = <[u8; 32]>::try_from(hexutil::decode(&fp(&carol)).unwrap()).unwrap();
    let mut off_curve = [0u8; 32];
    off_curve[0] = 2;
    let a = sign_vouch(carol_fp, off_curve, now_millis(), alice.identity.signing_key());
    deliver_vouch(&mut alice, &mut bob, &[a]);
    assert!(!bob.is_vouched(&fp(&carol)));
}

#[test]
fn verifying_someone_runs_a_pass_over_connected_peers() {
    let (mut alice, mut bob, carol) = scene();
    verify(&mut alice, &[&carol]);
    alice.ingest_packet(bob.build_announce().unwrap());
    secure(&mut alice, &mut bob);
    assert!(alice.vouch_book().batch_sent.is_empty());
    let out = alice.set_verified(vec![(fp(&carol), 1), (fp(&bob), 2)]);
    assert_eq!(book_events(&out.events), 1);
    pump(&mut alice, &mut bob, out.outbox);
    assert!(bob.is_vouched(&fp(&carol)));
    alice.vouch.book.batch_sent.clear();
    let same = alice.set_verified(vec![(fp(&carol), 1), (fp(&bob), 2)]);
    assert!(same.outbox.is_empty(), "an unchanged set starts no pass");
}

#[test]
fn a_session_binds_the_peers_signing_key() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    secure(&mut alice, &mut bob);
    let bound = alice.vouch_book().bound_keys.get(&fp(&bob)).cloned();
    assert_eq!(bound, Some(hexutil::encode(&bob.identity.signing_public())));
}

mod book {
    use super::super::book::*;
    use std::collections::HashMap;
    use witchat_protocol::vouch::MAX_AGE_MS;

    const NOW: u64 = 1_765_000_000_000;

    fn verified(fps: &[&str]) -> HashMap<String, u64> {
        fps.iter().map(|f| (f.to_string(), 0)).collect()
    }

    #[test]
    fn record_keeps_only_vouches_from_our_verified_for_someone_we_have_not() {
        let mut b = VouchBook::default();
        let v = verified(&["alice", "dave"]);
        assert!(!b.record("carol", "carol", NOW, NOW, &v), "self-vouch");
        assert!(!b.record("carol", "mallory", NOW, NOW, &v), "unverified voucher");
        assert!(!b.record("dave", "alice", NOW, NOW, &v), "already verified vouchee");
        assert!(!b.record("carol", "alice", NOW - MAX_AGE_MS - 1, NOW, &v), "too old");
        assert!(!b.record("carol", "alice", NOW + 2 * 60 * 60 * 1000, NOW, &v), "from the future");
        assert!(b.record("carol", "alice", NOW, NOW, &v));
        assert!(b.is_vouched("carol", NOW, &v));
    }

    #[test]
    fn a_repeat_voucher_keeps_its_newest_time() {
        let mut b = VouchBook::default();
        let v = verified(&["alice"]);
        assert!(b.record("carol", "alice", NOW, NOW, &v));
        assert!(b.record("carol", "alice", NOW - 5, NOW, &v));
        assert_eq!(b.vouches["carol"], vec![VouchRecord { voucher: "alice".into(), timestamp_ms: NOW }]);
    }

    #[test]
    fn only_the_eight_newest_vouchers_stay() {
        let mut b = VouchBook::default();
        let names: Vec<String> = (0..9).map(|i| format!("v{i}")).collect();
        let v: HashMap<String, u64> = names.iter().map(|n| (n.clone(), 0)).collect();
        for (i, name) in names.iter().enumerate().skip(1) {
            assert!(b.record("carol", name, NOW - 100 + i as u64, NOW, &v));
        }
        assert!(!b.record("carol", "v0", NOW - 1000, NOW, &v), "older than all eight kept");
        assert_eq!(b.vouches["carol"].len(), MAX_VOUCHERS_PER_VOUCHEE);
        assert!(b.record("carol", "v0", NOW, NOW, &v), "a newer one displaces the oldest");
        assert!(!b.vouches["carol"].iter().any(|r| r.voucher == "v1"));
    }

    #[test]
    fn unverifying_the_voucher_or_ageing_out_retires_a_vouch() {
        let mut b = VouchBook::default();
        assert!(b.record("carol", "alice", NOW, NOW, &verified(&["alice"])));
        assert!(!b.is_vouched("carol", NOW, &verified(&[])));
        assert!(!b.is_vouched("carol", NOW + MAX_AGE_MS + 1, &verified(&["alice"])));
        assert!(!b.is_vouched("carol", NOW, &verified(&["alice", "carol"])), "verified outranks vouched");
    }

    #[test]
    fn the_newest_verified_go_first_and_unknown_times_last() {
        let v: HashMap<String, u64> =
            [("old", 5), ("new", 9), ("aa", 0), ("bb", 0), ("peer", 10)].map(|(f, t)| (f.to_string(), t)).into();
        assert_eq!(most_recently_verified(&v, 16, "peer"), ["new", "old", "bb", "aa"]);
        assert_eq!(most_recently_verified(&v, 2, "peer"), ["new", "old"]);
    }

    #[test]
    fn bind_reports_only_a_change() {
        let mut b = VouchBook::default();
        assert!(b.bind("carol", "k1"));
        assert!(!b.bind("carol", "k1"));
        assert!(b.bind("carol", "k2"));
    }
}
