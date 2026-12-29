//! The router's side of courier drops over the bridge (iOS `BLEService`
//! "Courier over the bridge"): seal a carry-only copy for relays, open a
//! drop addressed to us, and hand a drop to the local peer it is for.

use crate::router::{Ingest, MeshRouter};
use witchat_protocol::courier::{candidate_tags, CourierEnvelope};
use witchat_protocol::packet::now_millis;
use witchat_protocol::{Packet, PeerId};

impl MeshRouter {
    /// The Noise key mail to `peer` is sealed to, even after it left the
    /// peer table.
    pub fn noise_key_for(&self, peer: &PeerId) -> Option<[u8; 32]> {
        self.noise_key_of(peer)
    }

    /// Our DM sealed for a relay drop: the courier sealing rules, but carry
    /// only, since a relay copy never sprays.
    pub fn seal_for_bridge(
        &mut self,
        recipient_key: &[u8; 32],
        message_id: &str,
        text: &str,
    ) -> Option<CourierEnvelope> {
        self.seal_for_courier(recipient_key, message_id, text).map(|env| env.with_copies(1))
    }

    /// A drop fetched for us. False when it is not ours after all (stale
    /// tag, or it would not open), so it stays retryable; true once it was
    /// shown, a duplicate, or refused after opening.
    pub fn open_bridged(&mut self, env: &CourierEnvelope, out: &mut Ingest) -> bool {
        let now = now_millis();
        if env.is_expired(now) || !candidate_tags(&self.identity.noise_public(), now).contains(&env.recipient_tag) {
            return false;
        }
        self.open_envelope(env, now, out)
    }

    /// A drop fetched for a local peer, as a directed courier packet. None
    /// unless the peer is a neighbor with a secured session: a stale record
    /// or a relayed path is not delivery, and the drop stays retryable.
    pub fn deliver_bridged(&self, env: &CourierEnvelope, to: &PeerId) -> Option<Packet> {
        let live = self.peers.get(to).is_some_and(|p| p.connected && p.direct) && self.sessions.is_ready(to);
        live.then(|| self.courier_packet(env, to)).flatten()
    }

    /// Verified, reachable peers with their Noise keys: whose drops we watch.
    pub fn bridge_watch_peers(&self) -> Vec<(String, [u8; 32])> {
        self.peers
            .list()
            .into_iter()
            .filter(|p| p.verified && p.connected)
            .filter_map(|p| Some((p.id.hex, <[u8; 32]>::try_from(p.noise_public_key.as_slice()).ok()?)))
            .collect()
    }
}

#[cfg(test)]
#[path = "bridge_tests.rs"]
mod tests;
