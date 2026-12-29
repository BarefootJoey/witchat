//! Gateway mode, as iOS `GatewayService`: an opt-in "share my internet with
//! the mesh". While on, this device publishes signed geohash events that
//! mesh-only peers deposit (uplink) and rebroadcasts relay events onto the
//! mesh (downlink). Any device, switch or not, takes carried downlinks and
//! hands its own events to a gateway when it has no relay.
//!
//! Keys never leave the author: the gateway carries finished events and
//! verifies each before publishing or rebroadcasting; receivers verify again.
//!
//! Loop rules (iOS):
//! 1. An event learned from a mesh downlink is never published, uplinked or
//!    rebroadcast, so a second gateway cannot echo mesh traffic back out.
//! 2. A deposit is published at most once, a relay event rebroadcast at most
//!    once, and an event we published is never rebroadcast (its relay echo).
//! 3. Only freshly composed events are uplinked: the app calls [`Gateway::uplink`]
//!    from its send path only; the rule 1 and 2 caches backstop it.
//!
//! Pure policy: methods take the clock and return [`Action`]s for the app.

mod engine;
mod gate;

pub use engine::{BoundedIdSet, Config, QueuedUplink, RelayEngine, VerifyBudget};
pub use gate::{relay_gate, CarrierGate};

use nostr_sdk::prelude::*;
use std::time::Duration;
use witchat_protocol::{CarrierDirection, NostrCarrier};

/// iOS `GatewayService.Limits`.
pub const LIMITS: Config = Config {
    max_queued_uplinks: 20,
    max_queued_uplinks_per_depositor: 5,
    uplink_events_per_minute_per_depositor: 10,
    downlink_events_per_minute: 30,
    max_pending_downlinks: 30,
    max_event_age_secs: 15 * 60,
    max_tracked_event_ids: 512,
};

/// Ephemeral geohash chat, place-feed posts and replies, reactions. DMs,
/// profiles and courier drops never cross.
pub const CARRIED_KINDS: [u16; 3] = [20000, 1, 7];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Publish this verified event to the relays for `geohash`.
    Publish { event: Box<Event>, geohash: String },
    /// Broadcast this encoded `FromGateway` carrier on the mesh.
    Broadcast(Vec<u8>),
    /// Show this verified carried event as if a relay had delivered it.
    Deliver { event: Box<Event>, geohash: String },
    /// Call [`Gateway::drain_timer_fired`] after this long.
    DrainAfter(Duration),
}

pub struct Gateway {
    enabled: bool,
    engine: RelayEngine,
}

impl Default for Gateway {
    fn default() -> Self {
        Self::new(false)
    }
}

impl Gateway {
    pub fn new(enabled: bool) -> Self {
        Self { enabled, engine: RelayEngine::new(LIMITS) }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn engine(&self) -> &RelayEngine {
        &self.engine
    }

    /// True when the switch changed; turning it off drops queued work.
    pub fn set_enabled(&mut self, enabled: bool) -> bool {
        if enabled == self.enabled {
            return false;
        }
        self.enabled = enabled;
        if !enabled {
            self.engine.clear_queues();
        }
        true
    }

    /// Panic wipe: off, and every queue and loop cache gone.
    pub fn reset(&mut self) {
        self.enabled = false;
        self.engine.reset();
    }

    /// A carrier from the router: a signed deposit for us (`directed`) or a
    /// downlink broadcast. A direction on the wrong kind of packet is malformed.
    pub fn on_carrier(
        &mut self,
        payload: &[u8],
        from: &str,
        directed: bool,
        relays_up: bool,
        now_ms: u64,
    ) -> Vec<Action> {
        let Some(carrier) = NostrCarrier::decode(payload) else {
            tracing::debug!(from = %short(from), "gateway: undecodable carrier");
            return Vec::new();
        };
        match carrier.direction {
            CarrierDirection::ToGateway if directed => self.on_deposit(&carrier, from, relays_up, now_ms),
            CarrierDirection::FromGateway if !directed => self.on_downlink(&carrier, now_ms),
            // Bridge carriers are the bridge's, which witchat does not run yet.
            _ => Vec::new(),
        }
    }

    fn on_deposit(&mut self, carrier: &NostrCarrier, depositor: &str, relays_up: bool, now_ms: u64) -> Vec<Action> {
        if !self.enabled {
            return Vec::new();
        }
        // Cheap checks, then dedup, then the rate token, and only then the
        // Schnorr verify: a flood of distinct junk costs no crypto.
        let Some(event) = self.structurally_valid(carrier, now_ms) else {
            tracing::debug!(depositor = %short(depositor), "gateway: deposit failed validation");
            return Vec::new();
        };
        let id = event.id.to_hex();
        if self.engine.is_uplink_duplicate(&id) {
            return Vec::new();
        }
        if !self.engine.allow_uplink_deposit(depositor, now_ms) {
            tracing::debug!(depositor = %short(depositor), "gateway: deposit rate-limited");
            return Vec::new();
        }
        if event.verify().is_err() {
            tracing::debug!(depositor = %short(depositor), "gateway: deposit has a bad signature");
            return Vec::new();
        }
        let geohash = carrier.geohash.clone();
        let mut actions = Vec::new();
        if relays_up {
            actions.push(self.publish(event.clone(), &geohash));
        } else if !self.engine.enqueue_uplink(depositor, &geohash, event.clone()) {
            tracing::debug!(depositor = %short(depositor), "gateway: uplink queue quota reached");
            // Never published and seen by nobody else: showing it would
            // diverge our timeline from the channel's.
            return Vec::new();
        }
        actions.push(Action::Deliver { event: Box::new(event), geohash });
        actions
    }

    /// Publish what was queued while relays were down; call on reconnect.
    pub fn flush_queued_uplinks(&mut self, relays_up: bool) -> Vec<Action> {
        if !self.enabled || !relays_up {
            return Vec::new();
        }
        let queued = self.engine.take_queued_uplinks();
        queued.into_iter().map(|q| self.publish(q.event, &q.scope)).collect()
    }

    fn publish(&mut self, event: Event, geohash: &str) -> Action {
        self.engine.published_ids.insert(&event.id.to_hex());
        tracing::info!(geohash, "gateway: publishing a carried event");
        Action::Publish { event: Box::new(event), geohash: geohash.to_string() }
    }

    /// Every event a joined cell's relay subscription delivers. Fresh,
    /// cell-matched, never-mesh-carried events go out on the mesh within the
    /// airtime budget. `verified`: the relay pipeline already checked it.
    pub fn rebroadcast(&mut self, event: &Event, geohash: &str, verified: bool, now_ms: u64) -> Vec<Action> {
        if !self.enabled || !CARRIED_KINDS.contains(&event.kind.as_u16()) {
            return Vec::new();
        }
        // History backfill is older than any receiver accepts: no budget on it.
        if !self.engine.is_fresh(event, now_ms) || !has_tag(event, "g", geohash) {
            return Vec::new();
        }
        let id = event.id.to_hex();
        if self.engine.mesh_broadcast_ids.contains(&id)
            || self.engine.published_ids.contains(&id)
            || self.engine.rebroadcast_ids.contains(&id)
            || self.engine.has_pending_downlink(&id)
        {
            return Vec::new();
        }
        if !verified && event.verify().is_err() {
            return Vec::new();
        }
        self.engine.enqueue_pending_downlink(event.clone(), geohash);
        self.drain(now_ms)
    }

    /// The timer from [`Action::DrainAfter`] fired.
    pub fn drain_timer_fired(&mut self, now_ms: u64) -> Vec<Action> {
        // Switching off cleared the queue, so a late timer sends nothing.
        self.engine.drain_timer_fired();
        self.drain(now_ms)
    }

    fn drain(&mut self, now_ms: u64) -> Vec<Action> {
        let (payloads, wait) = self.engine.drain_pending_downlinks(CarrierDirection::FromGateway, now_ms, |_, _| false);
        let mut actions: Vec<Action> = payloads.into_iter().map(Action::Broadcast).collect();
        actions.extend(wait.map(Action::DrainAfter));
        actions
    }

    /// Receiver role: dedup before the verify, so only verified ids enter the
    /// cache and a forged copy cannot poison it.
    fn on_downlink(&mut self, carrier: &NostrCarrier, now_ms: u64) -> Vec<Action> {
        let Some(event) = self.structurally_valid(carrier, now_ms) else { return Vec::new() };
        let id = event.id.to_hex();
        if self.engine.mesh_broadcast_ids.contains(&id) || event.verify().is_err() {
            return Vec::new();
        }
        self.engine.mesh_broadcast_ids.insert(&id);
        vec![Action::Deliver { event: Box::new(event), geohash: carrier.geohash.clone() }]
    }

    /// Sender role: our freshly signed event, for a gateway peer, when we
    /// have no relay. Returns the chosen gateway and the payload to send it.
    /// Fire and forget, as iOS v1: no ack.
    pub fn uplink(
        &self,
        event: &Event,
        geohash: &str,
        relays_up: bool,
        gateways: &[String],
    ) -> Option<(String, Vec<u8>)> {
        if relays_up {
            return None;
        }
        let id = event.id.to_hex();
        if self.engine.mesh_broadcast_ids.contains(&id) || self.engine.published_ids.contains(&id) {
            return None;
        }
        // One gateway is enough: relays fan out from there.
        let gateway = gateways.first()?;
        let carrier = NostrCarrier::new(CarrierDirection::ToGateway, geohash, event.as_json().into_bytes())?;
        tracing::info!(geohash, gateway = %short(gateway), "gateway: handing our event to a mesh gateway");
        Some((gateway.clone(), carrier.encode()))
    }

    /// Parse, size, geohash, kind, `g` tag and freshness: no signature check.
    fn structurally_valid(&self, carrier: &NostrCarrier, now_ms: u64) -> Option<Event> {
        if !crate::geo::is_valid_geohash(&carrier.geohash) {
            return None;
        }
        let event = Event::from_json(&carrier.event_json).ok()?;
        let ok = CARRIED_KINDS.contains(&event.kind.as_u16())
            && has_tag(&event, "g", &carrier.geohash)
            && self.engine.is_fresh(&event, now_ms);
        ok.then_some(event)
    }
}

pub(crate) use gate::VERIFICATIONS_PER_MINUTE;

pub(crate) fn has_tag(event: &Event, name: &str, value: &str) -> bool {
    event.tags.iter().any(|t| {
        let s = t.as_slice();
        s.len() >= 2 && s[0] == name && s[1] == value
    })
}

/// Kinds a carried event may be, for the receiver's routing.
pub fn is_chat(event: &Event) -> bool {
    event.kind == Kind::Custom(20000)
}

fn short(peer: &str) -> &str {
    peer.get(..8).unwrap_or(peer)
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
