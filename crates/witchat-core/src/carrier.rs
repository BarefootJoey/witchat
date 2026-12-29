//! `nostrCarrier` (0x28) on the mesh, as iOS `BLEService+Courier` "Gateway
//! carrier": signed directed uplinks to a gateway, unsigned broadcast
//! downlinks from one. Policy (which events, quotas, loops) is the app's
//! gateway engine; this layer only authenticates and relays.

use crate::events::MeshEvent;
use crate::router::{Ingest, MeshRouter};
use witchat_crypto::{sign_packet, verify_packet_with};
use witchat_protocol::{MessageType, Packet, PeerCapabilities, PeerId, DEFAULT_TTL};

/// Decides whether a broadcast carrier may be delivered and relayed (iOS
/// `BLECarrierRelayGate`). The packet is unsigned and gets full fanout, so
/// only a fresh downlink whose carried event verifies may pass. The router
/// cannot check Nostr signatures itself, so the app injects this.
pub type CarrierGate = Box<dyn FnMut(&[u8]) -> bool + Send>;

#[derive(Default)]
pub(crate) struct CarrierState {
    gate: Option<CarrierGate>,
    /// Advertise the gateway bit: this node shares its internet.
    pub(crate) gateway: bool,
    /// The rendezvous cell we bridge, advertised with the bridge bit.
    pub(crate) bridge: Option<String>,
}

impl MeshRouter {
    /// Without a gate, broadcast carriers are neither delivered nor relayed.
    pub fn set_carrier_gate(&mut self, gate: CarrierGate) {
        self.carrier.gate = Some(gate);
    }

    pub fn has_carrier_gate(&self) -> bool {
        self.carrier.gate.is_some()
    }

    /// Turn the gateway bit on or off; the caller re-announces.
    pub fn set_gateway(&mut self, enabled: bool) {
        self.carrier.gateway = enabled;
    }

    pub fn gateway_enabled(&self) -> bool {
        self.carrier.gateway
    }

    /// Advertise the bridge bit and this cell, or neither; the caller
    /// re-announces. iOS advertises only while bridging with a known cell.
    pub fn set_bridge(&mut self, cell: Option<String>) {
        self.carrier.bridge = cell;
    }

    pub fn bridge_cell(&self) -> Option<&str> {
        self.carrier.bridge.as_deref()
    }

    /// Reachable peers advertising the gateway bit (iOS `reachableGatewayPeers`).
    pub fn reachable_gateways(&self) -> Vec<PeerId> {
        self.reachable_with(PeerCapabilities::GATEWAY).into_iter().map(|p| p.id).collect()
    }

    /// Reachable peers advertising the bridge bit (iOS `reachableBridgePeers`).
    pub fn reachable_bridges(&self) -> Vec<PeerId> {
        self.reachable_with(PeerCapabilities::BRIDGE).into_iter().map(|p| p.id).collect()
    }

    /// The cell a reachable bridge peer advertises, so a node with no
    /// location fix can still join its island's rendezvous (iOS
    /// `advertisedBridgeGeohash`, which also takes peers out of reach).
    pub fn advertised_bridge_cell(&self) -> Option<String> {
        self.reachable_with(PeerCapabilities::BRIDGE).into_iter().find_map(|p| p.bridge_geohash)
    }

    /// Sorted by peer id, so the pick is stable.
    fn reachable_with(&self, bit: u64) -> Vec<crate::peers::Peer> {
        let mut peers: Vec<_> = self
            .peers
            .list()
            .into_iter()
            .filter(|p| self.peers.is_reachable(&p.id))
            .filter(|p| p.capabilities.is_some_and(|c| c.contains(bit)))
            .collect();
        peers.sort_by(|a, b| a.id.hex.cmp(&b.id.hex));
        peers
    }

    /// A directed deposit (a gateway uplink or a bridge deposit), signed so
    /// the receiver can key its quotas to us (iOS `sendNostrCarrier`). None
    /// when the peer is out of reach.
    pub fn build_carrier_uplink(&self, gateway: &PeerId, payload: Vec<u8>) -> Option<Packet> {
        if payload.is_empty() || !self.peers.is_reachable(gateway) {
            return None;
        }
        let mut packet = Packet::new(MessageType::NostrCarrier as u8, self.identity.sender_id(), payload);
        packet.recipient_id = Some(gateway.routing_bytes()?);
        packet.ttl = DEFAULT_TTL;
        sign_packet(&mut packet, self.identity.signing_key()).then_some(packet)
    }

    /// An unsigned downlink broadcast (iOS `broadcastNostrCarrier`).
    pub fn build_carrier_broadcast(&self, payload: Vec<u8>) -> Option<Packet> {
        if payload.is_empty() {
            return None;
        }
        let mut packet = Packet::new(MessageType::NostrCarrier as u8, self.identity.sender_id(), payload);
        packet.ttl = DEFAULT_TTL;
        Some(packet)
    }

    /// iOS `handleNostrCarrier`. A carrier for someone else relays like a DM.
    /// One for us must verify against the sender's announced signing key,
    /// since quotas are keyed by depositor; the depositor may be several hops
    /// away. A broadcast passes the gate or is dropped unrelayed.
    pub(crate) fn handle_carrier(&mut self, sender: &PeerId, packet: &Packet, out: &mut Ingest) {
        let broadcast = packet.recipient_id.is_none_or(|r| r == [0xff; 8]);
        if broadcast {
            let accepted = self.carrier.gate.as_mut().is_some_and(|gate| gate(&packet.payload));
            if !accepted {
                self.drop_packet("carrier refused");
                return;
            }
            out.events.push(MeshEvent::NostrCarrier {
                from: sender.clone(),
                payload: packet.payload.clone(),
                directed: false,
            });
            out.relay = self.maybe_relay(packet);
            return;
        }
        if !self.is_for_us(packet) {
            out.relay = self.maybe_relay(packet);
            return;
        }
        let signed = self.peers.get(sender).is_some_and(|p| verify_packet_with(packet, &p.signing_public_key));
        if !signed {
            tracing::debug!(sender = %sender.hex, "carrier: uplink without a valid packet signature");
            self.drop_packet("carrier unsigned");
            return;
        }
        out.events.push(MeshEvent::NostrCarrier {
            from: sender.clone(),
            payload: packet.payload.clone(),
            directed: true,
        });
    }
}

#[cfg(test)]
#[path = "carrier_tests.rs"]
mod tests;
