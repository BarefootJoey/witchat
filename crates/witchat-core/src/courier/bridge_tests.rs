use crate::events::MeshEvent;
use crate::router::{Ingest, MeshRouter};
use witchat_crypto::Identity;
use witchat_protocol::courier::{epoch_day, recipient_tag, CourierEnvelope, MAX_LIFETIME_MS};
use witchat_protocol::packet::now_millis;
use witchat_protocol::{MessageType, Packet};

fn router(nick: &str) -> MeshRouter {
    MeshRouter::new(Identity::generate(nick))
}

fn meet(a: &MeshRouter, b: &mut MeshRouter) {
    b.ingest_packet(a.build_announce().unwrap());
}

fn dm_texts(out: &Ingest) -> Vec<String> {
    out.events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::PrivateMessage(line) => Some(line.content.clone()),
            _ => None,
        })
        .collect()
}

/// Runs a handshake from `a` to `b` to completion.
fn secure(a: &mut MeshRouter, b: &mut MeshRouter) {
    let mut to_b = vec![a.ensure_session(&b.local_peer_id()).unwrap()];
    for _ in 0..4 {
        let to_a: Vec<Packet> = to_b.drain(..).flat_map(|p| b.ingest_packet(p).outbox).collect();
        to_b = to_a.into_iter().flat_map(|p| a.ingest_packet(p).outbox).collect();
    }
    assert!(a.sessions.is_ready(&b.local_peer_id()));
}

#[test]
fn a_bridge_drop_opens_once_for_its_recipient_only() {
    let (mut alice, mut bob, mut carol) = (router("alice"), router("bob"), router("carol"));
    meet(&bob, &mut alice);
    let key = alice.noise_key_for(&bob.local_peer_id()).unwrap();
    assert_eq!(key, bob.identity.noise_public());
    let env = alice.seal_for_bridge(&key, "M1", "over the bridge").unwrap();
    assert_eq!(env.copies, 1, "a relay copy never sprays");
    assert_eq!(env.recipient_tag, recipient_tag(&key, epoch_day(now_millis())));

    assert!(!carol.open_bridged(&env, &mut Ingest::default()), "not carol's");
    let mut out = Ingest::default();
    assert!(bob.open_bridged(&env, &mut out));
    assert_eq!(dm_texts(&out), ["over the bridge"]);
    let mut again = Ingest::default();
    assert!(bob.open_bridged(&env, &mut again), "a duplicate is handled");
    assert!(dm_texts(&again).is_empty());
}

#[test]
fn a_bridge_drop_that_will_not_open_stays_retryable() {
    let mut bob = router("bob");
    let now = now_millis();
    let tag = recipient_tag(&bob.identity.noise_public(), epoch_day(now));
    let garbage = CourierEnvelope::new(tag, now + MAX_LIFETIME_MS, vec![1; 80], 1);
    assert!(!bob.open_bridged(&garbage, &mut Ingest::default()));
    let expired = CourierEnvelope { expiry_ms: now.saturating_sub(1), ..garbage };
    assert!(!bob.open_bridged(&expired, &mut Ingest::default()));
}

#[test]
fn a_bridge_drop_must_be_current_and_tagged_for_today() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    meet(&bob, &mut alice);
    let key = bob.identity.noise_public();
    let env = alice.seal_for_bridge(&key, "M1", "old news").unwrap();
    let stale = CourierEnvelope { recipient_tag: recipient_tag(&key, epoch_day(now_millis()) - 5), ..env.clone() };
    assert!(!bob.open_bridged(&stale, &mut Ingest::default()), "a tag from days ago");
    let expired = CourierEnvelope { expiry_ms: now_millis() - 1, ..env };
    assert!(!bob.open_bridged(&expired, &mut Ingest::default()));
}

#[test]
fn a_drop_is_handed_only_to_a_secured_neighbor() {
    let (mut alice, mut bob, mut carol) = (router("alice"), router("bob"), router("carol"));
    meet(&bob, &mut alice);
    let key = alice.noise_key_for(&bob.local_peer_id()).unwrap();
    let env = alice.seal_for_bridge(&key, "M1", "fetched for you").unwrap();
    let bob_id = bob.local_peer_id();
    assert!(carol.deliver_bridged(&env, &bob_id).is_none(), "never met");
    meet(&bob, &mut carol);
    meet(&carol, &mut bob);
    assert!(carol.deliver_bridged(&env, &bob_id).is_none(), "no session yet");
    secure(&mut carol, &mut bob);
    let mut relayed = bob.build_announce().unwrap();
    relayed.ttl -= 1;
    carol.ingest_packet(relayed);
    assert!(carol.deliver_bridged(&env, &bob_id).is_none(), "heard through a relay");
    meet(&bob, &mut carol);
    carol.peers.set_connected(&bob_id, false);
    assert!(carol.deliver_bridged(&env, &bob_id).is_none(), "out of range");
    carol.peers.set_connected(&bob_id, true);
    let packet = carol.deliver_bridged(&env, &bob_id).unwrap();
    assert_eq!(packet.type_id, MessageType::CourierEnvelope as u8);
    assert_eq!(packet.recipient_id, bob_id.routing_bytes());
    assert_eq!(dm_texts(&bob.ingest_packet(packet)), ["fetched for you"]);
}

#[test]
fn verified_reachable_peers_are_watched() {
    let (mut alice, bob) = (router("alice"), router("bob"));
    assert!(alice.bridge_watch_peers().is_empty());
    meet(&bob, &mut alice);
    assert_eq!(alice.bridge_watch_peers(), [(bob.local_peer_id().hex, bob.identity.noise_public())]);
    // Never verified: an unsigned announce leaves no peer to watch.
    let mut unsigned = bob.build_announce().unwrap();
    unsigned.signature = None;
    let mut fresh = router("fresh");
    fresh.ingest_packet(unsigned);
    assert!(fresh.bridge_watch_peers().is_empty(), "an unverified peer earns no watch");
    alice.peers.set_connected(&bob.local_peer_id(), false);
    assert!(alice.bridge_watch_peers().is_empty(), "gone from range");
}

#[test]
fn a_favorite_notice_by_drop_is_handled() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    let env = alice.seal_for_bridge(&bob.identity.noise_public(), "F1", "[FAVORITED]").unwrap();
    let mut out = Ingest::default();
    assert!(bob.open_bridged(&env, &mut out));
    assert!(out.events.iter().any(|e| matches!(e, MeshEvent::FavoriteNotice(..))));
}
