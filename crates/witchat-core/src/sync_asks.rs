//! Sync replies, as iOS `RequestSyncManager` and
//! `BLEIngressPacketGuard.validatePayload`. A packet carrying the
//! sync-reply flag (RSR) says "old on purpose: you asked for this", and iOS
//! lets such packets skip its freshness checks. So one is accepted only
//! when it is of a type sync serves, sent to everyone, and arrives from a
//! peer we asked moments ago; anything else would let anyone push stored
//! traffic at us under the flag.

use crate::router::MeshRouter;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use witchat_protocol::{MessageType, Packet, PeerId};

/// iOS `responseWindow`: replies must keep arriving this close together.
pub(crate) const RESPONSE_WINDOW: Duration = Duration::from_secs(30);
/// iOS `maxResponseLifetime`: however busy, an ask is spent this long after
/// it went out (a 1 MiB file takes about a minute to sync over Bluetooth).
pub(crate) const MAX_RESPONSE_LIFETIME: Duration = Duration::from_secs(300);

struct Pending {
    asked: Instant,
    last: Instant,
}

impl Pending {
    fn live(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last) <= RESPONSE_WINDOW
            && now.saturating_duration_since(self.asked) <= MAX_RESPONSE_LIFETIME
    }
}

/// Peers we sent a sync request to, by peer id. Only direct neighbors are
/// asked and spent asks are pruned on every new one, so it stays small.
#[derive(Default)]
pub(crate) struct SyncAsks {
    pending: HashMap<String, Pending>,
}

impl SyncAsks {
    pub(crate) fn asked(&mut self, peer: &PeerId, now: Instant) {
        self.pending.retain(|_, p| p.live(now));
        self.pending.insert(peer.hex.clone(), Pending { asked: now, last: now });
    }

    /// True for a reply from a peer we asked, whose window it then slides.
    pub(crate) fn accepts(&mut self, peer: &PeerId, now: Instant) -> bool {
        match self.pending.get_mut(&peer.hex) {
            Some(p) if p.live(now) => {
                p.last = p.last.max(now);
                true
            }
            _ => false,
        }
    }
}

/// iOS `isGossipServedPayloadType` on the type a fragment carries (header byte 12).
pub(crate) fn carries_served_type(fragment: &Packet) -> bool {
    fragment.payload.get(12).copied().and_then(MessageType::from_u8).is_some_and(MessageType::is_gossip_served)
}

/// iOS `isPermittedRSRPacket`: a fragment by the type it carries, anything
/// else a served type to the broadcast address.
fn permitted(packet: &Packet) -> bool {
    match MessageType::from_u8(packet.type_id) {
        Some(MessageType::Fragment) => carries_served_type(packet),
        Some(ty) => ty.is_gossip_served() && crate::gossip::Gossip::broadcast(packet),
        None => false,
    }
}

impl MeshRouter {
    /// False for a sync reply we must refuse. The responder is the peer the
    /// link is bound to, or the claimed sender on a link not yet bound (iOS
    /// `validationPeerID`). Checked before dedup, so a refused copy does not
    /// block the genuine one.
    pub(crate) fn sync_reply_accepted(&mut self, packet: &Packet, neighbor: Option<&PeerId>) -> bool {
        if !packet.is_rsr {
            return true;
        }
        let responder = neighbor.cloned().or_else(|| PeerId::from_routing_bytes(&packet.sender_id));
        let accepted =
            permitted(packet) && responder.as_ref().is_some_and(|p| self.sync_asks.accepts(p, Instant::now()));
        if !accepted {
            tracing::debug!(
                type_id = packet.type_id,
                responder = %responder.map(|p| p.hex).unwrap_or_default(),
                "drop: sync reply not of a served type or not asked for"
            );
            self.drop_packet("sync reply refused");
        }
        accepted
    }
}

#[cfg(test)]
#[path = "sync_asks_tests.rs"]
mod tests;
