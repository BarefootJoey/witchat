//! Queueing, rate limits, freshness and loop-prevention state shared by the
//! gateway and the bridge, as iOS `CarrierRelayEngine`. Pure: the
//! caller passes the clock in milliseconds.

use nostr_sdk::prelude::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;
use witchat_protocol::{CarrierDirection, NostrCarrier};

const WINDOW_MS: u64 = 60_000;
/// iOS floors a drain delay at 50 ms.
const MIN_DRAIN_MS: u64 = 50;

#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub max_queued_uplinks: usize,
    pub max_queued_uplinks_per_depositor: usize,
    pub uplink_events_per_minute_per_depositor: usize,
    pub downlink_events_per_minute: usize,
    pub max_pending_downlinks: usize,
    pub max_event_age_secs: u64,
    pub max_tracked_event_ids: usize,
}

/// Insertion-ordered set of event ids; the oldest is evicted when full
/// (iOS `BoundedIDSet`).
#[derive(Debug, Clone)]
pub struct BoundedIdSet {
    ids: HashSet<String>,
    order: VecDeque<String>,
    capacity: usize,
}

impl BoundedIdSet {
    pub fn new(capacity: usize) -> Self {
        Self { ids: HashSet::new(), order: VecDeque::new(), capacity }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    /// False when the id was already present.
    pub fn insert(&mut self, id: &str) -> bool {
        if !self.ids.insert(id.to_string()) {
            return false;
        }
        self.order.push_back(id.to_string());
        while self.order.len() > self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.ids.remove(&old);
            }
        }
        true
    }
}

#[derive(Debug, Clone)]
pub struct QueuedUplink {
    pub depositor: String,
    pub scope: String,
    pub event: Event,
}

pub struct RelayEngine {
    config: Config,
    /// Loop rule 1: ids seen in downlink mesh broadcasts.
    pub mesh_broadcast_ids: BoundedIdSet,
    /// Loop rule 2: ids this device published to relays.
    pub published_ids: BoundedIdSet,
    /// Ids this device rebroadcast onto the mesh.
    pub rebroadcast_ids: BoundedIdSet,
    queued_uplinks: Vec<QueuedUplink>,
    pending_downlinks: VecDeque<(Event, String)>,
    uplink_deposit_times: HashMap<String, Vec<u64>>,
    downlink_send_times: Vec<u64>,
    drain_scheduled: bool,
}

impl RelayEngine {
    pub fn new(config: Config) -> Self {
        let ids = || BoundedIdSet::new(config.max_tracked_event_ids);
        Self {
            config,
            mesh_broadcast_ids: ids(),
            published_ids: ids(),
            rebroadcast_ids: ids(),
            queued_uplinks: Vec::new(),
            pending_downlinks: VecDeque::new(),
            uplink_deposit_times: HashMap::new(),
            downlink_send_times: Vec::new(),
            drain_scheduled: false,
        }
    }

    pub fn queued_uplinks(&self) -> &[QueuedUplink] {
        &self.queued_uplinks
    }

    pub fn pending_downlinks(&self) -> usize {
        self.pending_downlinks.len()
    }

    /// Turning the switch off drops queued work but keeps the loop caches.
    pub fn clear_queues(&mut self) {
        self.queued_uplinks.clear();
        self.pending_downlinks.clear();
        self.drain_scheduled = false;
        self.uplink_deposit_times.clear();
    }

    /// Panic wipe: everything, the loop caches included.
    pub fn reset(&mut self) {
        *self = Self::new(self.config);
    }

    /// `created_at` within the accepted clock skew, either way.
    pub fn is_fresh(&self, event: &Event, now_ms: u64) -> bool {
        (now_ms / 1000).abs_diff(event.created_at.as_secs()) <= self.config.max_event_age_secs
    }

    pub fn is_uplink_duplicate(&self, id: &str) -> bool {
        self.mesh_broadcast_ids.contains(id)
            || self.published_ids.contains(id)
            || self.queued_uplinks.iter().any(|q| q.event.id.to_hex() == id)
    }

    pub fn has_pending_downlink(&self, id: &str) -> bool {
        self.pending_downlinks.iter().any(|(e, _)| e.id.to_hex() == id)
    }

    /// Held while relays are down: bounded per depositor, drop-oldest overall.
    pub fn enqueue_uplink(&mut self, depositor: &str, scope: &str, event: Event) -> bool {
        let from_depositor = self.queued_uplinks.iter().filter(|q| q.depositor == depositor).count();
        if from_depositor >= self.config.max_queued_uplinks_per_depositor {
            return false;
        }
        if self.queued_uplinks.len() >= self.config.max_queued_uplinks {
            let excess = self.queued_uplinks.len() + 1 - self.config.max_queued_uplinks;
            self.queued_uplinks.drain(..excess);
        }
        self.queued_uplinks.push(QueuedUplink { depositor: depositor.into(), scope: scope.into(), event });
        true
    }

    /// Everything queued, oldest first. A queued id counts as a duplicate,
    /// so nothing here was published meanwhile.
    pub fn take_queued_uplinks(&mut self) -> Vec<QueuedUplink> {
        std::mem::take(&mut self.queued_uplinks)
    }

    /// One token per deposit, per depositor, per sliding minute.
    pub fn allow_uplink_deposit(&mut self, depositor: &str, now_ms: u64) -> bool {
        let cutoff = now_ms.saturating_sub(WINDOW_MS);
        let times = self.uplink_deposit_times.entry(depositor.to_string()).or_default();
        times.retain(|t| *t >= cutoff);
        if times.len() >= self.config.uplink_events_per_minute_per_depositor {
            return false;
        }
        times.push(now_ms);
        if self.uplink_deposit_times.len() > self.config.max_tracked_event_ids {
            self.uplink_deposit_times.retain(|_, t| t.iter().any(|t| *t >= cutoff));
        }
        true
    }

    /// Drop-oldest past the cap: fresher chat is worth more. A dropped event
    /// is not marked rebroadcast, so a relay redelivery can still carry it.
    pub fn enqueue_pending_downlink(&mut self, event: Event, scope: &str) {
        self.pending_downlinks.push_back((event, scope.to_string()));
        while self.pending_downlinks.len() > self.config.max_pending_downlinks {
            self.pending_downlinks.pop_front();
        }
    }

    /// Keep only the pending downlinks `keep` accepts.
    pub fn retain_pending_downlinks(&mut self, mut keep: impl FnMut(&Event, &str) -> bool) {
        self.pending_downlinks.retain(|(e, scope)| keep(e, scope));
    }

    /// Arm the drain timer for a holdoff; false when one is already armed.
    pub fn arm_drain(&mut self) -> bool {
        !std::mem::replace(&mut self.drain_scheduled, true)
    }

    /// Encode and hand out as many pending downlinks as the airtime budget
    /// allows, skipping stale ones and any `skip` matches at send time.
    /// Returns the payloads and, when some remain and no timer is armed, how
    /// long until the window frees.
    pub fn drain_pending_downlinks(
        &mut self,
        direction: CarrierDirection,
        now_ms: u64,
        skip: impl Fn(&RelayEngine, &Event) -> bool,
    ) -> (Vec<Vec<u8>>, Option<Duration>) {
        let cutoff = now_ms.saturating_sub(WINDOW_MS);
        self.downlink_send_times.retain(|t| *t >= cutoff);
        let mut sent = Vec::new();
        while self.downlink_send_times.len() < self.config.downlink_events_per_minute {
            let Some((event, scope)) = self.pending_downlinks.pop_front() else { break };
            if !self.is_fresh(&event, now_ms) || skip(self, &event) {
                continue;
            }
            let Some(carrier) = NostrCarrier::new(direction, &scope, event.as_json().into_bytes()) else {
                continue;
            };
            sent.push(carrier.encode());
            self.rebroadcast_ids.insert(&event.id.to_hex());
            self.downlink_send_times.push(now_ms);
        }
        (sent, self.schedule_drain(now_ms))
    }

    fn schedule_drain(&mut self, now_ms: u64) -> Option<Duration> {
        if self.pending_downlinks.is_empty() || self.drain_scheduled {
            return None;
        }
        let oldest = self.downlink_send_times.iter().min().copied().unwrap_or(now_ms);
        let wait = (oldest + WINDOW_MS).saturating_sub(now_ms).max(MIN_DRAIN_MS);
        self.drain_scheduled = true;
        Some(Duration::from_millis(wait))
    }

    /// The armed drain timer fired.
    pub fn drain_timer_fired(&mut self) {
        self.drain_scheduled = false;
    }
}

/// A token bucket on Schnorr checks, so a flood of junk cannot hog the
/// receive path (iOS `signatureVerificationAttemptsPerMinute`, 720).
#[derive(Debug, Clone)]
pub struct VerifyBudget {
    per_minute: f64,
    tokens: f64,
    last_refill_ms: Option<u64>,
}

impl VerifyBudget {
    pub fn new(per_minute: u32) -> Self {
        let per_minute = f64::from(per_minute);
        Self { per_minute, tokens: per_minute, last_refill_ms: None }
    }

    pub fn take(&mut self, now_ms: u64) -> bool {
        if let Some(last) = self.last_refill_ms {
            let refill = now_ms.saturating_sub(last) as f64 * self.per_minute / WINDOW_MS as f64;
            self.tokens = (self.tokens + refill).min(self.per_minute);
        }
        self.last_refill_ms = Some(now_ms);
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
