//! Whether a received broadcast carrier may be delivered and relayed, as iOS
//! `BLECarrierRelayGate`. The packet is unsigned and gets full fanout, so only
//! a fresh, well-formed downlink whose event verifies passes. Applies to
//! bridge downlinks too, so witchat keeps relaying a phone's bridge traffic.

use super::{has_tag, VerifyBudget, CARRIED_KINDS, LIMITS};
use nostr_sdk::prelude::*;
use witchat_protocol::{CarrierDirection, NostrCarrier};

/// iOS caps signature checks so junk cannot hog the receive path.
pub(crate) const VERIFICATIONS_PER_MINUTE: u32 = 720;
/// Bridge downlinks: rendezvous chat and presence, tagged `r` with the cell.
const BRIDGE_KINDS: [u16; 2] = [20000, 20001];

pub struct CarrierGate {
    budget: VerifyBudget,
}

impl Default for CarrierGate {
    fn default() -> Self {
        Self { budget: VerifyBudget::new(VERIFICATIONS_PER_MINUTE) }
    }
}

impl CarrierGate {
    pub fn accepts(&mut self, payload: &[u8], now_ms: u64) -> bool {
        let Some(carrier) = NostrCarrier::decode(payload) else { return false };
        if !crate::geo::is_valid_geohash(&carrier.geohash) {
            return false;
        }
        let Ok(event) = Event::from_json(&carrier.event_json) else { return false };
        let fresh = (now_ms / 1000).abs_diff(event.created_at.as_secs()) <= LIMITS.max_event_age_secs;
        if !matches(&event, &carrier) || !fresh || !self.budget.take(now_ms) {
            return false;
        }
        event.verify().is_ok()
    }
}

/// A gate on the system clock, in the shape the mesh router takes.
pub fn relay_gate() -> impl FnMut(&[u8]) -> bool + Send {
    let mut gate = CarrierGate::default();
    move |payload| gate.accepts(payload, witchat_protocol::packet::now_millis())
}

/// The kinds and cell tag each downlink direction may carry. Uplinks are
/// never broadcast.
fn matches(event: &Event, carrier: &NostrCarrier) -> bool {
    let (tag, kinds): (&str, &[u16]) = match carrier.direction {
        CarrierDirection::FromGateway => ("g", &CARRIED_KINDS),
        CarrierDirection::FromBridge => ("r", &BRIDGE_KINDS),
        CarrierDirection::ToGateway | CarrierDirection::ToBridge => return false,
    };
    kinds.contains(&event.kind.as_u16()) && has_tag(event, tag, &carrier.geohash)
}
