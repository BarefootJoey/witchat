use super::*;
use crate::private_chat::tests::pump;
use witchat_crypto::Identity;

#[test]
fn only_a_different_announced_key_is_a_mismatch() {
    let session = [7u8; 32];
    assert!(!contradicts_announce(None, &session), "no announce yet");
    assert!(!contradicts_announce(Some(&[]), &session), "an announce with no key");
    assert!(!contradicts_announce(Some(&session), &session));
    assert!(contradicts_announce(Some(&[8u8; 32]), &session));
}

#[test]
fn a_session_before_the_announce_authenticates_without_a_mismatch() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    // Neither has heard the other's announce: the lab order that showed
    // a false "does not match its announce" and held back the route.
    let hs = alice.ensure_session(&bob.local_peer_id()).unwrap();
    let (alice_events, bob_events) = pump(&mut alice, &mut bob, vec![hs]);
    for events in [&alice_events, &bob_events] {
        assert!(events.iter().any(|e| matches!(e, MeshEvent::PeerAuthenticated(_, true))));
        assert!(!events.iter().any(|e| matches!(e, MeshEvent::PeerAuthenticated(_, false))));
    }
}
