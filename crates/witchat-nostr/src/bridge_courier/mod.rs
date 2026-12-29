//! Courier mail over the bridge, as iOS `BridgeCourierService`: sealed
//! courier envelopes parked on the DM relays as kind-1401 drops under the
//! recipient's day-rotating tag, so delivery no longer waits for a courier
//! to walk past. Three duties, all on the bridge switch:
//!
//! - Sender: a DM sealed for an out-of-reach peer is also published as a
//!   drop (queued while relays are down), signed by a fresh throwaway key
//!   each time: the envelope authenticates its sender inside the Noise seal,
//!   and a steady publisher key would show relays our courier traffic.
//! - Recipient: subscribes for its own candidate tags (adjacent UTC days)
//!   and opens matching drops.
//! - Watcher: also watches the tags of verified local peers and hands their
//!   drops over as directed courier packets, so mesh-only people are served.
//!
//! A drop shows relays only that someone is writing to some 16-byte tag
//! that rotates daily; only someone who knows the recipient's Noise key can
//! compute it. Duplicates (drop, physical courier, direct link) are dropped
//! downstream by message id.
//!
//! Pure policy: the caller passes the clock, relay state, and the sealing,
//! opening and delivery steps, and carries out the returned [`Action`]s.

mod drop;

pub use drop::{drop_event, drop_filter, sender_drop_key, ExpiringIds, DROP_KIND};

use nostr_sdk::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use witchat_protocol::courier::{candidate_tags, CourierEnvelope, MAX_LIFETIME_MS};
use witchat_protocol::hexutil;

/// iOS `BridgeCourierService.Limits`.
pub const MAX_PENDING_DROPS: usize = 20;
pub const HELD_PUBLISH_COOLDOWN_MS: u64 = 30 * 60 * 1000;
pub const MAX_WATCHED_PEERS: usize = 16;
pub const REFRESH_EVERY_MS: u64 = 30 * 60 * 1000;
pub const ANNOUNCE_DEBOUNCE_MS: u64 = 60_000;
/// 16 KiB of ciphertext plus TLV slack, for drops we fetch. Our own never
/// reach it: an envelope over 16 KiB of ciphertext does not encode.
pub const MAX_DROP_ENVELOPE_BYTES: usize = 20 * 1024;
pub const MAX_TRACKED_IDS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Publish to the DM relays; report the outcome with [`BridgeCourier::published`].
    Publish {
        event: Box<Event>,
        ticket: Ticket,
    },
    /// Open the drop subscription for these tags (hex, sorted).
    Subscribe(Vec<String>),
    Unsubscribe,
    /// A relay took our DM's drop: it is carried.
    Carried {
        message_id: String,
        forward_secret: bool,
    },
    /// A relay took a drop of mail we carry (by ciphertext): start its cooldown.
    HeldPublished(Vec<u8>),
}

/// One publish attempt. A stale ticket (wiped, or superseded) does nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    op: u64,
    kind: TicketKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TicketKind {
    Sent(String),
    Held(Vec<u8>),
}

/// What survives a restart: relays hold drops for a day and the outbox
/// keeps re-depositing, so without it every relaunch would publish the
/// same DM again and re-deliver the whole backlog.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub published: HashMap<String, u64>,
    pub seen: HashMap<String, u64>,
}

struct Active {
    op: u64,
    message_id: String,
    forward_secret: bool,
}

struct Pending {
    envelope: CourierEnvelope,
    key: String,
    op: u64,
}

pub struct BridgeCourier {
    enabled: bool,
    my_tags: HashSet<String>,
    watched: Vec<(String, HashSet<String>)>,
    pending: VecDeque<Pending>,
    /// Sender keys a relay accepted.
    published: ExpiringIds,
    /// Drop event ids opened or handed over.
    seen: ExpiringIds,
    /// Envelopes too big to ever publish; this run only.
    rejected: ExpiringIds,
    active: HashMap<String, Active>,
    held: HashMap<Vec<u8>, u64>,
    next_op: u64,
    subscribed: Option<BTreeSet<String>>,
    next_refresh_ms: u64,
    last_announce_refresh_ms: Option<u64>,
    announce_pending: bool,
    dirty: bool,
}

impl Default for BridgeCourier {
    fn default() -> Self {
        Self::restore(Snapshot::default(), 0)
    }
}

impl BridgeCourier {
    pub fn restore(saved: Snapshot, now_ms: u64) -> Self {
        let ids = |entries| ExpiringIds::restored(MAX_TRACKED_IDS, MAX_LIFETIME_MS, entries, now_ms);
        Self {
            enabled: false,
            my_tags: HashSet::new(),
            watched: Vec::new(),
            pending: VecDeque::new(),
            published: ids(saved.published),
            seen: ids(saved.seen),
            rejected: ExpiringIds::new(MAX_TRACKED_IDS, MAX_LIFETIME_MS),
            active: HashMap::new(),
            held: HashMap::new(),
            next_op: 0,
            subscribed: None,
            next_refresh_ms: 0,
            last_announce_refresh_ms: None,
            announce_pending: false,
            dirty: false,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Follow the bridge switch; [`Self::refresh`] next applies it.
    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot { published: self.published.entries().clone(), seen: self.seen.entries().clone() }
    }

    /// True once after the saved record changed.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Panic wipe: queued drops and both records forgotten. The switch and
    /// the subscription stay as they are; the caller turns them off.
    pub fn wipe(&mut self) {
        self.cancel();
        self.published = ExpiringIds::new(MAX_TRACKED_IDS, MAX_LIFETIME_MS);
        self.seen = ExpiringIds::new(MAX_TRACKED_IDS, MAX_LIFETIME_MS);
        self.rejected = ExpiringIds::new(MAX_TRACKED_IDS, MAX_LIFETIME_MS);
        self.dirty = true;
    }

    /// Recompute the watched tags and (re)open the subscription. Call on
    /// the switch, on relay changes, and when [`Self::take_refresh_due`]
    /// says (tags rotate daily). Then offer held mail with [`Self::publish_held`].
    pub fn refresh(
        &mut self,
        now_ms: u64,
        relays_up: bool,
        mine: Option<&[u8; 32]>,
        peers: &[(String, [u8; 32])],
    ) -> Vec<Action> {
        let mut actions = Vec::new();
        if !self.enabled {
            self.cancel();
            self.close(&mut actions);
            return actions;
        }
        self.next_refresh_ms = now_ms + REFRESH_EVERY_MS;
        if !relays_up {
            self.close(&mut actions);
            return actions;
        }
        let tags_of = |key: &[u8; 32]| candidate_tags(key, now_ms).iter().map(|t| hexutil::encode(t)).collect();
        self.my_tags = mine.map(tags_of).unwrap_or_default();
        self.watched = peers.iter().take(MAX_WATCHED_PEERS).map(|(peer, key)| (peer.clone(), tags_of(key))).collect();
        let all: BTreeSet<String> =
            self.my_tags.iter().chain(self.watched.iter().flat_map(|(_, tags)| tags)).cloned().collect();
        if all.is_empty() {
            self.close(&mut actions);
            return actions;
        }
        // Announces trigger refreshes; an unchanged set keeps its subscription.
        if self.subscribed.as_ref() != Some(&all) {
            actions.push(Action::Subscribe(all.iter().cloned().collect()));
            self.subscribed = Some(all);
        }
        actions.extend(self.flush_pending(now_ms, relays_up));
        actions
    }

    /// A verified announce: refresh now, or once the debounce window ends,
    /// so a newly verified peer is watched promptly without storms.
    pub fn verified_announce(&mut self, now_ms: u64) -> bool {
        if !self.enabled {
            return false;
        }
        if self.announce_window_open(now_ms) {
            self.last_announce_refresh_ms = Some(now_ms);
            self.announce_pending = false;
            return true;
        }
        self.announce_pending = true;
        false
    }

    /// True when the periodic refresh or a trailing announce refresh is due.
    pub fn take_refresh_due(&mut self, now_ms: u64) -> bool {
        if !self.enabled {
            return false;
        }
        if self.announce_pending && self.announce_window_open(now_ms) {
            self.last_announce_refresh_ms = Some(now_ms);
            self.announce_pending = false;
            return true;
        }
        now_ms >= self.next_refresh_ms
    }

    fn announce_window_open(&self, now_ms: u64) -> bool {
        self.last_announce_refresh_ms.is_none_or(|t| now_ms.saturating_sub(t) >= ANNOUNCE_DEBOUNCE_MS)
    }

    /// Park a sealed copy of our DM to an out-of-reach peer. Once per
    /// recipient and message; `seal` runs only when a drop is wanted.
    pub fn deposit(
        &mut self,
        message_id: &str,
        recipient_key: &[u8; 32],
        now_ms: u64,
        relays_up: bool,
        seal: impl FnOnce() -> Option<CourierEnvelope>,
    ) -> Vec<Action> {
        if !self.enabled {
            return Vec::new();
        }
        let key = sender_drop_key(message_id, recipient_key);
        if self.published.contains(&key, now_ms)
            || self.active.contains_key(&key)
            || self.rejected.contains(&key, now_ms)
        {
            return Vec::new();
        }
        let Some(envelope) = seal() else { return Vec::new() };
        // Size depends on the content, not the sealing: it fails every time.
        if envelope.encode().is_none() {
            self.rejected.insert(&key, now_ms);
            return Vec::new();
        }
        let op = self.op();
        let forward_secret = envelope.prekey_id.is_some();
        self.active.insert(key.clone(), Active { op, message_id: message_id.to_string(), forward_secret });
        self.publish(envelope, Some(key), op, now_ms, relays_up)
    }

    /// Publish mail we carry for others, one attempt in flight each. The
    /// caller passes only envelopes past their cooldown, with one copy.
    pub fn publish_held(&mut self, held: Vec<CourierEnvelope>, now_ms: u64, relays_up: bool) -> Vec<Action> {
        // Down relays need no check here: `publish` leaves held mail in the store.
        if !self.enabled {
            return Vec::new();
        }
        let mut actions = Vec::new();
        for envelope in held {
            if self.held.contains_key(&envelope.ciphertext) {
                continue;
            }
            let op = self.op();
            self.held.insert(envelope.ciphertext.clone(), op);
            actions.extend(self.publish(envelope, None, op, now_ms, relays_up));
        }
        actions
    }

    /// Drops queued while relays were down.
    pub fn flush_pending(&mut self, now_ms: u64, relays_up: bool) -> Vec<Action> {
        // With relays down each drop simply queues again, in order.
        if !self.enabled {
            return Vec::new();
        }
        let queued: Vec<Pending> = self.pending.drain(..).collect();
        queued.into_iter().flat_map(|p| self.publish(p.envelope, Some(p.key), p.op, now_ms, relays_up)).collect()
    }

    /// A relay's answer: `accepted` only on an explicit NIP-01 `OK`.
    pub fn published(&mut self, ticket: Ticket, accepted: bool, now_ms: u64) -> Vec<Action> {
        match ticket.kind {
            TicketKind::Sent(key) => self.finish_sent(&key, ticket.op, accepted, now_ms).into_iter().collect(),
            TicketKind::Held(ciphertext) => {
                if self.held.get(&ciphertext) != Some(&ticket.op) {
                    return Vec::new();
                }
                self.held.remove(&ciphertext);
                if accepted {
                    vec![Action::HeldPublished(ciphertext)]
                } else {
                    Vec::new()
                }
            }
        }
    }

    /// A drop from the subscription. `open` takes one for us: true when it
    /// was delivered, a duplicate, or refused after decryption (false keeps
    /// it retryable). `deliver` hands one to a watched local peer: true only
    /// when a live link took it.
    pub fn on_drop(
        &mut self,
        event: &Event,
        now_ms: u64,
        open: impl FnOnce(&CourierEnvelope) -> bool,
        deliver: impl FnOnce(&CourierEnvelope, &str) -> bool,
    ) {
        let id = event.id.to_hex();
        if !self.enabled || self.seen.contains(&id, now_ms) {
            return;
        }
        let Some((envelope, tag)) = drop::envelope_of(event, MAX_DROP_ENVELOPE_BYTES, now_ms) else { return };
        let consumed = if self.my_tags.contains(&tag) {
            open(&envelope)
        } else if let Some((peer, _)) = self.watched.iter().find(|(_, tags)| tags.contains(&tag)) {
            deliver(&envelope, peer)
        } else {
            false
        };
        if consumed {
            self.seen.insert(&id, now_ms);
            self.dirty = true;
        }
    }

    fn publish(
        &mut self,
        envelope: CourierEnvelope,
        key: Option<String>,
        op: u64,
        now_ms: u64,
        relays_up: bool,
    ) -> Vec<Action> {
        let kind = match &key {
            Some(key) => TicketKind::Sent(key.clone()),
            None => TicketKind::Held(envelope.ciphertext.clone()),
        };
        let ticket = Ticket { op, kind };
        let Some(encoded) = envelope.encode().filter(|_| !envelope.is_expired(now_ms)) else {
            return self.published(ticket, false, now_ms);
        };
        if !relays_up {
            // Held mail stays in the store; the next connected refresh offers it.
            let Some(key) = key else { return self.published(ticket, false, now_ms) };
            self.pending.push_back(Pending { envelope, key, op });
            while self.pending.len() > MAX_PENDING_DROPS {
                if let Some(evicted) = self.pending.pop_front() {
                    self.finish_sent(&evicted.key, evicted.op, false, now_ms);
                }
            }
            return Vec::new();
        }
        match drop_event(&Keys::generate(), &encoded, &envelope) {
            Ok(event) => vec![Action::Publish { event: Box::new(event), ticket }],
            Err(err) => {
                tracing::warn!(%err, "bridge courier: could not compose a drop");
                self.published(ticket, false, now_ms)
            }
        }
    }

    fn finish_sent(&mut self, key: &str, op: u64, accepted: bool, now_ms: u64) -> Option<Action> {
        // Missing or another op: duplicated, wiped, or an older attempt.
        if self.active.get(key).is_none_or(|a| a.op != op) {
            return None;
        }
        let active = self.active.remove(key)?;
        if !accepted {
            return None;
        }
        self.published.insert(key, now_ms);
        self.dirty = true;
        Some(Action::Carried { message_id: active.message_id, forward_secret: active.forward_secret })
    }

    fn cancel(&mut self) {
        self.pending.clear();
        self.active.clear();
        self.held.clear();
    }

    fn close(&mut self, actions: &mut Vec<Action>) {
        if self.subscribed.take().is_some() {
            actions.push(Action::Unsubscribe);
        }
    }

    fn op(&mut self) -> u64 {
        self.next_op += 1;
        self.next_op
    }
}

#[cfg(test)]
mod tests;
