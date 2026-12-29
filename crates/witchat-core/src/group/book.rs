//! iOS `GroupStore` without its disk and keychain: the groups we belong to,
//! each group's current key, epoch floors for groups we were removed from,
//! and the invites or key updates we still owe members. The app persists it
//! (keys apart from the rest, as iOS keeps them in the Keychain).

use super::model::Group;
use super::outbox::{GroupOutbox, StoredOutboxEntry};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use witchat_protocol::group::{Fingerprint, GroupId, GroupMember, KEY_LEN, MAX_GROUPS};
use witchat_protocol::hexutil;

/// iOS keeps twice the group cap of removal floors, oldest dropped first.
pub const MAX_REMOVED: usize = MAX_GROUPS * 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryKind {
    Invite,
    KeyUpdate,
}

/// iOS `PendingKeyDelivery`: state a member has not yet received.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingDelivery {
    pub kind: DeliveryKind,
    pub epoch: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupBook {
    groups: Vec<Group>,
    keys: HashMap<GroupId, [u8; KEY_LEN]>,
    /// Group id to the last epoch we were removed at, oldest first.
    removed: Vec<(GroupId, u32)>,
    pending: HashMap<GroupId, BTreeMap<Fingerprint, PendingDelivery>>,
    /// Nostr keys members proved themselves inside their messages.
    verified: HashMap<GroupId, BTreeMap<Fingerprint, nostr::Verified>>,
    /// Messages still owed to members over Nostr.
    pub(crate) outbox: GroupOutbox,
}

impl GroupBook {
    /// Groups in creation or join order.
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn group(&self, id: &GroupId) -> Option<&Group> {
        self.groups.iter().find(|g| g.group_id == *id)
    }

    pub fn outbox(&self) -> &GroupOutbox {
        &self.outbox
    }

    pub fn key(&self, id: &GroupId) -> Option<&[u8; KEY_LEN]> {
        self.keys.get(id)
    }

    /// iOS `isRemoved(groupID:throughEpoch:)`.
    pub fn is_removed(&self, id: &GroupId, epoch: u32) -> bool {
        self.removed.iter().any(|(g, floor)| g == id && epoch <= *floor)
    }

    /// iOS `upsert`: insert or replace a group and its key. Refused when the
    /// group is malformed, at or under a removal floor, names a creator other
    /// than the stored one, or is new while we already hold [`MAX_GROUPS`].
    pub fn upsert(&mut self, mut group: Group, key: [u8; KEY_LEN]) -> bool {
        if !group.is_well_formed() || self.is_removed(&group.group_id, group.epoch) {
            return false;
        }
        self.fill_verified(&mut group);
        match self.groups.iter().position(|g| g.group_id == group.group_id) {
            Some(i) if !self.groups[i].has_same_creator(&group) => {
                tracing::warn!("groups: refusing state that names another creator");
                return false;
            }
            Some(i) => self.groups[i] = group.clone(),
            None if self.groups.len() >= MAX_GROUPS => {
                tracing::warn!(cap = MAX_GROUPS, "groups: refusing a new group, store full");
                return false;
            }
            None => self.groups.push(group.clone()),
        }
        self.prune_verified(&group);
        self.removed.retain(|(g, _)| *g != group.group_id);
        self.keys.insert(group.group_id, key);
        self.reconcile_pending(&group);
        true
    }

    /// iOS `rotateKey`: a new key at epoch + 1 with `members`; admins not
    /// in the roster are dropped, and none left means the creator alone.
    /// iOS wraps past `u32::MAX` to 0, which every member drops as stale while
    /// the admin believes the change took; refusing it here says it failed.
    pub fn rotate(&mut self, id: &GroupId, members: Vec<GroupMember>, key: [u8; KEY_LEN]) -> Option<Group> {
        let mut rotated = self.group(id)?.clone();
        rotated.epoch = rotated.epoch.checked_add(1)?;
        rotated.admins.retain(|a| members.iter().any(|m| m.fingerprint == *a));
        if rotated.admins.is_empty() {
            rotated.admins = vec![rotated.creator];
        }
        rotated.members = members;
        self.upsert(rotated.clone(), key).then_some(rotated)
    }

    /// iOS `removeGroup(withID:throughEpoch:)`: forget the group and its key,
    /// and refuse its state at or under `through_epoch` (default: the epoch
    /// we held) so a stale invite cannot bring it back.
    pub fn remove(&mut self, id: &GroupId, through_epoch: Option<u32>) {
        if let Some(epoch) = through_epoch.or_else(|| self.group(id).map(|g| g.epoch)) {
            self.remember_removal(*id, epoch);
        }
        self.groups.retain(|g| g.group_id != *id);
        self.keys.remove(id);
        self.pending.remove(id);
        self.verified.remove(id);
        self.outbox.remove_group(id);
    }

    fn remember_removal(&mut self, id: GroupId, epoch: u32) {
        if let Some(i) = self.removed.iter().position(|(g, _)| *g == id) {
            if self.removed[i].1 >= epoch {
                return;
            }
            self.removed.remove(i);
        }
        self.removed.push((id, epoch));
        if self.removed.len() > MAX_REMOVED {
            self.removed.remove(0);
        }
    }

    pub fn pending_for(&self, member: &Fingerprint) -> Vec<(GroupId, PendingDelivery)> {
        self.groups
            .iter()
            .filter_map(|g| self.pending.get(&g.group_id)?.get(member).map(|d| (g.group_id, *d)))
            .collect()
    }

    /// Everything owed to a group's members.
    pub fn pending_in(&self, id: &GroupId) -> Vec<(Fingerprint, PendingDelivery)> {
        self.pending.get(id).map(|m| m.iter().map(|(fp, d)| (*fp, *d)).collect()).unwrap_or_default()
    }

    pub fn pending(&self, id: &GroupId, member: &Fingerprint) -> Option<PendingDelivery> {
        self.pending.get(id)?.get(member).copied()
    }

    /// iOS `recordPendingKeyDelivery`: an invite stays an invite until it
    /// lands, even if a rotation follows; the epoch only rises.
    pub fn record_pending(&mut self, id: &GroupId, member: &Fingerprint, kind: DeliveryKind, epoch: u32) {
        if !self.group(id).is_some_and(|g| g.is_member(member)) {
            return;
        }
        let entry = self.pending.entry(*id).or_default();
        let next = match entry.get(member) {
            Some(old) => PendingDelivery {
                kind: if old.kind == DeliveryKind::Invite { DeliveryKind::Invite } else { kind },
                epoch: old.epoch.max(epoch),
            },
            None => PendingDelivery { kind, epoch },
        };
        entry.insert(*member, next);
    }

    pub fn clear_pending(&mut self, id: &GroupId, member: &Fingerprint) {
        if let Some(map) = self.pending.get_mut(id) {
            map.remove(member);
            if map.is_empty() {
                self.pending.remove(id);
            }
        }
    }

    pub fn clear_all_pending(&mut self, id: &GroupId) {
        self.pending.remove(id);
    }

    /// Debts to members who left the roster are dropped.
    fn reconcile_pending(&mut self, group: &Group) {
        if let Some(map) = self.pending.get_mut(&group.group_id) {
            map.retain(|fp, _| group.is_member(fp));
            if map.is_empty() {
                self.pending.remove(&group.group_id);
            }
        }
    }

    /// Everything but the keys, for the app to seal.
    pub fn to_stored(&self) -> StoredGroups {
        StoredGroups {
            groups: self.groups.iter().map(StoredGroup::from).collect(),
            removed: self.removed.iter().map(|(g, e)| (hexutil::encode(g), *e)).collect(),
            pending: self
                .pending
                .iter()
                .map(|(g, map)| (hexutil::encode(g), map.iter().map(|(fp, d)| (hexutil::encode(fp), *d)).collect()))
                .collect(),
            verified: self.stored_verified(),
            outbox: self.outbox.to_stored(),
        }
    }

    /// Group id (hex) to key (hex), for the OS keystore.
    pub fn stored_keys(&self) -> BTreeMap<String, String> {
        self.keys.iter().map(|(g, k)| (hexutil::encode(g), hexutil::encode(k))).collect()
    }

    /// iOS `applyLoadedEnvelope`: a group whose key is missing or malformed
    /// is dropped, as are malformed records and repeated ids.
    pub fn from_stored(stored: &StoredGroups, keys: &BTreeMap<String, String>) -> Self {
        let mut book = Self::default();
        for (gid, epoch) in &stored.removed {
            if let Some(gid) = fixed(gid) {
                book.remember_removal(gid, *epoch);
            }
        }
        for record in &stored.groups {
            let Some(group) = record.to_group() else { continue };
            let Some(key) = keys.get(&record.group_id).and_then(|k| fixed(k)) else { continue };
            if book.group(&group.group_id).is_none() {
                book.removed.retain(|(g, _)| *g != group.group_id);
                book.upsert(group, key);
            }
        }
        for (gid, map) in &stored.pending {
            let Some(gid) = fixed::<16>(gid) else { continue };
            for (fp, delivery) in map {
                if let Some(fp) = fixed(fp) {
                    book.record_pending(&gid, &fp, delivery.kind, delivery.epoch);
                }
            }
        }
        book.load_verified(&stored.verified);
        book.outbox = GroupOutbox::from_stored(&stored.outbox);
        book.outbox.remove_unknown(|g| book.groups.iter().any(|held| held.group_id == *g));
        book
    }
}

fn fixed<const N: usize>(hex: &str) -> Option<[u8; N]> {
    hexutil::decode(hex).ok()?.try_into().ok()
}

/// The sealed-at-rest form: hex for every byte field.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredGroups {
    #[serde(default)]
    pub groups: Vec<StoredGroup>,
    #[serde(default)]
    pub removed: Vec<(String, u32)>,
    #[serde(default)]
    pub pending: BTreeMap<String, BTreeMap<String, PendingDelivery>>,
    /// Group id to member fingerprint to (signing key, Nostr key), all hex.
    #[serde(default)]
    pub verified: BTreeMap<String, BTreeMap<String, (String, String)>>,
    #[serde(default)]
    pub outbox: Vec<StoredOutboxEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredGroup {
    pub group_id: String,
    pub name: String,
    pub epoch: u32,
    pub members: Vec<StoredMember>,
    pub creator: String,
    #[serde(default)]
    pub admins: Vec<String>,
    #[serde(default)]
    pub crew_mode: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMember {
    pub fingerprint: String,
    pub signing_key: String,
    pub nickname: String,
    #[serde(default)]
    pub nostr_pubkey: Option<String>,
}

impl From<&Group> for StoredGroup {
    fn from(g: &Group) -> Self {
        Self {
            group_id: hexutil::encode(&g.group_id),
            name: g.name.clone(),
            epoch: g.epoch,
            members: g
                .members
                .iter()
                .map(|m| StoredMember {
                    fingerprint: hexutil::encode(&m.fingerprint),
                    signing_key: hexutil::encode(&m.signing_key),
                    nickname: m.nickname.clone(),
                    nostr_pubkey: m.nostr_pubkey.map(|k| hexutil::encode(&k)),
                })
                .collect(),
            creator: hexutil::encode(&g.creator),
            admins: g.admins.iter().map(|a| hexutil::encode(a)).collect(),
            crew_mode: g.crew_mode,
        }
    }
}

impl StoredGroup {
    fn to_group(&self) -> Option<Group> {
        let members = self
            .members
            .iter()
            .map(|m| {
                Some(GroupMember {
                    fingerprint: fixed(&m.fingerprint)?,
                    signing_key: fixed(&m.signing_key)?,
                    nickname: m.nickname.clone(),
                    nostr_pubkey: match &m.nostr_pubkey {
                        Some(k) => Some(fixed(k)?),
                        None => None,
                    },
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let admins = self.admins.iter().map(|a| fixed(a)).collect::<Option<Vec<_>>>()?;
        // `upsert` refuses a malformed group on the way in.
        Some(Group::new(
            fixed(&self.group_id)?,
            self.name.clone(),
            self.epoch,
            members,
            fixed(&self.creator)?,
            admins,
            self.crew_mode,
        ))
    }
}

#[path = "book_nostr.rs"]
mod nostr;

#[cfg(test)]
#[path = "book_tests.rs"]
mod tests;
