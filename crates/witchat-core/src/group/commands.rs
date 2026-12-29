//! What the user does to groups (iOS `ChatGroupCoordinator` commands), mesh
//! only. Every roster change rotates the key (epoch + 1), so out-of-order
//! states can never share an epoch and undo each other.

use super::model::{name_is_valid, Group};
use super::DeliveryKind;
use crate::events::ChatLine;
use crate::router::{Ingest, MeshRouter};
use witchat_crypto::group::{new_group_id, new_group_key, seal_message, Outgoing};
use witchat_protocol::group::{Fingerprint, GroupId, GroupMember, KEY_LEN, MAX_MEMBERS};
use witchat_protocol::packet::now_millis;
use witchat_protocol::{hexutil, MessageType, Packet, PeerId, DEFAULT_TTL};

/// iOS `TransportConfig.maxMessageLength`, in characters.
pub const MAX_CONTENT_CHARS: usize = 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupError {
    InvalidName,
    UnknownGroup,
    NotAdmin,
    /// The invitee is not in range with a verified announce.
    PeerUnavailable,
    AlreadyMember,
    Full,
    NotMember,
    CannotRemoveCreator,
    TooLong,
    /// No OS keystore to keep group keys in.
    Unavailable,
    /// Sealing, signing or storing failed.
    Failed,
}

impl std::fmt::Display for GroupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidName => "a group name is 1 to 40 characters",
            Self::UnknownGroup => "no such group",
            Self::NotAdmin => "only the group's admins can do that",
            Self::PeerUnavailable => "that person is not in range with a verified identity",
            Self::AlreadyMember => "already a member",
            Self::Full => "the group is full (64 members)",
            Self::NotMember => "not a member of this group",
            Self::CannotRemoveCreator => "the creator cannot be removed",
            Self::TooLong => "message too long",
            Self::Unavailable => "groups need an OS keystore to keep their keys",
            Self::Failed => "the group operation failed",
        })
    }
}

impl std::error::Error for GroupError {}

impl MeshRouter {
    /// iOS `createGroup`: a random id and key at epoch 1, us alone.
    pub fn create_group(&mut self, name: &str) -> Result<(GroupId, Ingest), GroupError> {
        if !self.groups_enabled() {
            return Err(GroupError::Unavailable);
        }
        let name = name.trim();
        if !name_is_valid(name) {
            return Err(GroupError::InvalidName);
        }
        let me = self.my_fingerprint();
        let creator = GroupMember {
            fingerprint: me,
            signing_key: self.identity.signing_public(),
            nickname: self.identity.nickname.clone(),
            nostr_pubkey: self.group_nostr().map(|b| b.pubkey),
        };
        let group = Group::new(new_group_id(), name.to_string(), 1, vec![creator], me, Vec::new(), false);
        let id = group.group_id;
        if !self.groups.book.upsert(group, new_group_key()) {
            return Err(GroupError::Failed);
        }
        let mut out = Ingest::default();
        self.groups_changed(&mut out);
        Ok((id, out))
    }

    /// iOS `inviteResolvedPeer`: add a peer in range whose identity a
    /// verified announce gave us, rotate, send the invitee an invite and
    /// everyone else a key update.
    pub fn invite_to_group(&mut self, group_id: &GroupId, peer: &PeerId) -> Result<Ingest, GroupError> {
        let group = self.admin_group(group_id)?;
        let invitee = self.invitee(peer).ok_or(GroupError::PeerUnavailable)?;
        if group.is_member(&invitee.fingerprint) {
            return Err(GroupError::AlreadyMember);
        }
        if group.members.len() >= MAX_MEMBERS {
            return Err(GroupError::Full);
        }
        let fp = invitee.fingerprint;
        let mut members = group.members.clone();
        members.push(invitee);
        let rotated = self.groups.book.rotate(group_id, members, new_group_key()).ok_or(GroupError::Failed)?;
        let mut out = Ingest::default();
        self.deliver_state(&rotated, &fp, Some(peer), DeliveryKind::Invite, &mut out);
        self.distribute_state(&rotated, Some(&fp), &mut out);
        self.groups_changed(&mut out);
        Ok(out)
    }

    /// iOS `removeResolvedMember`: rotate without them, send the rest the
    /// new key, and tell the removed member with a state carrying a dead key.
    pub fn remove_from_group(&mut self, group_id: &GroupId, member: &Fingerprint) -> Result<Ingest, GroupError> {
        let group = self.admin_group(group_id)?;
        let removed = group.member(member).cloned().ok_or(GroupError::NotMember)?;
        if removed.fingerprint == group.creator {
            return Err(GroupError::CannotRemoveCreator);
        }
        let rest = group.members.iter().filter(|m| m.fingerprint != *member).cloned().collect();
        let rotated = self.groups.book.rotate(group_id, rest, new_group_key()).ok_or(GroupError::Failed)?;
        let mut out = Ingest::default();
        self.distribute_state(&rotated, None, &mut out);
        self.notify_removed(&rotated, &removed, &mut out);
        self.groups_changed(&mut out);
        Ok(out)
    }

    /// iOS `performLeaveGroup`: forget it here; nobody is told.
    pub fn leave_group(&mut self, group_id: &GroupId) -> Result<Ingest, GroupError> {
        self.groups.book.group(group_id).ok_or(GroupError::UnknownGroup)?;
        self.groups.book.remove(group_id, None);
        self.clear_group_buffers(group_id);
        let mut out = Ingest::default();
        self.groups_changed(&mut out);
        Ok(out)
    }

    /// iOS `sendGroupMessage` and `broadcastGroupMessage`: sealed, flooded
    /// unsigned (the signature is inside), and kept for gossip. Returns the
    /// packet to broadcast and our own line for the thread.
    pub fn send_group_message(&mut self, group_id: &GroupId, content: &str) -> Result<(Packet, ChatLine), GroupError> {
        if content.is_empty() || content.chars().count() > MAX_CONTENT_CHARS {
            return Err(GroupError::TooLong);
        }
        let group = self.groups.book.group(group_id).ok_or(GroupError::UnknownGroup)?.clone();
        let key: [u8; KEY_LEN] = *self.groups.book.key(group_id).ok_or(GroupError::UnknownGroup)?;
        let message_id = uuid::Uuid::new_v4().to_string().to_uppercase();
        let now = now_millis();
        let msg = Outgoing {
            content,
            message_id: &message_id,
            nickname: &self.identity.nickname,
            timestamp_ms: now,
            nostr_binding: self.group_nostr(),
        };
        let sealed = seal_message(&msg, self.identity.signing_key(), group_id, group.epoch, &key)
            .map_err(|_| GroupError::TooLong)?;
        let packet = self.group_broadcast(sealed, now);
        if packet.encode(false).is_none() {
            return Err(GroupError::TooLong);
        }
        self.remember_public(&packet);
        self.enqueue_group_message(&group, &message_id, &packet.payload, now);
        let line = ChatLine {
            id: message_id,
            from: self.identity.nickname.clone(),
            peer_id: Some(self.local_peer_id()),
            content: content.to_string(),
            timestamp_ms: now,
            is_self: true,
            is_private: true,
        };
        Ok((packet, line))
    }

    /// A sealed message as flooded on the mesh: unsigned, default TTL.
    pub(crate) fn group_broadcast(&self, sealed: Vec<u8>, now: u64) -> Packet {
        let mut packet = Packet::new(MessageType::GroupMessage as u8, self.identity.sender_id(), sealed);
        packet.timestamp = now;
        packet.ttl = DEFAULT_TTL;
        packet
    }

    fn admin_group(&self, group_id: &GroupId) -> Result<Group, GroupError> {
        let group = self.groups.book.group(group_id).ok_or(GroupError::UnknownGroup)?;
        if !group.is_admin(&self.my_fingerprint()) {
            return Err(GroupError::NotAdmin);
        }
        Ok(group.clone())
    }

    /// iOS `cryptoIdentity(for:)`: a linked peer with a verified announce,
    /// its Noise fingerprint and the signing key bound to it.
    fn invitee(&self, peer: &PeerId) -> Option<GroupMember> {
        let record = self.peers.get(peer).filter(|p| p.connected && p.verified)?;
        let fingerprint = self.session_fingerprint(peer).or_else(|| {
            (!record.noise_public_key.is_empty()).then(|| super::fingerprint_of(&record.noise_public_key))
        })?;
        let signing_key = self.signing_key_for(&hexutil::encode(&fingerprint))?.try_into().ok()?;
        Some(GroupMember { fingerprint, signing_key, nickname: record.nickname.clone(), nostr_pubkey: None })
    }

    /// iOS `notifyRemovedMember`: the rotated roster without them, under an
    /// all-zero key, so they learn they were removed and nothing else; in
    /// range and over Nostr, unconfirmed.
    fn notify_removed(&mut self, rotated: &Group, removed: &GroupMember, out: &mut Ingest) {
        let Some(payload) = self.signed_state(rotated, [0; KEY_LEN]) else { return };
        if let Some(to) = self.member_nostr(removed) {
            let packet = self.nostr_state_packet(witchat_protocol::NoisePayloadType::GroupKeyUpdate, &payload, &to);
            out.nostr.push(super::NostrSend { to, packet, receipt: None });
        }
        let removed = &removed.fingerprint;
        let Some(peer) = self.connected_peer(removed).filter(|p| self.sessions.is_ready(p)) else { return };
        match self.encrypt_typed(&peer, witchat_protocol::NoisePayloadType::GroupKeyUpdate, &payload) {
            Ok(packet) => out.outbox.push(packet),
            Err(err) => tracing::warn!(peer = %peer.hex, %err, "groups: removal notice encrypt failed"),
        }
    }
}
