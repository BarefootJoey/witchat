//! Members' Nostr keys (iOS `GroupStore.recordVerifiedMemberNostrPubkey`,
//! `updateMemberNostrPubkeys`, `reconcileVerifiedBindings`). A roster can
//! assert a key for anyone (state TLV `0x08`); a key a member proved in
//! their own message binding outranks every assertion and survives a state
//! that omits it, for as long as their signing key stays the same.

use super::{fixed, GroupBook};
use crate::group::model::Group;
use std::collections::BTreeMap;
use witchat_protocol::group::{Fingerprint, GroupId, GroupMember};
use witchat_protocol::hexutil;

/// iOS `VerifiedMemberNostrBinding`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Verified {
    signing_key: [u8; 32],
    pubkey: [u8; 32],
}

impl GroupBook {
    /// A member's Nostr key, only when that member (fingerprint and
    /// signing key) proved it.
    pub fn verified_nostr(&self, id: &GroupId, member: &GroupMember) -> Option<[u8; 32]> {
        self.verified
            .get(id)?
            .get(&member.fingerprint)
            .filter(|v| v.signing_key == member.signing_key)
            .map(|v| v.pubkey)
    }

    /// Record a key the member proved. Refused when another member of the
    /// group already proved the same key; any other member's unproven claim
    /// to it is cleared. True when anything changed.
    pub fn record_verified_nostr(&mut self, id: &GroupId, member: &GroupMember, pubkey: [u8; 32]) -> bool {
        let Some(group) = self.groups.iter_mut().find(|g| g.group_id == *id) else { return false };
        let fp = member.fingerprint;
        let Some(index) = group.members.iter().position(|m| m.fingerprint == fp && m.signing_key == member.signing_key)
        else {
            return false;
        };
        let proven = self.verified.entry(*id).or_default();
        if proven.iter().any(|(other, v)| *other != fp && v.pubkey == pubkey) {
            return false;
        }
        let mut changed = false;
        for (i, other) in group.members.iter_mut().enumerate() {
            let proven_by_them = proven.get(&other.fingerprint).is_some_and(|v| v.pubkey == pubkey);
            if i != index && other.nostr_pubkey == Some(pubkey) && !proven_by_them {
                other.nostr_pubkey = None;
                changed = true;
            }
        }
        let next = Verified { signing_key: member.signing_key, pubkey };
        if proven.insert(fp, next) != Some(next) {
            changed = true;
        }
        if group.members[index].nostr_pubkey != Some(pubkey) {
            group.members[index].nostr_pubkey = Some(pubkey);
            changed = true;
        }
        changed
    }

    /// Set one member's key in every group they are in, without a rotation
    /// (ours, when our Nostr identity is known). A proof of another key is
    /// dropped. True when anything changed.
    pub fn set_member_nostr(&mut self, fp: &Fingerprint, pubkey: [u8; 32]) -> bool {
        let mut changed = false;
        for group in &mut self.groups {
            let Some(member) = group.members.iter_mut().find(|m| m.fingerprint == *fp) else { continue };
            if member.nostr_pubkey == Some(pubkey) {
                continue;
            }
            member.nostr_pubkey = Some(pubkey);
            changed = true;
            if let Some(proven) = self.verified.get_mut(&group.group_id) {
                if proven.get(fp).is_some_and(|v| v.pubkey != pubkey) {
                    proven.remove(fp);
                }
            }
        }
        changed
    }

    /// A proven key fills a member the incoming state left without one.
    pub(super) fn fill_verified(&self, group: &mut Group) {
        let Some(proven) = self.verified.get(&group.group_id) else { return };
        for member in &mut group.members {
            if member.nostr_pubkey.is_none() {
                member.nostr_pubkey =
                    proven.get(&member.fingerprint).filter(|v| v.signing_key == member.signing_key).map(|v| v.pubkey);
            }
        }
    }

    /// Proofs by members who left, or whose signing key changed, are dropped.
    pub(super) fn prune_verified(&mut self, group: &Group) {
        let Some(proven) = self.verified.get_mut(&group.group_id) else { return };
        proven.retain(|fp, v| group.member(fp).is_some_and(|m| m.signing_key == v.signing_key));
        if proven.is_empty() {
            self.verified.remove(&group.group_id);
        }
    }

    pub(super) fn stored_verified(&self) -> BTreeMap<String, BTreeMap<String, (String, String)>> {
        self.verified
            .iter()
            .map(|(g, map)| {
                let members = map
                    .iter()
                    .map(|(fp, v)| (hexutil::encode(fp), (hexutil::encode(&v.signing_key), hexutil::encode(&v.pubkey))))
                    .collect();
                (hexutil::encode(g), members)
            })
            .collect()
    }

    /// Proofs for groups and members we still hold, with the same signing key.
    pub(super) fn load_verified(&mut self, stored: &BTreeMap<String, BTreeMap<String, (String, String)>>) {
        for (gid, map) in stored {
            let Some(gid) = fixed::<16>(gid) else { continue };
            let Some(group) = self.group(&gid).cloned() else { continue };
            for (fp, (signing, pubkey)) in map {
                let (Some(fp), Some(signing_key), Some(pubkey)) = (fixed(fp), fixed(signing), fixed(pubkey)) else {
                    continue;
                };
                if group.member(&fp).is_some_and(|m| m.signing_key == signing_key) {
                    self.verified.entry(gid).or_default().insert(fp, Verified { signing_key, pubkey });
                }
            }
        }
    }
}
