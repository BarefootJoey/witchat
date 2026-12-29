//! iOS `BitchatGroup`: what a member keeps of a group, without its key.

use witchat_protocol::group::{
    Fingerprint, GroupId, GroupMember, GroupStatePayload, KEY_LEN, MAX_MEMBERS, MAX_NAME_BYTES, MAX_NAME_CHARS,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub group_id: GroupId,
    pub name: String,
    /// Bumps on every key rotation; messages are sealed under one epoch.
    pub epoch: u32,
    pub members: Vec<GroupMember>,
    /// The founder, pinned for the life of the group.
    pub creator: Fingerprint,
    /// May invite, remove and rotate, with the creator. Never empty.
    pub admins: Vec<Fingerprint>,
    pub crew_mode: bool,
}

impl Group {
    /// `admins` empty means the creator alone; duplicates are dropped in order.
    pub fn new(
        group_id: GroupId,
        name: String,
        epoch: u32,
        members: Vec<GroupMember>,
        creator: Fingerprint,
        admins: Vec<Fingerprint>,
        crew_mode: bool,
    ) -> Self {
        let mut unique = Vec::new();
        for admin in if admins.is_empty() { vec![creator] } else { admins } {
            if !unique.contains(&admin) {
                unique.push(admin);
            }
        }
        Self { group_id, name, epoch, members, creator, admins: unique, crew_mode }
    }

    /// iOS `GroupStatePayload.asGroup`.
    pub fn from_state(state: &GroupStatePayload) -> Self {
        Self::new(
            state.group_id,
            state.name.clone(),
            state.epoch,
            state.members.clone(),
            state.creator,
            state.admins.clone(),
            state.crew_mode,
        )
    }

    /// The state to sign and send, as `signer`.
    pub fn to_state(&self, key: [u8; KEY_LEN], signer: Fingerprint) -> GroupStatePayload {
        GroupStatePayload::unsigned(
            self.group_id,
            self.name.clone(),
            key,
            self.epoch,
            self.members.clone(),
            self.creator,
            self.admins.clone(),
            signer,
            self.crew_mode,
        )
    }

    pub fn creator_member(&self) -> Option<&GroupMember> {
        self.member(&self.creator)
    }

    pub fn member(&self, fingerprint: &Fingerprint) -> Option<&GroupMember> {
        self.members.iter().find(|m| m.fingerprint == *fingerprint)
    }

    pub fn is_member(&self, fingerprint: &Fingerprint) -> bool {
        self.member(fingerprint).is_some()
    }

    pub fn is_admin(&self, fingerprint: &Fingerprint) -> bool {
        *fingerprint == self.creator || self.admins.contains(fingerprint)
    }

    pub fn member_with_signing_key(&self, key: &[u8; 32]) -> Option<&GroupMember> {
        self.members.iter().find(|m| m.signing_key == *key)
    }

    /// iOS `hasSameCreator`: the creator's fingerprint and signing key both
    /// match. State naming anyone else for a known group is a takeover,
    /// however validly it is self-signed.
    pub fn has_same_creator(&self, other: &Group) -> bool {
        match (self.creator_member(), other.creator_member()) {
            (Some(a), Some(b)) => a.fingerprint == b.fingerprint && a.signing_key == b.signing_key,
            _ => false,
        }
    }

    /// The creator and every co-admin, creator first, without repeats.
    pub fn all_admins(&self) -> Vec<Fingerprint> {
        let mut all = vec![self.creator];
        all.extend(self.admins.iter().filter(|a| **a != self.creator));
        all
    }

    /// iOS `isWellFormed`, with [`name_is_valid`].
    pub fn is_well_formed(&self) -> bool {
        name_is_valid(&self.name)
            && !self.members.is_empty()
            && self.members.len() <= MAX_MEMBERS
            && self.creator_member().is_some()
    }
}

/// Trimmed, non-empty, at most 40 characters trimmed and 160 bytes untrimmed.
pub fn name_is_valid(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty() && trimmed.chars().count() <= MAX_NAME_CHARS && name.len() <= MAX_NAME_BYTES
}
