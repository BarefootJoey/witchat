use super::*;
use std::sync::{Arc, Mutex};
use witchat_crypto::Identity;
use witchat_protocol::Announcement;

/// Alice and Bob have heard each other's announces.
fn pair() -> (MeshRouter, MeshRouter) {
    let mut a = MeshRouter::new(Identity::generate("alice"));
    let mut b = MeshRouter::new(Identity::generate("bob"));
    a.ingest_packet(b.build_announce().unwrap());
    b.ingest_packet(a.build_announce().unwrap());
    (a, b)
}

fn carriers(ingest: &Ingest) -> Vec<(String, Vec<u8>, bool)> {
    ingest
        .events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::NostrCarrier { from, payload, directed } => Some((from.hex.clone(), payload.clone(), *directed)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_signed_uplink_reaches_the_gateway_and_stops_there() {
    let (alice, mut gateway) = pair();
    let packet = alice.build_carrier_uplink(&gateway.local_peer_id(), b"deposit".to_vec()).unwrap();
    assert_eq!(packet.ttl, DEFAULT_TTL);
    assert_eq!(packet.recipient_id, gateway.local_peer_id().routing_bytes());
    let ingest = gateway.ingest_packet(packet);
    assert_eq!(carriers(&ingest), [(alice.local_peer_id().hex, b"deposit".to_vec(), true)]);
    assert!(ingest.relay.is_none(), "a deposit for us is not relayed");
}

#[test]
fn an_uplink_that_does_not_verify_is_dropped() {
    let (alice, mut gateway) = pair();
    let mut forged = alice.build_carrier_uplink(&gateway.local_peer_id(), b"deposit".to_vec()).unwrap();
    forged.payload = b"tampered".to_vec();
    let ingest = gateway.ingest_packet(forged);
    assert!(carriers(&ingest).is_empty() && ingest.relay.is_none());

    // From someone whose signing key we never heard.
    let mut stranger = MeshRouter::new(Identity::generate("eve"));
    let mut gateway2 = MeshRouter::new(Identity::generate("gw"));
    stranger.ingest_packet(gateway2.build_announce().unwrap());
    let packet = stranger.build_carrier_uplink(&gateway2.local_peer_id(), b"x".to_vec()).unwrap();
    assert!(carriers(&gateway2.ingest_packet(packet)).is_empty());
}

#[test]
fn an_uplink_for_another_gateway_relays_like_a_dm() {
    let (alice, mut bob) = pair();
    let mut carol = MeshRouter::new(Identity::generate("carol"));
    carol.ingest_packet(alice.build_announce().unwrap());
    let mut a2 = alice;
    a2.ingest_packet(carol.build_announce().unwrap());
    let packet = a2.build_carrier_uplink(&carol.local_peer_id(), b"deposit".to_vec()).unwrap();
    let ingest = bob.ingest_packet(packet);
    assert!(carriers(&ingest).is_empty(), "not ours to read");
    assert_eq!(ingest.relay.map(|p| p.ttl), Some(DEFAULT_TTL - 1));
}

#[test]
fn a_broadcast_passes_only_through_the_gate() {
    let (gateway, mut bob) = pair();
    let packet = gateway.build_carrier_broadcast(b"downlink".to_vec()).unwrap();
    assert_eq!((packet.recipient_id, packet.signature.is_none()), (None, true), "unsigned broadcast, as iOS");

    let ingest = bob.ingest_packet(packet.clone());
    assert!(carriers(&ingest).is_empty() && ingest.relay.is_none(), "no gate: refused");

    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    bob.set_carrier_gate(Box::new(move |payload: &[u8]| {
        log.lock().unwrap().push(payload.to_vec());
        payload == b"downlink"
    }));
    let mut fresh = gateway.build_carrier_broadcast(b"downlink".to_vec()).unwrap();
    fresh.timestamp += 1;
    let ingest = bob.ingest_packet(fresh);
    assert_eq!(carriers(&ingest), [(gateway.local_peer_id().hex, b"downlink".to_vec(), false)]);
    assert!(ingest.relay.is_some(), "a verified downlink relays");

    let junk = gateway.build_carrier_broadcast(b"junk".to_vec()).unwrap();
    let ingest = bob.ingest_packet(junk);
    assert!(carriers(&ingest).is_empty() && ingest.relay.is_none(), "a refused downlink is not relayed");
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[test]
fn the_gateway_bit_is_advertised_and_found() {
    let (mut gateway, mut bob) = pair();
    assert!(bob.reachable_gateways().is_empty());
    gateway.set_gateway(true);
    assert!(gateway.gateway_enabled());
    let announce = gateway.build_announce().unwrap();
    let caps = Announcement::decode(&announce.payload).unwrap().capabilities.unwrap();
    assert!(caps.contains(PeerCapabilities::GATEWAY));
    let mut later = announce;
    later.timestamp += 1;
    assert!(sign_packet(&mut later, gateway.identity.signing_key()));
    bob.ingest_packet(later);
    assert_eq!(bob.reachable_gateways(), [gateway.local_peer_id()]);
    // Known from a sync replay only: listed, not reachable, not offered.
    let mut carol = MeshRouter::new(Identity::generate("carol"));
    let replayed = Announcement::decode(&gateway.build_announce().unwrap().payload).unwrap();
    carol.peers.learn_announce(gateway.local_peer_id(), replayed, true);
    assert!(carol.reachable_gateways().is_empty(), "heard of, not in range");

    gateway.set_gateway(false);
    let caps = Announcement::decode(&gateway.build_announce().unwrap().payload).unwrap().capabilities.unwrap();
    assert!(!caps.contains(PeerCapabilities::GATEWAY));
}

#[test]
fn no_uplink_to_an_unreachable_gateway_or_without_a_payload() {
    let alice = MeshRouter::new(Identity::generate("alice"));
    let gateway = MeshRouter::new(Identity::generate("gw"));
    assert!(alice.build_carrier_uplink(&gateway.local_peer_id(), b"x".to_vec()).is_none());
    let (alice, gateway) = pair();
    assert!(alice.build_carrier_uplink(&gateway.local_peer_id(), Vec::new()).is_none());
    assert!(alice.build_carrier_broadcast(Vec::new()).is_none());
}

#[test]
fn an_all_ones_recipient_is_a_broadcast_and_copies_never_cancel_its_relay() {
    let (gateway, mut bob) = pair();
    bob.set_carrier_gate(Box::new(|_: &[u8]| true));
    let mut packet = gateway.build_carrier_broadcast(b"downlink".to_vec()).unwrap();
    packet.recipient_id = Some([0xff; 8]);
    let first = bob.ingest_packet(packet.clone());
    assert_eq!(carriers(&first).len(), 1, "gated as a broadcast, not dropped as someone else's DM");
    let again = bob.ingest_packet(packet);
    assert!(again.events.is_empty());
    assert_eq!(again.duplicate, None, "a leaf behind us has no other way to get it");

    let chat = gateway.build_public_message("hello").unwrap();
    bob.ingest_packet(chat.clone());
    assert!(bob.ingest_packet(chat).duplicate.is_some(), "stored broadcasts still cancel");
}

#[test]
fn the_bridge_bit_and_cell_are_advertised_together_and_found() {
    let (mut bridge, mut bob) = pair();
    let plain = Announcement::decode(&bridge.build_announce().unwrap().payload).unwrap();
    assert_eq!(plain.bridge_geohash, None);
    assert!(!plain.capabilities.unwrap().contains(PeerCapabilities::BRIDGE));

    bridge.set_bridge(Some("u4pruy".into()));
    assert_eq!(bridge.bridge_cell(), Some("u4pruy"));
    let mut announce = bridge.build_announce().unwrap();
    let ann = Announcement::decode(&announce.payload).unwrap();
    assert!(ann.capabilities.unwrap().contains(PeerCapabilities::BRIDGE));
    assert_eq!(ann.bridge_geohash.as_deref(), Some("u4pruy"));

    assert!(bob.reachable_bridges().is_empty() && bob.advertised_bridge_cell().is_none());
    announce.timestamp += 1;
    assert!(sign_packet(&mut announce, bridge.identity.signing_key()));
    bob.ingest_packet(announce);
    assert_eq!(bob.reachable_bridges(), [bridge.local_peer_id()]);
    assert!(bob.reachable_gateways().is_empty(), "the bridge bit is not the gateway bit");
    assert_eq!(bob.advertised_bridge_cell().as_deref(), Some("u4pruy"));

    // A cell without the bit is not an island's cell.
    let mut carol = MeshRouter::new(Identity::generate("carol"));
    let mut cell_only = Announcement::decode(&bridge.build_announce().unwrap().payload).unwrap();
    cell_only.capabilities = Some(PeerCapabilities::empty());
    carol.peers.upsert_announce(
        bridge.local_peer_id(),
        cell_only,
        crate::peers::AnnounceTrust { verified: true, direct: true },
    );
    assert!(carol.advertised_bridge_cell().is_none());

    bridge.set_bridge(None);
    let off = Announcement::decode(&bridge.build_announce().unwrap().payload).unwrap();
    assert!(off.bridge_geohash.is_none() && !off.capabilities.unwrap().contains(PeerCapabilities::BRIDGE));
}

#[test]
fn the_gate_and_gateway_bit_report_what_was_set() {
    let mut a = MeshRouter::new(Identity::generate("alice"));
    assert!(!a.has_carrier_gate() && !a.gateway_enabled());
    a.set_carrier_gate(Box::new(|_| true));
    a.set_gateway(true);
    assert!(a.has_carrier_gate() && a.gateway_enabled());
    a.set_gateway(false);
    assert!(!a.gateway_enabled());
}
