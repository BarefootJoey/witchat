//! Public `#mesh` messages (iOS `BLEPublicMessageHandler`, upstream #1345):
//! fresh, signed by the sender's announced key, then shown, kept for sync and
//! relayed. The sender id is unauthenticated, so without the signature anyone
//! could post under a known peer's name.

use crate::events::{ChatLine, MeshEvent};
use crate::router::{Ingest, MeshRouter};
use witchat_crypto::verify_packet_with;
use witchat_protocol::packet::now_millis;
use witchat_protocol::{ChatMessage, Packet, PeerId};

/// iOS `syncPublicMessageMaxAgeSeconds`: older broadcasts are refused live,
/// and gossip keeps public history this long, so a phone walking between
/// partitions still carries the room's recent messages.
pub(crate) const PUBLIC_MESSAGE_MAX_AGE_MS: u64 = 6 * 60 * 60 * 1000;

impl MeshRouter {
    /// A rejected message is neither shown, stored for sync, nor relayed.
    pub(crate) fn handle_public_message(&mut self, sender: &PeerId, packet: &Packet, out: &mut Ingest) {
        let age_ms = now_millis().saturating_sub(packet.timestamp);
        if age_ms > PUBLIC_MESSAGE_MAX_AGE_MS {
            tracing::debug!(sender = %sender.hex, age_ms, "drop: stale public message");
            self.drop_packet("public message stale");
            return;
        }
        let Some(peer) = self.peers.get(sender).filter(|p| verify_packet_with(packet, &p.signing_public_key)) else {
            tracing::debug!(sender = %sender.hex, "drop: public message not signed by a known sender");
            self.drop_packet("public message unsigned");
            return;
        };
        let from = peer.nickname.clone();
        let Some(content) = decode_public_content(&packet.payload) else {
            tracing::debug!(
                sender = %sender.hex,
                payload = packet.payload.len(),
                "drop: public payload is not UTF-8 or legacy ChatMessage"
            );
            self.drop_packet("public payload undecodable");
            return;
        };
        tracing::debug!(sender = %sender.hex, chars = content.len(), "public message");
        self.remember_public(packet);
        out.events.push(MeshEvent::PublicMessage(ChatLine {
            id: format!("{}-{}", sender.hex, packet.timestamp),
            from,
            peer_id: Some(sender.clone()),
            content,
            timestamp_ms: packet.timestamp,
            is_self: false,
            is_private: false,
        }));
        out.relay = self.maybe_relay(packet);
    }
}

/// Official public chat payload is UTF-8. Fall back to the pre-rewrite
/// `BitchatMessage` binary envelope so older lab captures still decode.
fn decode_public_content(payload: &[u8]) -> Option<String> {
    if payload.is_empty() {
        return None;
    }
    if let Ok(text) = std::str::from_utf8(payload) {
        return Some(text.to_string());
    }
    ChatMessage::decode(payload).map(|msg| msg.content)
}

#[cfg(test)]
#[path = "public_message_tests.rs"]
mod tests;
