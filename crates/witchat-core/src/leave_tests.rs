use crate::events::MeshEvent;
use crate::router::{Ingest, MeshRouter};
use std::sync::atomic::{AtomicU64, Ordering};
use witchat_crypto::{sign_packet, Identity, NoiseRole};
use witchat_protocol::packet::now_millis;
use witchat_protocol::{MessageType, Packet, PeerId, DEFAULT_TTL};

fn router(nick: &str) -> MeshRouter {
    MeshRouter::new(Identity::generate(nick))
}

/// A leave claiming `from`, signed by `signer` (or unsigned). Each gets its
/// own timestamp: dedup ignores the signature, so two leaves in one
/// millisecond would be one packet.
fn leave(from: &MeshRouter, signer: Option<&MeshRouter>, rsr: bool) -> Packet {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut packet = Packet::new(MessageType::Leave as u8, from.identity.sender_id(), Vec::new());
    packet.timestamp = now_millis() + NEXT.fetch_add(1, Ordering::Relaxed);
    packet.ttl = DEFAULT_TTL;
    packet.is_rsr = rsr;
    if let Some(signer) = signer {
        assert!(sign_packet(&mut packet, signer.identity.signing_key()));
    }
    packet
}

fn lost(ingest: &Ingest) -> bool {
    ingest.events.iter().any(|e| matches!(e, MeshEvent::PeerLost(_)))
}

/// Bob has heard Alice and Mallory announce and holds a Noise session with Alice.
fn bob_knows_alice() -> (MeshRouter, MeshRouter, MeshRouter) {
    let (alice, mallory, mut bob) = (router("alice"), router("mallory"), router("bob"));
    bob.ingest_packet(alice.build_announce().unwrap());
    bob.ingest_packet(mallory.build_announce().unwrap());
    bob.sessions.ensure(alice.identity.peer_id(), NoiseRole::Initiator, &[7; 32]).unwrap();
    (alice, mallory, bob)
}

fn assert_refused(bob: &mut MeshRouter, packet: Packet, why: &str) {
    let alice = PeerId::from_routing_bytes(&packet.sender_id).unwrap();
    let held = bob.sync_stats().held_announces;
    let had_session = bob.sessions.get(&alice).is_some();
    let ingest = bob.ingest_packet(packet);
    assert!(!lost(&ingest), "{why}: peer dropped");
    assert!(ingest.relay.is_none(), "{why}: relayed");
    assert_eq!(bob.sync_stats().held_announces, held, "{why}: announce forgotten");
    assert_eq!(bob.sessions.get(&alice).is_some(), had_session, "{why}: session ended");
    if bob.peers.get(&alice).is_some() {
        assert!(bob.peers.is_reachable(&alice), "{why}: peer marked gone");
    }
}

#[test]
fn a_leave_must_be_signed_by_its_known_sender() {
    let (alice, mallory, mut bob) = bob_knows_alice();
    assert_refused(&mut bob, leave(&alice, None, false), "unsigned");
    assert_refused(&mut bob, leave(&alice, Some(&mallory), false), "someone else's key");
    let stranger = router("stranger");
    assert_refused(&mut bob, leave(&stranger, Some(&stranger), false), "unknown sender");

    let held = bob.sync_stats().held_announces;
    let ingest = bob.ingest_packet(leave(&alice, Some(&alice), false));
    assert!(lost(&ingest));
    assert!(ingest.relay.is_some());
    assert_eq!(bob.sync_stats().held_announces, held - 1);
}

/// iOS `handleLeave` clears the Noise session too, so DMs to a peer that
/// left go to a courier or Nostr rather than over a dead mesh session.
#[test]
fn a_valid_leave_ends_the_session_and_marks_the_peer_unreachable() {
    let (alice, mallory, mut bob) = bob_knows_alice();
    let (alice_id, mallory_id) = (alice.identity.peer_id(), mallory.identity.peer_id());
    bob.sessions.ensure(mallory_id.clone(), NoiseRole::Initiator, &[7; 32]).unwrap();
    assert!(bob.peers.is_reachable(&alice_id));

    bob.ingest_packet(leave(&alice, Some(&alice), false));
    assert!(bob.sessions.get(&alice_id).is_none(), "session ended");
    assert!(!bob.peers.is_reachable(&alice_id), "no longer reachable");
    assert!(bob.peers.get(&alice_id).is_some(), "keys kept to verify it later");
    assert!(bob.sessions.get(&mallory_id).is_some(), "others untouched");
    assert!(bob.peers.is_reachable(&mallory_id));

    bob.ingest_packet(alice.build_announce().unwrap());
    assert!(bob.peers.is_reachable(&alice_id), "heard again, reachable again");
}

#[test]
fn a_leave_replayed_by_sync_is_refused_even_when_signed() {
    let (alice, _mallory, mut bob) = bob_knows_alice();
    assert_refused(&mut bob, leave(&alice, Some(&alice), true), "rsr");
}
