//! The mesh bridge, as iOS `BridgeService`: an opt-in stitcher of separate
//! Bluetooth islands in one place. While on, our public `#mesh` lines are
//! also signed with a per-cell identity as rendezvous events (kind 20000,
//! tagged `r` with our neighborhood cell) and published to that cell's
//! relays: directly with a relay up, or handed to a bridge peer on the mesh
//! (`ToBridge`) without one. Rendezvous lines from other islands show in
//! `#mesh`, and a bridge with internet rebroadcasts them (`FromBridge`) for
//! mesh-only peers. Receiving `FromBridge` over the radio needs no switch.
//!
//! Consent: only events their author signed for the bridge cross it, and
//! "nearby only" skips the copy.
//!
//! Loop rules (iOS):
//! 1. An event learned from a `FromBridge` broadcast is never published or
//!    rebroadcast.
//! 2. An event we published (ours or a deposit) is never rebroadcast.
//! 3. A relay event is rebroadcast at most once, and never when the island
//!    already holds its radio copy.
//!
//! Rows are keyed by the signed event id. The `m` tag's radio id is public
//! and only a hint: it may skip a duplicate row, and an authenticated radio
//! copy arriving later replaces every row that claimed it, so a forged hint
//! can merge a duplicate but never hide the genuine line.
//!
//! Pure policy: methods take a [`Context`] and return [`Action`]s.

mod link;
mod people;
mod rendezvous;

pub use link::Rendezvous;
pub use people::Participant;
pub use rendezvous::{filter, mesh_message_id, message_event, presence_event, BridgedMessage, MAX_CONTENT_BYTES};

use crate::gateway::{BoundedIdSet, Config, RelayEngine, VerifyBudget, VERIFICATIONS_PER_MINUTE};
use nostr_sdk::prelude::*;
use people::{InboundLimit, People};
use rendezvous::{classify, Incoming};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;
use witchat_protocol::{CarrierDirection, NostrCarrier};

/// iOS `BridgeService.Limits`.
pub const LIMITS: Config = Config {
    max_queued_uplinks: 20,
    max_queued_uplinks_per_depositor: 5,
    uplink_events_per_minute_per_depositor: 10,
    downlink_events_per_minute: 20,
    max_pending_downlinks: 30,
    max_event_age_secs: 15 * 60,
    max_tracked_event_ids: 512,
};
/// Neighborhood cells, about 1.2 km.
pub const CELL_PRECISION: usize = 6;
const PRESENCE_EVERY_MS: u64 = 4 * 60_000;
/// Several triggers can coincide; same-second heartbeats are identical anyway.
const PRESENCE_THROTTLE_MS: u64 = 30_000;
/// iOS keeps a radio alias while its row can still be on screen
/// (`meshTimelineCap`); without row liveness here, the oldest goes first.
const MAX_RADIO_ALIASES: usize = 1337;
/// Own cell plus the 8 around it, with room for a move.
const MAX_CACHED_KEYS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Publish this event to the relays for `cell`.
    Publish {
        event: Box<Event>,
        cell: String,
    },
    /// Send this encoded `ToBridge` carrier to `peer`, signed and directed.
    Deposit {
        peer: String,
        payload: Vec<u8>,
    },
    /// Broadcast this encoded `FromBridge` carrier on the mesh.
    Broadcast(Vec<u8>),
    /// Show this line in `#mesh`, marked bridged.
    Show(BridgedMessage),
    /// Take the bridged row with this event id out of `#mesh`: its
    /// authenticated radio copy arrived.
    Unshow(String),
    /// Open the rendezvous subscription for these cells (ours first).
    Subscribe(Vec<String>),
    Unsubscribe,
    /// Advertise this cell and the bridge bit in announces, or neither.
    Advertise(Option<String>),
    /// Call [`Bridge::drain_timer_fired`] after this long.
    DrainAfter(Duration),
}

/// What the app knows when the bridge acts.
#[derive(Debug, Clone, Copy, Default)]
pub struct Context<'a> {
    pub now_ms: u64,
    pub relays_up: bool,
    /// Our located cell, if any (truncated to [`CELL_PRECISION`]).
    pub location: Option<&'a str>,
    /// The cell a reachable bridge peer advertises.
    pub advertised: Option<&'a str>,
}

pub struct Bridge {
    enabled: bool,
    /// Per session: keep our lines on the radio, no bridged copy.
    pub nearby_only: bool,
    seed: [u8; 32],
    active_cell: Option<String>,
    subscribed: HashSet<String>,
    engine: RelayEngine,
    /// Signed events accepted, apart from the loop caches.
    received: BoundedIdSet,
    /// Authenticated radio ids seen this session.
    radio_seen: BoundedIdSet,
    /// Shown event id and the radio id its hint claims.
    aliases: VecDeque<(String, String)>,
    verify: VerifyBudget,
    inbound: InboundLimit,
    people: People,
    last_presence_ms: Option<u64>,
    next_heartbeat_ms: u64,
    keys: HashMap<String, Keys>,
}

impl Bridge {
    /// `seed`: the location-channel seed; the bridge derives `bridge|<cell>`
    /// from it, unlinkable from that cell's chat identity.
    pub fn new(seed: [u8; 32]) -> Self {
        let ids = || BoundedIdSet::new(LIMITS.max_tracked_event_ids);
        Self {
            enabled: false,
            nearby_only: false,
            seed,
            active_cell: None,
            subscribed: HashSet::new(),
            engine: RelayEngine::new(LIMITS),
            received: ids(),
            radio_seen: ids(),
            aliases: VecDeque::new(),
            verify: VerifyBudget::new(VERIFICATIONS_PER_MINUTE),
            inbound: InboundLimit::default(),
            people: People::default(),
            last_presence_ms: None,
            next_heartbeat_ms: 0,
            keys: HashMap::new(),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn active_cell(&self) -> Option<&str> {
        self.active_cell.as_deref()
    }

    pub fn engine(&self) -> &RelayEngine {
        &self.engine
    }

    /// Panic wipe: off, everything forgotten, a fresh seed.
    pub fn reset(&mut self, seed: [u8; 32]) {
        *self = Self::new(seed);
    }

    /// The switch. Off drops queued work and the people count.
    pub fn set_enabled(&mut self, on: bool, ctx: Context) -> Vec<Action> {
        if on == self.enabled {
            return Vec::new();
        }
        self.enabled = on;
        if !on {
            self.engine.clear_queues();
            self.inbound = InboundLimit::default();
            self.people = People::default();
        }
        tracing::info!(on, "bridge: switched");
        self.refresh(ctx)
    }

    /// Recompute the cell and move the subscription with it. Idempotent:
    /// call on the switch, a location fix, and the tick.
    pub fn refresh(&mut self, ctx: Context) -> Vec<Action> {
        let cell = if self.enabled { current_cell(ctx) } else { None };
        if cell == self.active_cell {
            return Vec::new();
        }
        let mut actions = Vec::new();
        if self.active_cell.take().is_some() {
            actions.push(Action::Unsubscribe);
            self.subscribed.clear();
        }
        self.active_cell = cell.clone();
        actions.push(Action::Advertise(cell.clone()));
        let Some(cell) = cell else { return actions };
        // Islands straddling a cell edge still meet: both sides subscribe to
        // the ring, and publish to their own cell only.
        let cells = crate::notes::feed_cells(&cell);
        self.subscribed = cells.iter().cloned().collect();
        tracing::info!(%cell, "bridge: rendezvous open");
        actions.push(Action::Subscribe(cells));
        actions.extend(self.presence(ctx));
        actions
    }

    /// Every few seconds from the app: follow the cell, and every 4 minutes
    /// send a heartbeat and age out the people count.
    pub fn tick(&mut self, ctx: Context) -> Vec<Action> {
        if !self.enabled {
            return Vec::new();
        }
        let mut actions = self.refresh(ctx);
        if ctx.now_ms >= self.next_heartbeat_ms {
            self.next_heartbeat_ms = ctx.now_ms + PRESENCE_EVERY_MS;
            actions.extend(self.presence(ctx));
            self.people.prune(ctx.now_ms);
        }
        actions
    }

    /// A heartbeat, so silent people still count across the bridge.
    pub fn presence(&mut self, ctx: Context) -> Vec<Action> {
        let Some(cell) = self.active_cell.clone().filter(|_| self.enabled && ctx.relays_up) else {
            return Vec::new();
        };
        if self.last_presence_ms.is_some_and(|t| ctx.now_ms.saturating_sub(t) < PRESENCE_THROTTLE_MS) {
            return Vec::new();
        }
        self.last_presence_ms = Some(ctx.now_ms);
        let Ok(event) = presence_event(self.keys_for(&cell), &cell) else { return Vec::new() };
        self.engine.published_ids.insert(&event.id.to_hex());
        vec![Action::Publish { event: Box::new(event), cell }]
    }

    /// The bridged copy of our public line, after the radio send.
    /// `sender_hex` and `timestamp_ms` are the radio packet's, so receivers
    /// can tell the two copies are one message.
    pub fn outgoing(
        &mut self,
        content: &str,
        sender_hex: &str,
        timestamp_ms: u64,
        nickname: &str,
        bridges: &[String],
        ctx: Context,
    ) -> Vec<Action> {
        if !self.enabled || self.nearby_only || content.len() > MAX_CONTENT_BYTES {
            return Vec::new();
        }
        let Some(cell) = self.active_cell.clone().or_else(|| current_cell(ctx)) else { return Vec::new() };
        let keys = self.keys_for(&cell).clone();
        let event = match message_event(&keys, &cell, content, Some(nickname), Some((sender_hex, timestamp_ms))) {
            Ok(event) => event,
            Err(err) => {
                tracing::error!(%err, "bridge: could not sign the rendezvous copy");
                return Vec::new();
            }
        };
        let id = event.id.to_hex();
        self.engine.published_ids.insert(&id);
        if ctx.relays_up {
            return vec![Action::Publish { event: Box::new(event), cell }];
        }
        let Some(peer) = bridges.first() else { return Vec::new() };
        let Some(carrier) = NostrCarrier::new(CarrierDirection::ToBridge, &cell, event.as_json().into_bytes()) else {
            return Vec::new();
        };
        vec![Action::Deposit { peer: peer.clone(), payload: carrier.encode() }]
    }

    /// Every event the rendezvous subscription delivers. `jitter`: a random
    /// 0.2 to 1.5 s holdoff, so bridges on one island hear each other's
    /// rebroadcast and skip the duplicate.
    pub fn on_rendezvous(&mut self, event: &Event, jitter: Duration, ctx: Context) -> Vec<Action> {
        if !self.enabled {
            return Vec::new();
        }
        // Trust only the signed `r` tag, and only inside the ring.
        let Some(cell) = first_r(event).filter(|c| self.subscribed.contains(*c)).map(str::to_string) else {
            return Vec::new();
        };
        let id = event.id.to_hex();
        if self.engine.published_ids.contains(&id) {
            return Vec::new();
        }
        // Our own, backfilled after a restart wiped the cache.
        if self.is_own(event, &cell) {
            return Vec::new();
        }
        if !self.verify.take(ctx.now_ms) || event.verify().is_err() {
            return Vec::new();
        }
        if !self.received.insert(&id) || !self.inbound.allow(&event.pubkey.to_hex(), ctx.now_ms) {
            return Vec::new();
        }
        let mut actions = Vec::new();
        match classify(event, &cell, self.engine.is_fresh(event, ctx.now_ms)) {
            None => {}
            Some(Incoming::Presence) => self.people.record(&event.pubkey.to_hex(), None, ctx.now_ms),
            Some(Incoming::Message(message)) => {
                let local = message.radio_hint.as_deref().is_some_and(|h| self.radio_seen.contains(h));
                let nickname = message.nickname.clone();
                if self.show(message, &mut actions) {
                    self.people.record(&event.pubkey.to_hex(), nickname, ctx.now_ms);
                }
                // Accepted once (`received`), so never yet carried or queued.
                if !local {
                    self.engine.enqueue_pending_downlink(event.clone(), &cell);
                    if self.engine.arm_drain() {
                        actions.push(Action::DrainAfter(jitter));
                    }
                }
            }
        }
        actions
    }

    /// A public mesh line passed its signature check. The radio copy wins:
    /// bridged rows claiming it go, and so does a pending rebroadcast.
    pub fn on_radio(&mut self, radio_id: &str) -> Vec<Action> {
        if radio_id.is_empty() {
            return Vec::new();
        }
        self.radio_seen.insert(radio_id);
        let mut actions = Vec::new();
        self.aliases.retain(|(event_id, hint)| {
            let claimed = hint == radio_id;
            if claimed {
                actions.push(Action::Unshow(event_id.clone()));
            }
            !claimed
        });
        self.engine.retain_pending_downlinks(|event, cell| hint_of(event, cell).as_deref() != Some(radio_id));
        actions
    }

    /// A bridge carrier from the router: a deposit for us (`directed`) or a
    /// rebroadcast. Gateway directions are the gateway's.
    pub fn on_carrier(&mut self, payload: &[u8], from: &str, directed: bool, ctx: Context) -> Vec<Action> {
        let Some(carrier) = NostrCarrier::decode(payload) else { return Vec::new() };
        match carrier.direction {
            CarrierDirection::ToBridge if directed => self.on_deposit(&carrier, from, ctx),
            CarrierDirection::FromBridge if !directed => self.on_mesh_downlink(&carrier, ctx),
            _ => Vec::new(),
        }
    }

    fn on_deposit(&mut self, carrier: &NostrCarrier, depositor: &str, ctx: Context) -> Vec<Action> {
        if !self.enabled {
            return Vec::new();
        }
        let Some(event) = self.structurally_valid(carrier, ctx.now_ms) else {
            tracing::debug!(depositor = %short(depositor), "bridge: deposit failed validation");
            return Vec::new();
        };
        if self.engine.is_uplink_duplicate(&event.id.to_hex()) {
            return Vec::new();
        }
        if !self.engine.allow_uplink_deposit(depositor, ctx.now_ms) {
            tracing::debug!(depositor = %short(depositor), "bridge: deposit rate-limited");
            return Vec::new();
        }
        if !self.verify.take(ctx.now_ms) || event.verify().is_err() {
            tracing::debug!(depositor = %short(depositor), "bridge: deposit has a bad signature");
            return Vec::new();
        }
        // No row here: the depositor's radio line already reached us.
        if ctx.relays_up {
            return vec![self.publish(event, &carrier.geohash)];
        }
        self.engine.enqueue_uplink(depositor, &carrier.geohash, event);
        Vec::new()
    }

    /// Publish deposits held while relays were down.
    pub fn flush_queued_uplinks(&mut self, ctx: Context) -> Vec<Action> {
        // Switching off cleared the queue.
        if !ctx.relays_up {
            return Vec::new();
        }
        let queued = self.engine.take_queued_uplinks();
        queued.into_iter().map(|q| self.publish(q.event, &q.scope)).collect()
    }

    fn publish(&mut self, event: Event, cell: &str) -> Action {
        self.engine.published_ids.insert(&event.id.to_hex());
        tracing::info!(cell, "bridge: publishing a carried event");
        Action::Publish { event: Box::new(event), cell: cell.to_string() }
    }

    /// The timer from [`Action::DrainAfter`] fired. Send time rechecks:
    /// another bridge's broadcast may have landed in the holdoff (a radio
    /// copy already took its event out of the queue).
    pub fn drain_timer_fired(&mut self, ctx: Context) -> Vec<Action> {
        self.engine.drain_timer_fired();
        let (payloads, wait) =
            self.engine.drain_pending_downlinks(CarrierDirection::FromBridge, ctx.now_ms, |engine, event| {
                let id = event.id.to_hex();
                engine.mesh_broadcast_ids.contains(&id) || engine.rebroadcast_ids.contains(&id)
            });
        let mut actions: Vec<Action> = payloads.into_iter().map(Action::Broadcast).collect();
        actions.extend(wait.map(Action::DrainAfter));
        actions
    }

    /// A rebroadcast heard over the radio: shown with or without the switch,
    /// since receiving is passive. Marked only after it verifies, so a forged
    /// copy cannot poison the cache.
    fn on_mesh_downlink(&mut self, carrier: &NostrCarrier, ctx: Context) -> Vec<Action> {
        let Some(event) = self.structurally_valid(carrier, ctx.now_ms) else { return Vec::new() };
        let id = event.id.to_hex();
        if self.engine.published_ids.contains(&id) || self.is_own(&event, &carrier.geohash) {
            return Vec::new();
        }
        if !self.verify.take(ctx.now_ms) || event.verify().is_err() {
            return Vec::new();
        }
        // Loop rule 1 holds even when the relay copy got here first.
        self.engine.mesh_broadcast_ids.insert(&id);
        if !self.received.insert(&id) || !self.inbound.allow(&event.pubkey.to_hex(), ctx.now_ms) {
            return Vec::new();
        }
        let mut actions = Vec::new();
        if let Some(Incoming::Message(message)) = classify(&event, &carrier.geohash, true) {
            let nickname = message.nickname.clone();
            if self.show(message, &mut actions) {
                self.people.record(&event.pubkey.to_hex(), nickname, ctx.now_ms);
            }
        }
        actions
    }

    /// People heard across the bridge lately, newest first.
    pub fn participants(&self, now_ms: u64) -> Vec<Participant> {
        self.people.list(now_ms)
    }

    /// Callers show an event once: it passed `received`.
    fn show(&mut self, message: BridgedMessage, actions: &mut Vec<Action>) -> bool {
        if message.radio_hint.as_deref().is_some_and(|h| self.radio_seen.contains(h)) {
            return false;
        }
        if let Some(hint) = &message.radio_hint {
            self.aliases.push_back((message.id.clone(), hint.clone()));
            if self.aliases.len() > MAX_RADIO_ALIASES {
                self.aliases.pop_front();
            }
        }
        tracing::info!(id = %short(&message.id), "bridge: showing a bridged line");
        actions.push(Action::Show(message));
        true
    }

    /// Parse, cell, kind, `r` tag, content and freshness: no signature check.
    fn structurally_valid(&self, carrier: &NostrCarrier, now_ms: u64) -> Option<Event> {
        let event = Event::from_json(&carrier.event_json).ok()?;
        classify(&event, &carrier.geohash, self.engine.is_fresh(&event, now_ms))?;
        Some(event)
    }

    fn is_own(&mut self, event: &Event, cell: &str) -> bool {
        self.keys_for(cell).public_key() == event.pubkey
    }

    fn keys_for(&mut self, cell: &str) -> &Keys {
        if !self.keys.contains_key(cell) && self.keys.len() >= MAX_CACHED_KEYS {
            self.keys.clear();
        }
        let seed = self.seed;
        self.keys
            .entry(cell.to_string())
            .or_insert_with(|| crate::geo::derive_geo_keys(&seed, &format!("bridge|{cell}")))
    }
}

/// Our location first, else the island's advertised cell.
fn current_cell(ctx: Context) -> Option<String> {
    let pick = |cell: &str| cell.chars().take(CELL_PRECISION).collect::<String>();
    ctx.location
        .filter(|c| crate::geo::is_valid_geohash(c))
        .or(ctx.advertised.filter(|c| crate::geo::is_valid_geohash(c)))
        .map(pick)
}

fn first_r(event: &Event) -> Option<&str> {
    event.tags.iter().map(|t| t.as_slice()).find(|s| s.len() >= 2 && s[0] == "r").map(|s| s[1].as_str())
}

fn hint_of(event: &Event, cell: &str) -> Option<String> {
    match classify(event, cell, true)? {
        Incoming::Message(m) => m.radio_hint,
        Incoming::Presence => None,
    }
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod bounds_tests;
