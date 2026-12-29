use super::control::parse_favorite_notice;
use super::*;
use witchat_crypto::Identity;

/// Deliver packets back and forth until both outboxes drain.
pub(super) fn pump(a: &mut MeshRouter, b: &mut MeshRouter, first: Vec<Packet>) -> (Vec<MeshEvent>, Vec<MeshEvent>) {
    let (mut a_events, mut b_events) = (Vec::new(), Vec::new());
    let mut to_b = first;
    let mut to_a = Vec::new();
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

fn dm_text(events: &[MeshEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::PrivateMessage(line) => Some(line.content.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn dm_without_session_queues_then_flushes_and_acks() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    let bob_id = bob.local_peer_id();
    let alice_id = alice.local_peer_id();

    let sent = alice.send_private(&bob_id, "first try").unwrap();
    assert!(sent.queued);
    assert_eq!(sent.packets.len(), 1, "handshake msg1 goes out immediately");
    assert_eq!(alice.pending_dm_count(&bob_id), 1);

    let (alice_events, bob_events) = pump(&mut alice, &mut bob, sent.packets);
    assert!(alice.sessions.is_ready(&bob_id));
    assert!(bob.sessions.is_ready(&alice_id));
    assert_eq!(alice.pending_dm_count(&bob_id), 0);
    assert_eq!(dm_text(&bob_events), vec!["first try".to_string()]);
    assert!(alice_events.iter().any(|e| matches!(e, MeshEvent::Delivered(_, id) if *id == sent.parts[0].0)));

    let reply = bob.send_private(&alice_id, "got it").unwrap();
    assert!(!reply.queued);
    let (_, alice_events) = pump(&mut bob, &mut alice, reply.packets);
    assert_eq!(dm_text(&alice_events), vec!["got it".to_string()]);
}

#[test]
fn an_outbox_resend_is_acked_again_but_shown_once() {
    let (mut alice, mut bob) = secured_pair();
    let bob_id = bob.local_peer_id();
    let sent = alice.send_private(&bob_id, "are you there").unwrap();
    let (id, text) = sent.parts[0].clone();
    assert!(alice.is_sending_dm(&id));
    let (_, first) = pump(&mut alice, &mut bob, sent.packets);
    assert_eq!(dm_text(&first), ["are you there"]);
    assert!(!alice.is_sending_dm(&id), "the ack ends tracking");

    let again = alice.resend_private(&bob_id, &id, &text).unwrap();
    let (alice_events, bob_events) = pump(&mut alice, &mut bob, again.packets);
    assert!(dm_text(&bob_events).is_empty());
    assert!(alice_events.iter().any(|e| matches!(e, MeshEvent::Delivered(_, got) if *got == id)));
}

#[test]
fn crossed_initiation_resolves_to_one_session() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    let bob_id = bob.local_peer_id();
    let alice_id = alice.local_peer_id();

    let a_send = alice.send_private(&bob_id, "from alice").unwrap();
    let b_send = bob.send_private(&alice_id, "from bob").unwrap();
    let mut to_bob = a_send.packets;
    let mut to_alice = b_send.packets;
    let (mut alice_got, mut bob_got) = (Vec::new(), Vec::new());
    for _ in 0..10 {
        for pkt in std::mem::take(&mut to_bob) {
            let ing = bob.ingest_packet(pkt);
            bob_got.extend(ing.events);
            to_alice.extend(ing.outbox);
        }
        for pkt in std::mem::take(&mut to_alice) {
            let ing = alice.ingest_packet(pkt);
            alice_got.extend(ing.events);
            to_bob.extend(ing.outbox);
        }
    }
    assert!(alice.sessions.is_ready(&bob_id));
    assert!(bob.sessions.is_ready(&alice_id));
    assert_eq!(dm_text(&bob_got), vec!["from alice".to_string()]);
    assert_eq!(dm_text(&alice_got), vec!["from bob".to_string()]);
}

#[test]
fn noise_packets_for_someone_else_are_relayed_not_consumed() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let carol = MeshRouter::new(Identity::generate("carol"));
    let mut relay = MeshRouter::new(Identity::generate("relay"));
    let sent = alice.send_private(&carol.local_peer_id(), "via relay").unwrap();
    let ing = relay.ingest_packet(sent.packets[0].clone());
    assert!(ing.outbox.is_empty(), "relay must not answer someone else's handshake");
    assert_eq!(ing.relay.map(|p| p.ttl), Some(DEFAULT_TTL - 1));
}

pub(super) fn secured_pair() -> (MeshRouter, MeshRouter) {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    let hs = alice.ensure_session(&bob.local_peer_id()).unwrap();
    pump(&mut alice, &mut bob, vec![hs]);
    assert!(alice.sessions.is_ready(&bob.local_peer_id()));
    (alice, bob)
}

fn age_inflight(router: &mut MeshRouter) {
    for dm in router.dm.inflight.values_mut() {
        dm.sent_at -= ACK_TIMEOUT;
    }
}

#[test]
fn unacked_dm_is_resent_then_reported_failed() {
    let (mut alice, bob) = secured_pair();
    let sent = alice.send_private(&bob.local_peer_id(), "anyone?").unwrap();
    for _ in 1..MAX_SEND_ATTEMPTS {
        age_inflight(&mut alice);
        let tick = alice.tick_private();
        assert_eq!(tick.outbox.len(), 1, "unacked DM goes out again");
        assert!(tick.events.is_empty());
    }
    age_inflight(&mut alice);
    let tick = alice.tick_private();
    assert!(tick.outbox.is_empty());
    assert!(tick.events.iter().any(|e| matches!(e, MeshEvent::DeliveryFailed(_, id) if *id == sent.parts[0].0)));
}

#[test]
fn a_peer_in_range_that_never_acks_gets_a_fresh_session_for_the_last_try() {
    let (mut alice, mut bob) = secured_pair();
    let bob_id = bob.local_peer_id();
    let _ = alice.ingest_packet(bob.build_announce().unwrap());
    assert!(alice.peers.is_reachable(&bob_id));
    // Every send under the old session is lost, as when bob holds other keys.
    let sent = alice.send_private(&bob_id, "still there?").unwrap();
    let id = sent.parts[0].0.clone();
    for _ in 1..MAX_SEND_ATTEMPTS - 1 {
        age_inflight(&mut alice);
        let tick = alice.tick_private();
        assert_eq!(tick.outbox[0].type_id, MessageType::NoiseEncrypted as u8, "plain resend first");
    }
    age_inflight(&mut alice);
    let tick = alice.tick_private();
    assert_eq!(tick.outbox.len(), 1);
    assert_eq!(tick.outbox[0].type_id, MessageType::NoiseHandshake as u8, "last try starts over");
    assert!(alice.is_sending_dm(&id), "the DM waits for the new session");
    let (alice_events, bob_events) = pump(&mut alice, &mut bob, tick.outbox);
    assert_eq!(dm_text(&bob_events), ["still there?"]);
    assert!(alice_events.iter().any(|e| matches!(e, MeshEvent::Delivered(_, got) if *got == id)));
}

#[test]
fn resent_dm_is_acked_again_but_shown_once() {
    let (mut alice, mut bob) = secured_pair();
    let sent = alice.send_private(&bob.local_peer_id(), "dup?").unwrap();
    let first = bob.ingest_packet(sent.packets[0].clone());
    assert_eq!(dm_text(&first.events), vec!["dup?".to_string()]);
    age_inflight(&mut alice);
    let resend = alice.tick_private().outbox.remove(0);
    let second = bob.ingest_packet(resend);
    assert!(dm_text(&second.events).is_empty(), "repeat must not show twice");
    assert_eq!(second.outbox.len(), 1, "repeat is still acked");
}

#[test]
fn an_ack_over_another_transport_stops_mesh_retries_for_that_dm_only() {
    let (mut alice, bob) = secured_pair();
    let bob_id = bob.local_peer_id();
    let acked = alice.send_private(&bob_id, "went over nostr").unwrap().parts[0].0.clone();
    let other = alice.send_private(&bob_id, "still out").unwrap().parts[0].0.clone();
    alice.dm_acked_elsewhere(&acked);
    assert!(!alice.is_sending_dm(&acked));
    assert!(alice.is_sending_dm(&other), "another DM keeps its retries");
    age_inflight(&mut alice);
    assert_eq!(alice.tick_private().outbox.len(), 1, "only the other DM goes out again");

    // A DM waiting on a handshake is dropped too, and its empty queue with it.
    let mut carol = MeshRouter::new(Identity::generate("carol"));
    let dave = MeshRouter::new(Identity::generate("dave")).local_peer_id();
    let queued = carol.send_private(&dave, "no session yet").unwrap().parts[0].0.clone();
    carol.dm_acked_elsewhere(&queued);
    assert!(!carol.is_sending_dm(&queued));
    assert!(carol.dm.pending.is_empty());
}

#[test]
fn delivered_ack_stops_retries_and_read_receipt_flows() {
    let (mut alice, mut bob) = secured_pair();
    let sent = alice.send_private(&bob.local_peer_id(), "ack me").unwrap();
    let (alice_events, _) = pump(&mut alice, &mut bob, sent.packets);
    assert!(alice_events.iter().any(|e| matches!(e, MeshEvent::Delivered(..))));
    age_inflight(&mut alice);
    assert!(alice.tick_private().outbox.is_empty(), "acked DM is not resent");

    let receipt = bob.build_read_receipt(&alice.local_peer_id(), &sent.parts[0].0).unwrap();
    let ing = alice.ingest_packet(receipt);
    assert!(ing.events.iter().any(|e| matches!(e, MeshEvent::Read(_, id) if *id == sent.parts[0].0)));
}

#[test]
fn stale_ciphertext_does_not_clobber_in_flight_handshake() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    let msg1 = alice.ensure_session(&bob.local_peer_id()).unwrap();
    // Bob still holds a session from before alice restarted.
    let mut stale = Packet::new(MessageType::NoiseEncrypted as u8, bob.identity.sender_id(), vec![0u8; 40])
        .with_recipient(alice.local_peer_id().routing_bytes().unwrap());
    stale.ttl = DEFAULT_TTL;
    let ing = alice.ingest_packet(stale);
    assert!(ing.outbox.is_empty(), "must not send a second msg1");
    pump(&mut alice, &mut bob, vec![msg1]);
    assert!(alice.sessions.is_ready(&bob.local_peer_id()));
}

#[test]
fn ensure_session_does_not_restart_in_flight_handshake() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let bob = MeshRouter::new(Identity::generate("bob"));
    let bob_id = bob.local_peer_id();
    assert!(alice.ensure_session(&bob_id).is_some());
    assert!(alice.ensure_session(&bob_id).is_none());
}

#[test]
fn session_exchanges_peer_state_and_binds_signing_keys() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    // Each side has seen the other's announce, as on a real mesh.
    let _ = alice.ingest_packet(bob.build_announce().unwrap());
    let _ = bob.ingest_packet(alice.build_announce().unwrap());
    let hs = alice.ensure_session(&bob.local_peer_id()).unwrap();
    let (alice_events, bob_events) = pump(&mut alice, &mut bob, vec![hs]);
    for events in [&alice_events, &bob_events] {
        assert!(events.iter().any(|e| matches!(e, MeshEvent::PeerAuthenticated(_, true))));
    }
    assert_eq!(alice.peer_fingerprint(&bob.local_peer_id()), Some(bob.local_fingerprint()));
}

#[test]
fn favorite_notice_is_an_event_not_a_chat_line() {
    let (mut alice, mut bob) = secured_pair();
    let npub = "npub1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq";
    let sent = alice.send_favorite(&bob.local_peer_id(), &format!("[FAVORITED]:{npub}")).unwrap();
    let (_, bob_events) = pump(&mut alice, &mut bob, sent.packets);
    assert!(dm_text(&bob_events).is_empty());
    assert!(bob_events
        .iter()
        .any(|e| matches!(e, MeshEvent::FavoriteNotice(_, n) if n.favorite && n.npub.as_deref() == Some(npub))));
    assert_eq!(parse_favorite_notice("[UNFAVORITED]").map(|n| n.favorite), Some(false));
    assert!(parse_favorite_notice("[FAVORITED] me").unwrap().npub.is_none());
    assert!(parse_favorite_notice("hello").is_none());
    // iOS 2.x appends a signed binding; the npub is still the first field.
    let signed = parse_favorite_notice(&format!("[FAVORITED]:{npub}:a2V5:c2ln:Ymlu")).unwrap();
    assert_eq!(signed.npub.as_deref(), Some(npub));
    assert!(signed.text.ends_with(":Ymlu"));
}

#[test]
fn long_dm_goes_out_as_several_official_size_messages() {
    let (mut alice, mut bob) = secured_pair();
    let long = "word ".repeat(120);
    let sent = alice.send_private(&bob.local_peer_id(), &long).unwrap();
    assert!(sent.parts.len() >= 3);
    assert_eq!(sent.packets.len(), sent.parts.len());
    let (_, bob_events) = pump(&mut alice, &mut bob, sent.packets);
    let got = dm_text(&bob_events);
    assert_eq!(got.len(), sent.parts.len());
    assert_eq!(got.join(" ").split_whitespace().count(), 120);
}

#[test]
fn an_aged_session_rekeys_with_a_peer_in_range() {
    use crate::session::REKEY_AFTER;
    let (mut alice, mut bob) = secured_pair();
    alice.ingest_packet(bob.build_announce().unwrap());
    let bob_id = bob.local_peer_id();
    let now = Instant::now();
    assert!(alice.rekey_aged_sessions(now).is_empty(), "a young session stays");
    let rekey = alice.rekey_aged_sessions(now + REKEY_AFTER + Duration::from_secs(1));
    assert_eq!(rekey.len(), 1, "one fresh msg1");
    assert!(!alice.sessions.is_ready(&bob_id), "the old keys are gone");
    pump(&mut alice, &mut bob, rekey);
    assert!(alice.sessions.is_ready(&bob_id) && bob.sessions.is_ready(&alice.local_peer_id()));
    let sent = alice.send_private(&bob_id, "after rekey").unwrap();
    let (_, bob_events) = pump(&mut alice, &mut bob, sent.packets);
    assert_eq!(dm_text(&bob_events), ["after rekey"]);
}

#[test]
fn an_aged_session_out_of_range_expires_at_the_cutoff() {
    use crate::session::{REKEY_AFTER, SESSION_MAX_AGE};
    let (mut alice, bob) = secured_pair();
    let bob_id = bob.local_peer_id();
    assert!(!alice.peers.is_reachable(&bob_id));
    let now = Instant::now();
    assert!(alice.rekey_aged_sessions(now + REKEY_AFTER + Duration::from_secs(1)).is_empty());
    assert!(alice.sessions.is_ready(&bob_id), "kept until the cutoff");
    assert!(alice.rekey_aged_sessions(now + SESSION_MAX_AGE).is_empty());
    assert_eq!(alice.session_state(&bob_id), "none", "the next contact starts fresh");
}

/// Mallory runs Noise with her own key under Alice's sender id: packets to
/// Bob claim Alice, and Bob's replies to "Alice" reach Mallory.
fn spoofed_pump(mallory: &mut MeshRouter, bob: &mut MeshRouter, alice: [u8; 8], first: Vec<Packet>) -> Vec<MeshEvent> {
    let mallory_id = mallory.identity.sender_id();
    let mut bob_events = Vec::new();
    let mut to_bob = first;
    for _ in 0..6 {
        let mut to_mallory = Vec::new();
        for mut pkt in std::mem::take(&mut to_bob) {
            pkt.sender_id = alice;
            let ing = bob.ingest_packet(pkt);
            bob_events.extend(ing.events);
            to_mallory.extend(ing.outbox.into_iter().filter(|p| p.type_id == MessageType::NoiseHandshake as u8));
        }
        for mut pkt in to_mallory {
            pkt.recipient_id = Some(mallory_id);
            to_bob.extend(mallory.ingest_packet(pkt).outbox);
        }
    }
    bob_events
}

fn secured(events: &[MeshEvent]) -> bool {
    events.iter().any(|e| matches!(e, MeshEvent::HandshakeProgress(_, s) if s == "secured"))
}

#[test]
fn a_handshake_under_someone_elses_id_fails() {
    let alice = MeshRouter::new(Identity::generate("alice"));
    let alice_id = alice.local_peer_id();
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    let bob_id = bob.local_peer_id();

    // Mallory initiates as Alice; Bob learns her key from msg3.
    let mut mallory = MeshRouter::new(Identity::generate("mallory"));
    let msg1 = mallory.ensure_session(&bob_id).unwrap();
    let events = spoofed_pump(&mut mallory, &mut bob, alice.identity.sender_id(), vec![msg1]);
    assert!(!secured(&events), "bob must not secure a session as alice");
    assert_eq!(bob.session_state(&alice_id), "none");

    // Bob initiates to Alice and Mallory answers; Bob learns her key from
    // msg2 and must not send msg3.
    let mut mallory = MeshRouter::new(Identity::generate("mallory"));
    let msg1 = bob.ensure_session(&alice_id).unwrap();
    let mut to_mallory = msg1;
    to_mallory.recipient_id = Some(mallory.identity.sender_id());
    let msg2 = mallory.ingest_packet(to_mallory).outbox;
    let mut bob_out = Vec::new();
    for mut pkt in msg2 {
        pkt.sender_id = alice.identity.sender_id();
        bob_out.extend(bob.ingest_packet(pkt).outbox);
    }
    assert!(bob_out.iter().all(|p| p.type_id != MessageType::NoiseHandshake as u8), "no msg3 to an impostor");
    assert_eq!(bob.session_state(&alice_id), "none");
}

#[test]
fn a_dm_that_decrypts_makes_its_sender_reachable() {
    let (mut alice, mut bob) = secured_pair();
    let bob_id = bob.local_peer_id();
    let mut replay = bob.build_announce().unwrap();
    replay.ttl = 0;
    replay.is_rsr = true;
    assert!(alice.build_request_sync(&bob_id).is_some(), "a sync reply must be asked for");
    alice.ingest_packet(replay);
    assert!(!alice.peers.is_reachable(&bob_id));
    let sent = bob.send_private(&alice.local_peer_id(), "here").unwrap();
    for packet in sent.packets {
        alice.ingest_packet(packet);
    }
    assert!(alice.peers.is_reachable(&bob_id), "only bob's session could seal it");
}

#[test]
fn a_forged_or_replayed_ciphertext_leaves_the_session_working() {
    let (mut alice, mut bob) = secured_pair();
    let alice_id = alice.local_peer_id();
    let sent = alice.send_private(&bob.local_peer_id(), "first").unwrap();
    let genuine = sent.packets[0].clone();
    let mut forged = genuine.clone();
    if let Some(last) = forged.payload.last_mut() {
        *last ^= 1;
    }
    forged.timestamp += 1;
    for packet in [forged, genuine.clone()] {
        let ing = bob.ingest_packet(packet);
        assert!(ing.outbox.iter().all(|p| p.type_id != MessageType::NoiseHandshake as u8), "no re-handshake");
    }
    let mut replay = genuine;
    replay.timestamp += 2;
    let ing = bob.ingest_packet(replay);
    assert!(dm_text(&ing.events).is_empty(), "the replay is dropped");
    assert!(bob.sessions.is_ready(&alice_id), "and the keys stay");
    let sent = alice.send_private(&bob.local_peer_id(), "second").unwrap();
    let (_, bob_events) = pump(&mut alice, &mut bob, sent.packets);
    assert_eq!(dm_text(&bob_events), ["second"]);
}
