//! Nostr route exchange (Noise `0x22`, iOS `nostrRouteExchange`): a peer's
//! signed `[FAVORITED]` bundle sent inside a session, so each side learns the
//! other's npub without a favorite. The core only carries the text and the
//! session's proven Noise key; the app verifies the Schnorr binding, which
//! needs the Nostr crate, and decides when to send ours.

use crate::events::MeshEvent;
use crate::router::{Ingest, MeshRouter};
use witchat_protocol::{NoisePayloadType, Packet, PeerId};

/// Every route payload is a signed acceptance (`FriendInvite.favoriteAcceptancePayload`).
const ROUTE_PREFIX: &str = "[FAVORITED]:";

impl MeshRouter {
    /// A route payload, raised with the Noise key this session proved.
    /// Anything that is not UTF-8 `[FAVORITED]:…`, or a session without a
    /// proven key, is dropped here.
    pub(super) fn on_route_exchange(&mut self, sender: &PeerId, body: &[u8], out: &mut Ingest) {
        let Some(noise_key) = self.sessions.get(sender).and_then(|s| s.remote_static()) else {
            tracing::debug!(peer = %sender.hex, "nostr route: no proven session key; dropped");
            return;
        };
        let Some(text) = std::str::from_utf8(body).ok().filter(|t| t.starts_with(ROUTE_PREFIX)) else {
            tracing::debug!(peer = %sender.hex, bytes = body.len(), "nostr route: not a signed acceptance; dropped");
            return;
        };
        out.events.push(MeshEvent::NostrRoute { peer: sender.clone(), noise_key, text: text.to_string() });
    }

    /// Our route for `peer`, sealed in its session, or nothing when the
    /// session is not ready (iOS sends on authentication, never queues it)
    /// or `text` is not a signed acceptance.
    pub fn build_route_exchange(&mut self, peer: &PeerId, text: &str) -> Option<Packet> {
        if !text.starts_with(ROUTE_PREFIX) || !self.sessions.is_ready(peer) {
            return None;
        }
        self.encrypt_typed(peer, NoisePayloadType::NostrRouteExchange, text.as_bytes()).ok()
    }
}
