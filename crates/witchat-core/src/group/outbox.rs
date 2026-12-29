//! Group messages still owed to members over Nostr (iOS `GroupOutboxStore`).
//! Each entry is a sealed `0x25` payload and the members no relay has yet
//! confirmed (NIP-01 `OK`) for it. Entries live 24 h and only for the epoch
//! they were sealed under; a member is given up after 8 failed tries while a
//! relay was up. Kept with the rest of the book in `groups.sealed`.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use witchat_protocol::group::{Fingerprint, GroupId, GroupMessageEnvelope};
use witchat_protocol::hexutil;

/// iOS `maxMessagesPerGroup`, `maxTotalMessages`, `messageTTLSeconds`, `maxSendAttempts`.
pub const PER_GROUP: usize = 100;
pub const TOTAL: usize = 400;
pub const TTL_MS: u64 = 24 * 60 * 60 * 1000;
pub const MAX_ATTEMPTS: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxEntry {
    pub group_id: GroupId,
    pub message_id: String,
    /// The sealed envelope, as broadcast on the mesh.
    pub payload: Vec<u8>,
    /// Read from the envelope.
    pub epoch: u32,
    /// Members no relay has confirmed yet.
    pub pending: BTreeSet<Fingerprint>,
    /// Broadcast while a member was in mesh range.
    pub had_mesh_delivery: bool,
    /// A relay confirmed it for at least one member.
    pub had_nostr_confirmation: bool,
    pub created_ms: u64,
    /// Failed tries per member while a relay was up.
    pub attempts: BTreeMap<Fingerprint, u32>,
}

impl OutboxEntry {
    /// `None` when `payload` is not a group envelope.
    pub fn new(
        group_id: GroupId,
        message_id: String,
        payload: Vec<u8>,
        pending: BTreeSet<Fingerprint>,
        had_mesh_delivery: bool,
        created_ms: u64,
    ) -> Option<Self> {
        let epoch = GroupMessageEnvelope::decode(&payload)?.epoch;
        Some(Self {
            group_id,
            message_id,
            payload,
            epoch,
            pending,
            had_mesh_delivery,
            had_nostr_confirmation: false,
            created_ms,
            attempts: BTreeMap::new(),
        })
    }

    /// Nobody heard it: neither a member in range nor any relay.
    pub fn unheard(&self) -> bool {
        !self.had_mesh_delivery && !self.had_nostr_confirmation
    }

    fn same(&self, group_id: &GroupId, message_id: &str) -> bool {
        self.group_id == *group_id && self.message_id == message_id
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupOutbox {
    /// Oldest first.
    entries: Vec<OutboxEntry>,
}

impl GroupOutbox {
    pub fn entries(&self) -> &[OutboxEntry] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// iOS `enqueue`: replaces an entry with the same ids, then drops the
    /// oldest past 100 in its group and 400 in all. Returns what was dropped.
    pub fn enqueue(&mut self, entry: OutboxEntry) -> Vec<OutboxEntry> {
        if entry.pending.is_empty() {
            return Vec::new();
        }
        self.entries.retain(|e| !e.same(&entry.group_id, &entry.message_id));
        let group_id = entry.group_id;
        self.entries.push(entry);
        let mut evicted = Vec::new();
        let in_group = self.entries.iter().filter(|e| e.group_id == group_id).count();
        let mut over = in_group.saturating_sub(PER_GROUP);
        self.entries.retain(|e| {
            if over > 0 && e.group_id == group_id {
                over -= 1;
                evicted.push(e.clone());
                return false;
            }
            true
        });
        let over = self.entries.len().saturating_sub(TOTAL);
        evicted.extend(self.entries.drain(..over));
        evicted
    }

    /// iOS `markMeshDeliveries`.
    pub fn mark_mesh(&mut self, group_id: &GroupId, message_ids: &BTreeSet<String>) -> bool {
        let mut changed = false;
        for e in self.entries.iter_mut().filter(|e| e.group_id == *group_id && message_ids.contains(&e.message_id)) {
            changed |= !e.had_mesh_delivery;
            e.had_mesh_delivery = true;
        }
        changed
    }

    /// iOS `markDelivered`: a relay confirmed `member`. The entry goes once
    /// nobody is left. `None` when nothing was pending; else whether this
    /// was the message's first confirmation.
    pub fn mark_delivered(&mut self, group_id: &GroupId, message_id: &str, member: &Fingerprint) -> Option<bool> {
        let i = self.entries.iter().position(|e| e.same(group_id, message_id))?;
        let entry = &mut self.entries[i];
        if !entry.pending.remove(member) {
            return None;
        }
        entry.attempts.remove(member);
        let first = !entry.had_nostr_confirmation;
        entry.had_nostr_confirmation = true;
        if entry.pending.is_empty() {
            self.entries.remove(i);
        }
        Some(first)
    }

    /// iOS `recordRelayAttemptFailure`: one more failed try for `member`,
    /// who is given up at [`MAX_ATTEMPTS`]. Returns the entry once nobody is
    /// left to try.
    pub fn record_failure(
        &mut self,
        group_id: &GroupId,
        message_id: &str,
        member: &Fingerprint,
    ) -> Option<OutboxEntry> {
        let i = self.entries.iter().position(|e| e.same(group_id, message_id) && e.pending.contains(member))?;
        let entry = &mut self.entries[i];
        let tries = entry.attempts.get(member).copied().unwrap_or(0) + 1;
        if tries < MAX_ATTEMPTS {
            entry.attempts.insert(*member, tries);
            return None;
        }
        entry.pending.remove(member);
        entry.attempts.remove(member);
        entry.pending.is_empty().then(|| self.entries.remove(i))
    }

    /// iOS `prune`. `groups` maps each group we hold to its epoch and the
    /// members other than us. Entries of a group we left go silently;
    /// expired, stale-epoch and memberless ones go, and those nobody heard
    /// are returned as failed.
    pub fn prune(&mut self, now_ms: u64, groups: &HashMap<GroupId, (u32, BTreeSet<Fingerprint>)>) -> Vec<OutboxEntry> {
        let mut failed = Vec::new();
        self.entries.retain_mut(|e| {
            let Some((epoch, members)) = groups.get(&e.group_id) else { return false };
            let expired = now_ms.saturating_sub(e.created_ms) > TTL_MS;
            if !expired && e.epoch == *epoch {
                e.pending.retain(|fp| members.contains(fp));
                e.attempts.retain(|fp, _| members.contains(fp));
                if !e.pending.is_empty() {
                    return true;
                }
            }
            if e.unheard() {
                failed.push(e.clone());
            }
            false
        });
        failed
    }

    pub fn remove_group(&mut self, group_id: &GroupId) {
        self.entries.retain(|e| e.group_id != *group_id);
    }

    /// Entries for groups `held` does not know go (a book loaded from disk).
    pub fn remove_unknown(&mut self, held: impl Fn(&GroupId) -> bool) {
        self.entries.retain(|e| held(&e.group_id));
    }

    pub fn to_stored(&self) -> Vec<StoredOutboxEntry> {
        self.entries.iter().map(StoredOutboxEntry::from).collect()
    }

    /// Malformed entries are dropped; the caps apply again.
    pub fn from_stored(stored: &[StoredOutboxEntry]) -> Self {
        let mut outbox = Self::default();
        for entry in stored.iter().filter_map(StoredOutboxEntry::to_entry) {
            outbox.enqueue(entry);
        }
        outbox
    }
}

/// The sealed-at-rest form: hex for every byte field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredOutboxEntry {
    pub group_id: String,
    pub message_id: String,
    pub payload: String,
    pub pending: Vec<String>,
    pub had_mesh_delivery: bool,
    pub had_nostr_confirmation: bool,
    pub created_ms: u64,
    #[serde(default)]
    pub attempts: BTreeMap<String, u32>,
}

impl From<&OutboxEntry> for StoredOutboxEntry {
    fn from(e: &OutboxEntry) -> Self {
        Self {
            group_id: hexutil::encode(&e.group_id),
            message_id: e.message_id.clone(),
            payload: hexutil::encode(&e.payload),
            pending: e.pending.iter().map(|fp| hexutil::encode(fp)).collect(),
            had_mesh_delivery: e.had_mesh_delivery,
            had_nostr_confirmation: e.had_nostr_confirmation,
            created_ms: e.created_ms,
            attempts: e.attempts.iter().map(|(fp, n)| (hexutil::encode(fp), *n)).collect(),
        }
    }
}

impl StoredOutboxEntry {
    fn to_entry(&self) -> Option<OutboxEntry> {
        let fp = |hex: &String| hexutil::decode(hex).ok()?.try_into().ok();
        let pending = self.pending.iter().map(fp).collect::<Option<BTreeSet<Fingerprint>>>()?;
        let mut entry = OutboxEntry::new(
            hexutil::decode(&self.group_id).ok()?.try_into().ok()?,
            self.message_id.clone(),
            hexutil::decode(&self.payload).ok()?,
            pending,
            self.had_mesh_delivery,
            self.created_ms,
        )?;
        entry.had_nostr_confirmation = self.had_nostr_confirmation;
        for (member, tries) in &self.attempts {
            let member = fp(member)?;
            if entry.pending.contains(&member) {
                entry.attempts.insert(member, *tries);
            }
        }
        Some(entry)
    }
}

#[cfg(test)]
#[path = "outbox_tests.rs"]
mod tests;
