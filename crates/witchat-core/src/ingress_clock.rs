//! Packet clocks, as iOS `BLEIngressPacketGuard.validatePayload`
//! (`bleMaxTimestampSkewMs`, already in v2.1.3). A live packet is sent the
//! moment it is made, so one far from our clock either way is a replay or
//! a forgery. A sync reply is old on purpose (it passed the sync gate
//! first), so only one from the future is refused.

use crate::router::MeshRouter;
use witchat_protocol::packet::now_millis;
use witchat_protocol::Packet;

/// iOS `TransportConfig.bleMaxTimestampSkewMs`.
pub(crate) const MAX_SKEW_MS: u64 = 120_000;

/// How far `timestamp` is from `now_ms` in the direction that counts, or
/// `None` when it is inside the window.
pub(crate) fn skew(timestamp: u64, is_rsr: bool, now_ms: u64) -> Option<u64> {
    let off = if is_rsr { timestamp.saturating_sub(now_ms) } else { timestamp.abs_diff(now_ms) };
    (off > MAX_SKEW_MS).then_some(off)
}

impl MeshRouter {
    /// False for a packet stamped too far from our clock. Checked before
    /// dedup, as the sync gate, so a refused copy does not block a good one.
    pub(crate) fn clock_accepted(&mut self, packet: &Packet) -> bool {
        let Some(off) = skew(packet.timestamp, packet.is_rsr, now_millis()) else {
            return true;
        };
        tracing::debug!(type_id = packet.type_id, skew_ms = off, rsr = packet.is_rsr, "drop: timestamp skewed");
        self.drop_packet("timestamp skewed");
        false
    }
}

#[cfg(test)]
#[path = "ingress_clock_tests.rs"]
mod tests;
