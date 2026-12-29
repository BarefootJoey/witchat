//! Leave (`0x03`), as iOS `handleLeave`: acted on and relayed only when
//! signed by the key the sender announced, and never when replayed by sync
//! (RSR, upstream #2440). The sender id is unauthenticated, so without the
//! signature anyone in range could make a peer vanish from every screen.

use crate::events::MeshEvent;
use crate::router::{Ingest, MeshRouter};
use witchat_crypto::verify_packet_with;
use witchat_protocol::{Packet, PeerId};

impl MeshRouter {
    /// A refused leave changes nothing and is not relayed.
    pub(crate) fn handle_leave(&mut self, sender: PeerId, packet: &Packet, out: &mut Ingest) {
        if packet.is_rsr {
            tracing::debug!(sender = %sender.hex, "drop: leave replayed by sync");
            self.drop_packet("leave replayed");
            return;
        }
        if !self.peers.get(&sender).is_some_and(|p| verify_packet_with(packet, &p.signing_public_key)) {
            tracing::debug!(sender = %sender.hex, "drop: leave not signed by a known sender");
            self.drop_packet("leave unsigned");
            return;
        }
        // iOS also retires transport state: a session left standing would
        // keep sending DMs over the mesh to a peer that said it is gone,
        // rather than handing them to a courier or Nostr.
        self.sessions.remove(&sender);
        self.peers.mark_gone(&sender);
        self.gossip.forget_peer(&packet.sender_id);
        out.events.push(MeshEvent::PeerLost(sender));
        out.relay = self.maybe_relay(packet);
    }
}

#[cfg(test)]
#[path = "leave_tests.rs"]
mod tests;
