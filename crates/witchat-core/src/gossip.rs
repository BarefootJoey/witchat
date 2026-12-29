//! Gossip sync (iOS `GossipSyncManager`) for announces, `#mesh`, group
//! messages and prekey bundles. We keep the latest announce per peer, recent
//! public and group messages and the latest verified bundle per owner; a REQUEST_SYNC carries a GCS
//! filter of what we hold so a phone sends only what we lack, and we answer
//! a phone's filter the same way. Requests are one hop (TTL 0), so only
//! direct neighbors are asked. Bundles have their own, slower round, and
//! broadcast fragments a 30 s round plus targeted asks for stalled streams.

use crate::gossip_ring::PacketRing;
use crate::public_message::PUBLIC_MESSAGE_MAX_AGE_MS;
use crate::router::{Ingest, MeshRouter};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};
use witchat_crypto::{sign_packet, verify_packet_with};
use witchat_protocol::gcs::{self, Membership};
use witchat_protocol::request_sync::{sync_bit, PUBLIC_MESSAGES};
use witchat_protocol::{MessageType, Packet, PeerId, PrekeyBundle, RequestSync};

/// iOS `syncSeenCapacity`.
const MESSAGE_CAP: usize = 1000;
/// iOS `messageByteBudget`. One packet larger than this is refused, so it
/// cannot evict the rest of the store trying to fit.
const MESSAGE_BYTE_BUDGET: usize = 8 * 1024 * 1024;
/// iOS `groupMessageCapacity` and `groupMessageByteBudget`.
const GROUP_MESSAGE_CAP: usize = 200;
const GROUP_MESSAGE_BYTE_BUDGET: usize = 4 * 1024 * 1024;
/// iOS `syncMaxMessageAgeSeconds`: announces, fragments, and file transfers.
const MAX_AGE_MS: u64 = 900_000;
/// iOS `stalePeerTimeoutSeconds`: older announces are not offered.
const ANNOUNCE_FRESH_MS: u64 = 60_000;
/// iOS `bleMaxTimestampSkewMs`-style bound on future-dated packets.
const MAX_FUTURE_MS: u64 = 120_000;
const GCS_MAX_BYTES: usize = 400;
const GCS_FPR: f64 = 0.01;
const ASK_EVERY: Duration = Duration::from_secs(15);
/// iOS `responseRateLimitMaxResponses` per `responseRateLimitWindowSeconds`.
const ANSWERS_PER_WINDOW: usize = 8;
const ANSWER_WINDOW: Duration = Duration::from_secs(30);
/// iOS `syncPrekeyBundleCapacity`, `…MaxAgeSeconds`, `…IntervalSeconds`.
const BUNDLE_CAP: usize = 200;
const BUNDLE_MAX_AGE_MS: u64 = 24 * 60 * 60 * 1000;
const ASK_BUNDLES_EVERY: Duration = Duration::from_secs(60);
/// iOS `fragmentCapacity`, `maxFragmentBytes`, `fragmentSyncIntervalSeconds`.
const FRAGMENT_CAP: usize = 600;
const FRAGMENT_BYTES: usize = 1024 * 1024;
const ASK_FRAGMENTS_EVERY: Duration = Duration::from_secs(30);
/// iOS BLE cleanup: a broadcast reassembly quiet this long is asked for
/// again, no more often than the retry; the assembler drops it at the lifetime.
const FRAGMENT_STALL: Duration = Duration::from_secs(5);
const FRAGMENT_RETRY: Duration = Duration::from_secs(10);
pub(crate) const FRAGMENT_LIFETIME: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(crate) struct Gossip {
    announces: HashMap<String, Packet>,
    messages: PacketRing<MESSAGE_CAP, MESSAGE_BYTE_BUDGET>,
    /// Sealed `0x25` broadcasts: opaque to us, carried like public chat so
    /// members who were away backfill them (iOS `groupMessages`).
    group_messages: PacketRing<GROUP_MESSAGE_CAP, GROUP_MESSAGE_BYTE_BUDGET>,
    /// Public messages changed since the archive was last taken.
    messages_dirty: bool,
    /// Keyed by the owner's Noise key, not the packet sender, so one bundle
    /// resent under many sender ids takes one slot.
    bundles: HashMap<[u8; 32], Packet>,
    /// Broadcast fragments, so a neighbor that missed one piece of a big
    /// public packet can complete it.
    fragments: PacketRing<FRAGMENT_CAP, FRAGMENT_BYTES>,
    asked: HashMap<String, Instant>,
    asked_bundles: HashMap<String, Instant>,
    asked_fragments: HashMap<String, Instant>,
    pub(crate) asked_boards: HashMap<String, Instant>,
    answered: HashMap<String, VecDeque<Instant>>,
}

/// Counters for the debug tab and the health log line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncStats {
    pub asked: u64,
    pub answered: u64,
    pub sent: u64,
    pub rate_limited: u64,
    pub held_announces: usize,
    pub held_messages: usize,
    pub held_group_messages: usize,
    pub held_bundles: usize,
    pub held_fragments: usize,
    pub held_boards: usize,
}

impl Gossip {
    fn fresh(packet: &Packet, now_ms: u64, max_age: u64) -> bool {
        if packet.timestamp > now_ms + MAX_FUTURE_MS {
            return false;
        }
        now_ms < max_age || packet.timestamp >= now_ms - max_age
    }

    pub(crate) fn broadcast(packet: &Packet) -> bool {
        packet.recipient_id.is_none_or(|r| r == [0xff; 8])
    }

    pub(crate) fn seen(&mut self, packet: &Packet, now_ms: u64) {
        if !Self::broadcast(packet) {
            return;
        }
        match MessageType::from_u8(packet.type_id) {
            Some(MessageType::Announce) if Self::fresh(packet, now_ms, MAX_AGE_MS) => {
                let key = witchat_protocol::hexutil::encode(&packet.sender_id);
                let newer = self.announces.get(&key).is_none_or(|old| old.timestamp <= packet.timestamp);
                if newer {
                    self.announces.insert(key, clean(packet));
                }
            }
            Some(MessageType::Message) if Self::fresh(packet, now_ms, PUBLIC_MESSAGE_MAX_AGE_MS) => {
                self.messages_dirty |= self.messages.insert(clean(packet));
            }
            // iOS `isPacketFresh`: group messages share the whole-message
            // window. Memory only (upstream #2320), so no archive write.
            Some(MessageType::GroupMessage) if Self::fresh(packet, now_ms, PUBLIC_MESSAGE_MAX_AGE_MS) => {
                self.group_messages.insert(clean(packet));
            }
            Some(MessageType::PrekeyBundle) if Self::fresh(packet, now_ms, BUNDLE_MAX_AGE_MS) => {
                let Some(bundle) = PrekeyBundle::decode(&packet.payload) else { return };
                let owner = bundle.noise_static;
                match self.bundles.get(&owner) {
                    Some(old) if old.timestamp >= packet.timestamp => {}
                    None if self.bundles.len() >= BUNDLE_CAP => {}
                    _ => {
                        self.bundles.insert(owner, clean(packet));
                    }
                }
            }
            // iOS (upstream #2440): only a piece of a type sync serves, read
            // from the fragment header, so we never offer one a phone drops.
            Some(MessageType::Fragment)
                if Self::fresh(packet, now_ms, MAX_AGE_MS) && crate::sync_asks::carries_served_type(packet) =>
            {
                self.fragments.insert(clean(packet));
            }
            _ => {}
        }
    }

    /// Put a saved archive back. Newest packets are kept first, within the
    /// public caps (iOS `restoreArchivedMessages`). Anything that is not a
    /// fresh public message is left out, group messages included, which an
    /// older build archived (upstream #2320); the caller rewrites the file
    /// when this returns true, so they leave the disk at once.
    pub(crate) fn restore_public(&mut self, packets: Vec<Packet>, now_ms: u64) -> bool {
        let incoming = packets.len();
        let mut kept = Vec::new();
        let (mut count, mut bytes) = (0usize, 0usize);
        for packet in packets.into_iter().rev() {
            if MessageType::from_u8(packet.type_id) != Some(MessageType::Message)
                || !Self::fresh(&packet, now_ms, PUBLIC_MESSAGE_MAX_AGE_MS)
            {
                continue;
            }
            let n = packet.retained_payload_bytes();
            if count >= MESSAGE_CAP || bytes + n > MESSAGE_BYTE_BUDGET {
                continue;
            }
            count += 1;
            bytes += n;
            kept.push(packet);
        }
        let kept_n = kept.len();
        for packet in kept.into_iter().rev() {
            self.seen(&packet, now_ms);
        }
        let dropped = kept_n != incoming;
        self.messages_dirty = dropped;
        dropped
    }

    /// Encoded public messages, oldest first, once something has changed.
    /// Group messages stay in memory (upstream #2320): their envelopes name
    /// the group, and pins and check-ins inside carry exact coordinates.
    pub(crate) fn take_public_archive(&mut self) -> Option<Vec<Vec<u8>>> {
        if !self.messages_dirty {
            return None;
        }
        self.messages_dirty = false;
        let mut held: Vec<&Packet> = self.messages.packets().collect();
        held.sort_by_key(|p| p.timestamp);
        Some(held.into_iter().filter_map(|packet| packet.encode(false)).collect())
    }

    pub(crate) fn mark_public_dirty(&mut self) {
        self.messages_dirty = true;
    }

    /// Drop the carried public messages these senders signed (iOS
    /// `removePublicMessages(from:)`). True when any went.
    pub(crate) fn remove_public_from(&mut self, senders: &HashSet<[u8; 8]>) -> bool {
        let gone = self.messages.retain(|p| !senders.contains(&p.sender_id));
        self.messages_dirty |= gone;
        gone
    }

    pub(crate) fn forget_peer(&mut self, sender: &[u8; 8]) {
        self.announces.remove(&witchat_protocol::hexutil::encode(sender));
    }

    fn prune(&mut self, now_ms: u64) {
        self.announces.retain(|_, p| Gossip::fresh(p, now_ms, MAX_AGE_MS));
        let whole = |p: &Packet| Gossip::fresh(p, now_ms, PUBLIC_MESSAGE_MAX_AGE_MS);
        self.messages_dirty |= self.messages.retain(whole);
        self.group_messages.retain(whole);
        self.bundles.retain(|_, p| Gossip::fresh(p, now_ms, BUNDLE_MAX_AGE_MS));
        self.fragments.retain(|p| Gossip::fresh(p, now_ms, MAX_AGE_MS));
    }

    /// Newest first, as the filter trims from the tail.
    fn candidates(&self, now_ms: u64) -> Vec<&Packet> {
        let mut all: Vec<&Packet> = self
            .announces
            .values()
            .filter(|p| Gossip::fresh(p, now_ms, ANNOUNCE_FRESH_MS))
            .chain(self.messages.packets())
            .chain(self.group_messages.packets())
            .collect();
        all.sort_by_key(|p| std::cmp::Reverse(p.timestamp));
        all
    }

    pub(crate) fn ask(&mut self, now_ms: u64) -> RequestSync {
        self.prune(now_ms);
        request(&self.candidates(now_ms), core_types(), true)
    }

    /// The prekey-bundle round: what we hold, no time cursor.
    pub(crate) fn ask_bundles(&mut self, now_ms: u64) -> RequestSync {
        self.prune(now_ms);
        let mut held: Vec<&Packet> = self.bundles.values().collect();
        held.sort_by_key(|p| std::cmp::Reverse(p.timestamp));
        request(&held, bundle_types(), false)
    }

    /// The fragment round; `ids` narrows it to stalled streams.
    pub(crate) fn ask_fragments(&mut self, now_ms: u64, ids: Option<Vec<[u8; 8]>>) -> RequestSync {
        self.prune(now_ms);
        let mut held: Vec<&Packet> = self.fragments.packets().collect();
        held.sort_by_key(|p| std::cmp::Reverse(p.timestamp));
        RequestSync { fragment_ids: ids, ..request(&held, fragment_types(), true) }
    }

    fn may_answer(&mut self, peer: &str, now: Instant) -> bool {
        let times = self.answered.entry(peer.to_string()).or_default();
        while times.front().is_some_and(|t| now.duration_since(*t) > ANSWER_WINDOW) {
            times.pop_front();
        }
        if times.len() >= ANSWERS_PER_WINDOW {
            return false;
        }
        times.push_back(now);
        true
    }

    /// Packets the requester lacks, ready to send (TTL 0, marked as a sync
    /// reply). Packets are otherwise unchanged: the signature covers them.
    pub(crate) fn answer(&mut self, req: &RequestSync, now_ms: u64) -> Vec<Packet> {
        self.prune(now_ms);
        let have = Membership::new(req.p, req.m, &req.data);
        let mut out = Vec::new();
        if req.wants(MessageType::Announce) {
            out.extend(
                self.announces
                    .values()
                    .filter(|p| Gossip::fresh(p, now_ms, ANNOUNCE_FRESH_MS) && !have.might_contain(&gcs::packet_id(p)))
                    .cloned(),
            );
        }
        let unseen =
            |(id, p): &&([u8; 16], Packet)| req.since.is_none_or(|s| p.timestamp >= s) && !have.might_contain(id);
        if req.wants(MessageType::Message) {
            out.extend(self.messages.iter().filter(unseen).map(|(_, p)| p.clone()));
        }
        if req.wants(MessageType::GroupMessage) {
            out.extend(self.group_messages.iter().filter(unseen).map(|(_, p)| p.clone()));
        }
        if req.wants(MessageType::PrekeyBundle) {
            out.extend(self.bundles.values().filter(|p| !have.might_contain(&gcs::packet_id(p))).cloned());
        }
        if req.wants(MessageType::Fragment) {
            let wanted = |p: &Packet| match &req.fragment_ids {
                Some(ids) => p.payload.get(..8).is_some_and(|stream| ids.iter().any(|id| id[..] == *stream)),
                None => req.since.is_none_or(|s| p.timestamp >= s),
            };
            out.extend(
                self.fragments.iter().filter(|(id, p)| wanted(p) && !have.might_contain(id)).map(|(_, p)| p.clone()),
            );
        }
        for packet in &mut out {
            packet.ttl = 0;
            packet.is_rsr = true;
        }
        out
    }
}

/// A request whose filter holds as many of `newest_first` as fit; with
/// `cursor`, `since` tells the peer to skip anything older than what fit.
fn request(newest_first: &[&Packet], types: u64, cursor: bool) -> RequestSync {
    let cap = gcs::estimate_max_elements(GCS_MAX_BYTES, gcs::derive_p(GCS_FPR));
    let included: Vec<&Packet> = newest_first.iter().take(cap).copied().collect();
    let ids: Vec<[u8; 16]> = included.iter().map(|p| gcs::packet_id(p)).collect();
    let filter = gcs::build(&ids, GCS_MAX_BYTES, GCS_FPR);
    let since = (cursor && filter.included > 0 && filter.included < newest_first.len())
        .then(|| included[filter.included - 1].timestamp);
    RequestSync { p: filter.p, m: filter.m, data: filter.data, types: Some(types), since, fragment_ids: None }
}

/// The board round (iOS: own schedule and capacity): every live post and
/// tombstone we hold, no time cursor.
pub(crate) fn ask_boards(mut held: Vec<&Packet>) -> RequestSync {
    held.sort_by_key(|p| std::cmp::Reverse(p.timestamp));
    held.truncate(crate::board::BOARD_SYNC_CAP);
    request(&held, sync_bit(MessageType::BoardPost).map_or(0, |bit| 1 << bit), false)
}

/// iOS: group messages ride the public-message round; a client that does
/// not know bit 10 ignores it and answers with what it knows.
pub(crate) fn core_types() -> u64 {
    PUBLIC_MESSAGES | sync_bit(MessageType::GroupMessage).map_or(0, |bit| 1 << bit)
}

fn bundle_types() -> u64 {
    sync_bit(MessageType::PrekeyBundle).map_or(0, |bit| 1 << bit)
}

fn fragment_types() -> u64 {
    sync_bit(MessageType::Fragment).map_or(0, |bit| 1 << bit)
}

/// True, and `peer` stamped as asked at `now`, when it was last asked at
/// least `every` ago (or never): one ask per round per neighbor.
pub(crate) fn due(asked: &mut HashMap<String, Instant>, peer: &str, now: Instant, every: Duration) -> bool {
    if asked.get(peer).is_some_and(|last| now.duration_since(*last) < every) {
        return false;
    }
    asked.insert(peer.to_string(), now);
    true
}

/// As stored: no relay state.
fn clean(packet: &Packet) -> Packet {
    let mut p = packet.clone();
    p.is_rsr = false;
    p
}

#[path = "gossip_sync.rs"]
mod sync;

#[cfg(test)]
#[path = "gossip_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "gossip_bounds_tests.rs"]
mod bounds_tests;
