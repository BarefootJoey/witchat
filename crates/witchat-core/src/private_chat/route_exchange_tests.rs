use super::tests::{pump, secured_pair};
use super::*;
use witchat_crypto::Identity;

const ROUTE: &str = "[FAVORITED]:npub1example:a2V5:c2lnbg:c2ln";

fn routes(events: &[MeshEvent]) -> Vec<(PeerId, [u8; 32], String)> {
    events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::NostrRoute { peer, noise_key, text } => Some((peer.clone(), *noise_key, text.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_route_arrives_with_the_key_its_session_proved() {
    let (mut alice, mut bob) = secured_pair();
    let packet = alice.build_route_exchange(&bob.local_peer_id(), ROUTE).expect("session is ready");
    let (_, bob_events) = pump(&mut alice, &mut bob, vec![packet]);
    assert_eq!(
        routes(&bob_events),
        vec![(alice.local_peer_id(), alice.identity.noise_public(), ROUTE.to_string())],
        "the text is passed on unverified, with alice's proven Noise key"
    );
}

#[test]
fn no_route_goes_out_without_a_ready_session_or_as_other_text() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let bob = MeshRouter::new(Identity::generate("bob"));
    assert!(alice.build_route_exchange(&bob.local_peer_id(), ROUTE).is_none(), "iOS never queues a route");

    let (mut alice, bob) = secured_pair();
    let bob_id = bob.local_peer_id();
    assert!(alice.build_route_exchange(&bob_id, "[UNFAVORITED]").is_none());
    assert!(alice.build_route_exchange(&bob_id, "hello").is_none());
}

#[test]
fn a_route_payload_that_is_not_a_signed_acceptance_is_dropped() {
    for body in [b"hello".to_vec(), vec![0xff, 0xfe, 0x5b], b"[UNFAVORITED]".to_vec()] {
        let (mut alice, mut bob) = secured_pair();
        let packet = alice.encrypt_typed(&bob.local_peer_id(), NoisePayloadType::NostrRouteExchange, &body).unwrap();
        let (_, bob_events) = pump(&mut alice, &mut bob, vec![packet]);
        assert!(routes(&bob_events).is_empty(), "{body:?}");
    }
}
