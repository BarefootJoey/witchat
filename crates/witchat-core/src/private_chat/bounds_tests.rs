//! Exact edges of private chat: the receipt memory, the per-peer queue,
//! Noise payload sizes both ways, session bookkeeping, and when a
//! handshake is restarted.

use super::*;
use witchat_crypto::Identity;
use witchat_protocol::PeerCapabilities;

fn router(nick: &str) -> MeshRouter {
    MeshRouter::new(Identity::generate(nick))
}

/// Run `a`'s handshake with `b` to completion.
fn secure(a: &mut MeshRouter, b: &mut MeshRouter) {
    let mut to_b = vec![a.ensure_session(&b.local_peer_id()).unwrap()];
    for _ in 0..10 {
        let mut to_a = Vec::new();
        for pkt in std::mem::take(&mut to_b) {
            to_a.extend(b.ingest_packet(pkt).outbox);
        }
        for pkt in to_a {
            to_b.extend(a.ingest_packet(pkt).outbox);
        }
        if to_b.is_empty() {
            break;
        }
    }
    assert!(a.sessions.is_ready(&b.local_peer_id()));
}

#[test]
fn the_receipt_memory_holds_exactly_its_cap() {
    let mut dm = DmState::default();
    let id = |i: usize| format!("m{i}");
    for i in 0..RECEIVED_ID_CAP {
        assert!(dm.first_receipt_of(&id(i)));
    }
    assert!(!dm.first_receipt_of(&id(0)), "the cap itself is remembered");
    assert!(dm.first_receipt_of(&id(RECEIVED_ID_CAP)));
    assert!(!dm.first_receipt_of(&id(1)));
    assert!(dm.first_receipt_of(&id(0)), "the oldest was forgotten");
}

#[test]
fn the_queue_takes_exactly_its_cap_per_peer() {
    let mut alice = router("alice");
    let bob = router("bob").local_peer_id();
    let parts = |n: usize, tag: &str| (0..n).map(|i| (format!("{tag}{i}"), "hi".to_string())).collect::<Vec<_>>();
    assert!(alice.send_parts(&bob, parts(MAX_PENDING_PER_PEER + 1, "a")).is_err(), "too many at once");
    assert!(alice.send_parts(&bob, parts(MAX_PENDING_PER_PEER - 1, "b")).unwrap().queued);
    assert!(alice.send_parts(&bob, parts(1, "c")).is_ok(), "the cap itself fits");
    assert!(alice.send_parts(&bob, parts(1, "d")).is_err());
    assert_eq!(alice.dm.pending[&bob.hex].len(), MAX_PENDING_PER_PEER);
}

#[test]
fn a_stale_handshake_is_restarted_even_with_its_session_held() {
    let mut alice = router("alice");
    let bob = router("bob").local_peer_id();
    assert!(alice.ensure_session(&bob).is_some());
    assert!(alice.ensure_session(&bob).is_none(), "in flight");
    let stale = Instant::now().checked_sub(HANDSHAKE_STALL + Duration::from_secs(1)).unwrap();
    alice.dm.handshake_started.insert(bob.hex.clone(), stale);
    assert!(alice.sessions.get(&bob).is_some());
    assert!(alice.ensure_session(&bob).is_some(), "stalled: start over");
}

/// Lab, 15 Dec 2026: our msg1 went out with the phone out of range; when it
/// came back, its msg1s were ignored for minutes and no session formed.
#[test]
fn a_lower_id_initiator_keeps_its_role_only_while_its_handshake_is_live() {
    let mut a = router("a");
    let mut b = router("b");
    if a.local_peer_id().hex > b.local_peer_id().hex {
        std::mem::swap(&mut a, &mut b);
    }
    let (a_id, b_id) = (a.local_peer_id(), b.local_peer_id());
    a.begin_handshake(b_id.clone()).unwrap();
    let theirs = b.begin_handshake(a_id.clone()).unwrap();
    // Straight to the handshake handler: ingest would drop the repeats as duplicates.
    let answer = |a: &mut MeshRouter| {
        let mut out = Ingest::default();
        a.handle_handshake(&b_id, &theirs, &mut out);
        out.outbox
    };
    assert!(answer(&mut a).is_empty(), "a live crossed handshake keeps the lower id as initiator");
    let just_live = Instant::now().checked_sub(HANDSHAKE_STALL - Duration::from_secs(1)).unwrap();
    a.dm.handshake_started.insert(b_id.hex.clone(), just_live);
    assert!(answer(&mut a).is_empty(), "still live a second before the stall");
    let stale = Instant::now().checked_sub(HANDSHAKE_STALL).unwrap();
    a.dm.handshake_started.insert(b_id.hex.clone(), stale);
    let yielded = answer(&mut a);
    assert_eq!(yielded.len(), 1, "a stale one answers the peer's msg1");
    assert_eq!(yielded[0].type_id, MessageType::NoiseHandshake as u8);
}

#[test]
fn a_rehandshake_waits_out_the_cooldown() {
    let mut alice = router("alice");
    let bob = router("bob").local_peer_id();
    alice.begin_handshake(bob.clone()).unwrap();
    alice.sessions.remove(&bob);
    let mut out = Ingest::default();
    alice.rehandshake(&bob, &mut out);
    assert!(out.outbox.is_empty(), "initiated a moment ago");
    let earlier = Instant::now().checked_sub(REHANDSHAKE_COOLDOWN + Duration::from_millis(1)).unwrap();
    alice.dm.last_initiation.insert(bob.hex.clone(), earlier);
    alice.rehandshake(&bob, &mut out);
    assert_eq!(out.outbox.len(), 1);
    assert_eq!(out.outbox[0].type_id, MessageType::NoiseHandshake as u8);
}

#[test]
fn each_session_is_counted_and_numbered_apart() {
    let (mut alice, mut bob, mut carol) = (router("alice"), router("bob"), router("carol"));
    assert_eq!(alice.secured_count(), 0);
    secure(&mut alice, &mut bob);
    secure(&mut alice, &mut carol);
    assert_eq!(alice.secured_count(), 2);
    let of = |r: &MeshRouter, p: &MeshRouter| r.dm.session_of[&p.local_peer_id().hex];
    assert_ne!(of(&alice, &bob), of(&alice, &carol));
}

#[test]
fn in_crossed_initiations_the_lower_id_stays_initiator() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    let (a_id, b_id) = (alice.local_peer_id(), bob.local_peer_id());
    let a_msg1 = alice.begin_handshake(b_id.clone()).unwrap();
    let b_msg1 = bob.begin_handshake(a_id.clone()).unwrap();
    let to_alice = alice.ingest_packet(b_msg1).outbox;
    let to_bob = bob.ingest_packet(a_msg1).outbox;
    let (lower, higher) = if a_id.hex < b_id.hex { (&alice, &bob) } else { (&bob, &alice) };
    let role = |r: &MeshRouter, other: &MeshRouter| r.sessions.get(&other.local_peer_id()).map(|s| s.role());
    assert_eq!(role(lower, higher), Some(NoiseRole::Initiator));
    assert_eq!(role(higher, lower), Some(NoiseRole::Responder));
    assert_eq!(to_alice.len() + to_bob.len(), 1, "only the yielding side answers");
}

#[test]
fn encrypt_refuses_one_byte_past_the_noise_limit() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    secure(&mut alice, &mut bob);
    let bob_id = bob.local_peer_id();
    let fits = vec![0; MAX_NOISE_MESSAGE - 1];
    assert!(alice.encrypt_typed(&bob_id, NoisePayloadType::PrivateMessage, &fits).is_ok());
    let over = vec![0; MAX_NOISE_MESSAGE];
    assert!(alice.encrypt_typed(&bob_id, NoisePayloadType::PrivateMessage, &over).is_err());
    let far = vec![0; MAX_NOISE_MESSAGE * 2];
    assert!(alice.encrypt_typed(&bob_id, NoisePayloadType::PrivateMessage, &far).is_err());
    assert!(alice.encrypt_typed(&bob_id, NoisePayloadType::PrivateFile, &over).is_ok(), "files may be larger");
}

/// Ids of the delivered acks among `events`. An ack carries any length of
/// id, so it fills a payload to an exact size (a private message no longer
/// can: iOS 2.2 refuses a repeated content field).
fn delivered_ids(events: &[MeshEvent]) -> Vec<usize> {
    events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::Delivered(_, id) => Some(id.len()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_received_payload_may_be_exactly_the_noise_limit() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    secure(&mut alice, &mut bob);
    let bob_id = bob.local_peer_id();
    let exact = vec![b'x'; MAX_NOISE_MESSAGE - 1];
    let packet = alice.encrypt_typed(&bob_id, NoisePayloadType::Delivered, &exact).unwrap();
    assert_eq!(delivered_ids(&bob.ingest_packet(packet).events), vec![MAX_NOISE_MESSAGE - 1]);

    // One byte more, sealed past encrypt_typed's own check.
    let mut plain = vec![NoisePayloadType::Delivered as u8];
    plain.extend(vec![b'x'; MAX_NOISE_MESSAGE]);
    let sealed = alice.sessions.get_mut(&bob_id).unwrap().write_message(&plain).unwrap();
    let over = Packet::new(MessageType::NoiseEncrypted as u8, alice.identity.sender_id(), sealed)
        .with_recipient(bob_id.routing_bytes().unwrap());
    assert!(delivered_ids(&bob.ingest_packet(over).events).is_empty());
}

#[test]
fn a_favorite_notice_reads_back_as_written() {
    use super::control::{favorite_notice_text, parse_favorite_notice};
    let on = parse_favorite_notice(&favorite_notice_text(true, Some("npub1abc"))).unwrap();
    assert_eq!((on.favorite, on.npub.as_deref()), (true, Some("npub1abc")));
    let off = parse_favorite_notice(&favorite_notice_text(false, None)).unwrap();
    assert_eq!((off.favorite, off.npub), (false, None));
}

#[test]
fn an_announced_peer_has_a_fingerprint_before_any_session() {
    let (mut alice, bob) = (router("alice"), router("bob"));
    assert_eq!(alice.peer_fingerprint(&bob.local_peer_id()), None);
    alice.ingest_packet(bob.build_announce().unwrap());
    assert_eq!(alice.peer_fingerprint(&bob.local_peer_id()), Some(bob.local_fingerprint()));
}

#[test]
fn media_receipts_count_only_alongside_private_media() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    secure(&mut alice, &mut bob);
    let bob_id = bob.local_peer_id();
    let state = |raw| {
        witchat_protocol::AuthenticatedPeerState {
            capabilities: PeerCapabilities { raw },
            signing_public_key: bob.identity.signing_public(),
        }
        .encode()
    };
    let receipts = PeerCapabilities::PRIVATE_MEDIA_RECEIPTS;
    alice.on_peer_state(&bob_id, &state(receipts), &mut Ingest::default());
    assert!(!alice.dm.receipts_capable.contains(&bob_id.hex), "receipts without media mean nothing");
    alice.on_peer_state(&bob_id, &state(receipts | PeerCapabilities::PRIVATE_MEDIA), &mut Ingest::default());
    assert!(alice.dm.receipts_capable.contains(&bob_id.hex));
}

fn failed_ids(events: &[MeshEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::DeliveryFailed(_, id) => Some(id.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_queued_dm_past_its_expiry_fails_and_the_rest_wait() {
    let mut alice = router("alice");
    let bob = router("bob").local_peer_id();
    alice.send_parts(&bob, vec![("old".into(), "a".into()), ("new".into(), "b".into())]).unwrap();
    let expired = Instant::now().checked_sub(PENDING_EXPIRY + Duration::from_secs(1)).unwrap();
    alice.dm.pending.get_mut(&bob.hex).unwrap()[0].queued_at = expired;
    let out = alice.tick_private();
    assert_eq!(failed_ids(&out.events), vec!["old".to_string()]);
    assert_eq!(alice.dm.pending[&bob.hex].len(), 1);
}

#[test]
fn a_stalled_handshake_with_queued_mail_is_retried() {
    let mut alice = router("alice");
    let bob = router("bob").local_peer_id();
    alice.send_parts(&bob, vec![("m".into(), "hi".into())]).unwrap();
    let handshakes =
        |out: &Ingest| out.outbox.iter().filter(|p| p.type_id == MessageType::NoiseHandshake as u8).count();
    assert_eq!(handshakes(&alice.tick_private()), 0, "still in flight");
    let stalled = Instant::now().checked_sub(HANDSHAKE_STALL).unwrap();
    alice.dm.handshake_started.insert(bob.hex.clone(), stalled);
    assert_eq!(handshakes(&alice.tick_private()), 1);
}

#[test]
fn a_garbled_reply_to_our_handshake_fails_it_without_answering() {
    let (mut alice, bob) = (router("alice"), router("bob"));
    let bob_id = bob.local_peer_id();
    alice.begin_handshake(bob_id.clone()).unwrap();
    // msg2-sized, so not mistaken for a crossed msg1; it cannot decrypt.
    let garbage = Packet::new(MessageType::NoiseHandshake as u8, bob.identity.sender_id(), vec![0x42; 96])
        .with_recipient(alice.local_peer_id().routing_bytes().unwrap());
    let out = alice.ingest_packet(garbage);
    assert!(out.outbox.is_empty(), "no restart as responder on a non-msg1");
    assert!(out.events.iter().any(|e| matches!(e, MeshEvent::HandshakeProgress(_, s) if s == "failed")));
    assert!(alice.sessions.get(&bob_id).is_none());
}
