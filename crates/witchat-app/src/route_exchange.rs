//! Nostr route exchange (Noise `0x22`, iOS `ChatPrivateConversationCoordinator`
//! `handleNostrRouteExchangePayload` and `maybeExchangeNostrRouteOverNoise`):
//! the worker verifies a received route and sends ours once per connection.
//! The UI decides when we may send (mutual DM, verified, or favorite).

use crate::mesh_worker::{send, UiEvent, Worker};
use std::collections::HashSet;
use witchat_core::MeshRouter;
use witchat_protocol::{Packet, PeerId};

/// The npub in `text` when its signed binding names exactly `noise_key`, the
/// key the peer's session proved (iOS `verified.noisePublicKey == peerNoiseKey`).
pub(crate) fn verified_route(noise_key: &[u8; 32], text: &str) -> Option<String> {
    let binding = witchat_nostr::verify_favorited(text)?;
    (binding.noise == *noise_key).then_some(binding.npub)
}

/// The UI event for a received route, or nothing when the peer is blocked
/// or the binding is not signed over its own session key.
pub(crate) fn route_event(
    blocked: &HashSet<String>,
    peer: &PeerId,
    noise_key: &[u8; 32],
    text: &str,
) -> Option<UiEvent> {
    let fingerprint = witchat_protocol::fingerprint_hex(noise_key);
    if blocked.contains(&fingerprint) {
        tracing::info!(peer = %peer.hex, "nostr route: from a blocked peer; dropped");
        return None;
    }
    let Some(npub) = verified_route(noise_key, text) else {
        tracing::warn!(peer = %peer.hex, "nostr route: binding does not verify for this session; dropped");
        return None;
    };
    tracing::info!(peer = %peer.hex, "nostr route: learned a verified npub over Noise");
    Some(UiEvent::NostrRoute { id: peer.hex.clone(), fingerprint, npub })
}

/// Peers sent our route on this connection (iOS `sentNostrRouteExchanges`).
#[derive(Default)]
pub(crate) struct RouteGate {
    sent: HashSet<String>,
}

impl RouteGate {
    /// Our route for `peer`, once per connection and only over a ready
    /// session; a peer without one is tried again at its next authentication.
    pub(crate) fn build(&mut self, router: &mut MeshRouter, peer: &PeerId, text: &str) -> Option<Packet> {
        if self.sent.contains(&peer.hex) {
            return None;
        }
        let packet = router.build_route_exchange(peer, text)?;
        self.sent.insert(peer.hex.clone());
        Some(packet)
    }

    /// iOS `clearNostrRouteExchangeSent`: the next encounter sends it again,
    /// in case either side missed it.
    pub(crate) fn forget(&mut self, peer: &PeerId) {
        self.sent.remove(&peer.hex);
    }

    pub(crate) fn clear(&mut self) {
        self.sent.clear();
    }
}

impl Worker {
    pub(crate) fn on_nostr_route(&mut self, peer: &PeerId, noise_key: &[u8; 32], text: &str) {
        if let Some(event) = route_event(&self.blocked, peer, noise_key, text) {
            send(&self.evt_tx, event);
        }
    }

    /// The UI found `id` eligible: send our route if the gate allows.
    pub(crate) fn offer_route(&mut self, id: &str) {
        let peer = PeerId::from_hex(id);
        let identity = &self.router.identity;
        let Some(text) = self.nostr.signed_favorited(&identity.noise_public(), &identity.signing_public()) else {
            tracing::warn!("nostr route: could not sign our binding");
            return;
        };
        if let Some(packet) = self.route_sent.build(&mut self.router, &peer, &text) {
            tracing::info!(peer = %peer.hex, "nostr route: sent ours over Noise");
            self.out.send(&packet);
        }
    }
}

#[cfg(test)]
#[path = "route_exchange_tests.rs"]
mod tests;
