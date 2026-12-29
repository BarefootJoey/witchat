//! Group delivery over Nostr, as iOS hybrid delivery
//! (`flushPendingNostrDeliveries`, `flushPendingNostrKeyDeliveries`,
//! `NostrInboundPipeline`). The core decides what to send and to which
//! x-only key; the app gift-wraps each packet as `bitchat1:`, publishes it,
//! and reports whether a relay answered `OK`. Messages wait in the outbox
//! until a relay confirms them per member; owed state (invites, key updates)
//! goes out the same way and stays owed until confirmed. Group traffic from
//! Nostr comes back in through [`MeshRouter::ingest_group_nostr`].

use super::model::Group;
use super::DeliveryKind;
use crate::events::MeshEvent;
use crate::router::{Ingest, MeshRouter};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use witchat_protocol::group::{Fingerprint, GroupId, GroupMember, GroupMessageEnvelope};
use witchat_protocol::packet::now_millis;
use witchat_protocol::{hexutil, MessageType, NoisePayloadType, Packet, PeerId};

/// iOS embeds group packets over Nostr with TTL 7.
const NOSTR_TTL: u8 = 7;

/// Who sent a group state: a mesh session, or a gift wrap's Nostr key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StateFrom {
    Mesh(PeerId),
    Nostr([u8; 32]),
}

impl std::fmt::Display for StateFrom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mesh(peer) => f.write_str(&peer.hex),
            Self::Nostr(key) => write!(f, "nostr:{}", hexutil::encode(&key[..4])),
        }
    }
}

/// A group packet for the app to gift-wrap to `to` as `bitchat1:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NostrSend {
    pub to: [u8; 32],
    pub packet: Packet,
    /// Report the relay's answer with [`MeshRouter::group_nostr_result`];
    /// `None` is fire and forget.
    pub receipt: Option<NostrReceipt>,
}

/// What a relay's `OK`, or its absence, settles.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NostrReceipt {
    Message { group_id: GroupId, message_id: String, member: Fingerprint },
    State { group_id: GroupId, member: Fingerprint, epoch: u32 },
}

impl MeshRouter {
    /// Favorites whose Nostr key we know, by Noise fingerprint (iOS
    /// `nostrPubkeyHex(forFingerprint:)`). They route ahead of any roster's
    /// claim, and a Nostr sender among them is known by fingerprint.
    pub fn set_group_nostr_contacts(&mut self, contacts: HashMap<Fingerprint, [u8; 32]>) {
        self.groups.nostr_contacts = contacts;
    }

    /// iOS `resolvedNostrPubkeyHex`: a favorite's key, else the roster's.
    pub(crate) fn member_nostr(&self, member: &GroupMember) -> Option<[u8; 32]> {
        self.groups.nostr_contacts.get(&member.fingerprint).copied().or(member.nostr_pubkey)
    }

    /// The fingerprint behind a Nostr sender of state: a favorite, else, for
    /// a group we hold, one of its admins whose roster key it is. A new
    /// invite over Nostr is therefore taken only from a favorite.
    pub(crate) fn state_sender(&self, from: &StateFrom, existing: Option<&Group>) -> Option<Fingerprint> {
        match from {
            StateFrom::Mesh(peer) => self.session_fingerprint(peer),
            StateFrom::Nostr(key) => self.contact_with(key).or_else(|| {
                let group = existing?;
                let admin =
                    group.members.iter().find(|m| group.is_admin(&m.fingerprint) && m.nostr_pubkey == Some(*key));
                admin.map(|m| m.fingerprint)
            }),
        }
    }

    /// The member behind a key-sync request (iOS `handleGroupKeySyncRequest`):
    /// over Nostr, a favorite or any member whose roster key it is.
    pub(crate) fn request_sender(&self, from: &StateFrom, group: &Group) -> Option<Fingerprint> {
        match from {
            StateFrom::Mesh(peer) => self.session_fingerprint(peer),
            StateFrom::Nostr(key) => self
                .contact_with(key)
                .or_else(|| group.members.iter().find(|m| m.nostr_pubkey == Some(*key)).map(|m| m.fingerprint)),
        }
    }

    /// A name for an inviter missing from the roster.
    pub(crate) fn state_nickname(&self, from: &StateFrom) -> String {
        match from {
            StateFrom::Mesh(peer) => self.nickname_of(peer),
            StateFrom::Nostr(_) => from.to_string(),
        }
    }

    fn contact_with(&self, key: &[u8; 32]) -> Option<Fingerprint> {
        self.groups.nostr_contacts.iter().find(|(_, k)| *k == key).map(|(fp, _)| *fp)
    }

    /// Group traffic a gift wrap from `sender` carried: a sealed message, or
    /// signed state and key-sync requests (`0x11` carrying `0x06`/`0x07`).
    pub fn ingest_group_nostr(&mut self, sender: [u8; 32], packet: &Packet) -> Ingest {
        let mut out = Ingest::default();
        if !self.groups_enabled() {
            return out;
        }
        match MessageType::from_u8(packet.type_id) {
            Some(MessageType::GroupMessage) => {
                if GroupMessageEnvelope::decode(&packet.payload).is_some_and(|e| e.has_body()) {
                    self.open_group_message_from_nostr(&packet.payload, packet.timestamp, &mut out);
                }
            }
            Some(MessageType::NoiseEncrypted) => {
                let Some((kind, body)) = packet.payload.split_first() else { return out };
                let from = StateFrom::Nostr(sender);
                match NoisePayloadType::from_u8(*kind) {
                    Some(NoisePayloadType::GroupInvite) => self.on_group_state(&from, body, true, &mut out),
                    Some(NoisePayloadType::GroupKeyUpdate) => self.on_group_state(&from, body, false, &mut out),
                    _ => {}
                }
            }
            _ => {}
        }
        out
    }

    /// iOS `flushPendingNostrDeliveries`: drop what expired or went stale
    /// (failed if nobody heard it), offer unheard messages to members back
    /// in mesh range, and, with a relay up, send owed state and messages to
    /// every member with a known Nostr key. Call after sending, when a relay
    /// connects, and on a timer.
    pub fn flush_group_nostr(&mut self, relay_up: bool) -> Ingest {
        let mut out = Ingest::default();
        let before = self.groups.book.outbox.clone();
        self.prune_outbox(&mut out);
        self.reoffer_on_mesh(&mut out);
        if relay_up {
            self.state_over_nostr(&mut out);
            self.outbox_over_nostr(&mut out);
        }
        if std::mem::take(&mut self.groups.outbox_dirty) || self.groups.book.outbox != before {
            self.groups_changed(&mut out);
        }
        out
    }

    /// The relay's answer for one send. A failure counts against the member
    /// only while a relay was up; offline, the entry simply waits.
    pub fn group_nostr_result(&mut self, receipt: NostrReceipt, accepted: bool, relay_up: bool) -> Ingest {
        let mut out = Ingest::default();
        self.groups.in_flight.remove(&receipt);
        let changed = match receipt {
            NostrReceipt::Message { group_id, message_id, member } => {
                let current = self.groups.book.group(&group_id).map(|g| (g.epoch, g.is_member(&member)));
                let entry_epoch = self
                    .groups
                    .book
                    .outbox
                    .entries()
                    .iter()
                    .find(|e| e.group_id == group_id && e.message_id == message_id);
                match (current, entry_epoch.map(|e| e.epoch)) {
                    (Some((epoch, true)), Some(sealed)) if epoch == sealed => {
                        if accepted {
                            self.groups.book.outbox.mark_delivered(&group_id, &message_id, &member).is_some()
                        } else if relay_up {
                            if let Some(dropped) =
                                self.groups.book.outbox.record_failure(&group_id, &message_id, &member)
                            {
                                if dropped.unheard() {
                                    out.events.push(MeshEvent::GroupUndelivered { group_id, message_id });
                                }
                            }
                            true
                        } else {
                            false
                        }
                    }
                    _ => false,
                }
            }
            NostrReceipt::State { group_id, member, epoch } => {
                // A rotation since raised what is owed past what was sent.
                let owed = self.groups.book.pending(&group_id, &member).is_some_and(|p| p.epoch <= epoch);
                if accepted && owed {
                    self.groups.book.clear_pending(&group_id, &member);
                    true
                } else {
                    false
                }
            }
        };
        if changed {
            self.groups_changed(&mut out);
        }
        out
    }

    /// Queue a message we just sealed for every other member (iOS
    /// `sendGroupMessage` hybrid delivery); the next flush sends it.
    pub(crate) fn enqueue_group_message(&mut self, group: &Group, message_id: &str, payload: &[u8], now: u64) {
        let me = self.my_fingerprint();
        let others: BTreeSet<Fingerprint> =
            group.members.iter().map(|m| m.fingerprint).filter(|fp| *fp != me).collect();
        let in_range = others.iter().any(|fp| self.connected_peer(fp).is_some());
        let entry = super::outbox::OutboxEntry::new(
            group.group_id,
            message_id.to_string(),
            payload.to_vec(),
            others,
            in_range,
            now,
        );
        let Some(entry) = entry else { return };
        let evicted = self.groups.book.outbox.enqueue(entry);
        if evicted.iter().any(|e| e.unheard()) {
            tracing::warn!(dropped = evicted.len(), "groups: outbox full, oldest unsent messages dropped");
        }
        self.groups.outbox_dirty = true;
    }

    /// A state packet as iOS `encodeGroupStateForNostr`: `0x11` carrying
    /// the payload type and the signed bytes, unencrypted (the gift wrap is
    /// the encryption).
    pub(crate) fn nostr_state_packet(&self, kind: NoisePayloadType, body: &[u8], to: &[u8; 32]) -> Packet {
        let mut payload = Vec::with_capacity(body.len() + 1);
        payload.push(kind as u8);
        payload.extend_from_slice(body);
        self.nostr_packet(MessageType::NoiseEncrypted, payload, to)
    }

    fn nostr_packet(&self, typ: MessageType, payload: Vec<u8>, to: &[u8; 32]) -> Packet {
        let mut packet = Packet::new(typ as u8, self.identity.sender_id(), payload);
        // iOS `normalizeRecipientPeerID` reads a 32-byte key as a Noise key
        // and puts its peer id here; receivers do not check it.
        let digest = Sha256::digest(to);
        packet.recipient_id = digest[..8].try_into().ok();
        packet.timestamp = now_millis();
        packet.ttl = NOSTR_TTL;
        packet
    }

    fn prune_outbox(&mut self, out: &mut Ingest) {
        if self.groups.book.outbox.is_empty() {
            return;
        }
        let me = self.my_fingerprint();
        let held: HashMap<GroupId, (u32, BTreeSet<Fingerprint>)> = self
            .groups
            .book
            .groups()
            .iter()
            .map(|g| (g.group_id, (g.epoch, g.members.iter().map(|m| m.fingerprint).filter(|fp| *fp != me).collect())))
            .collect();
        for failed in self.groups.book.outbox.prune(now_millis(), &held) {
            out.events.push(MeshEvent::GroupUndelivered { group_id: failed.group_id, message_id: failed.message_id });
        }
    }

    /// iOS `flushPendingMeshDeliveries`: a message nobody in range heard is
    /// broadcast again once one of its members is back. Runs after the
    /// prune, so every entry is for a group we hold, at its epoch.
    fn reoffer_on_mesh(&mut self, out: &mut Ingest) {
        let mut sent: HashMap<GroupId, BTreeSet<String>> = HashMap::new();
        for entry in self.groups.book.outbox.entries().iter().filter(|e| !e.had_mesh_delivery) {
            if !entry.pending.iter().any(|fp| self.connected_peer(fp).is_some()) {
                continue;
            }
            out.outbox.push(self.group_broadcast(entry.payload.clone(), now_millis()));
            sent.entry(entry.group_id).or_default().insert(entry.message_id.clone());
        }
        for (group_id, ids) in sent {
            self.groups.book.outbox.mark_mesh(&group_id, &ids);
        }
    }

    /// iOS `flushPendingNostrKeyDeliveries`: owed state. Only an admin owes
    /// any (a state that demotes us clears our debts).
    fn state_over_nostr(&mut self, out: &mut Ingest) {
        let groups: Vec<Group> = self.groups.book.groups().to_vec();
        for group in groups {
            let owed = self.groups.book.pending_in(&group.group_id);
            if owed.is_empty() {
                continue;
            }
            let Some(key) = self.groups.book.key(&group.group_id).copied() else { continue };
            let Some(signed) = self.signed_state(&group, key) else { continue };
            for (fp, delivery) in owed {
                let Some(to) = group.member(&fp).and_then(|m| self.member_nostr(m)) else { continue };
                let receipt = NostrReceipt::State { group_id: group.group_id, member: fp, epoch: group.epoch };
                if !self.groups.in_flight.insert(receipt.clone()) {
                    continue;
                }
                let kind = match delivery.kind {
                    DeliveryKind::Invite => NoisePayloadType::GroupInvite,
                    DeliveryKind::KeyUpdate => NoisePayloadType::GroupKeyUpdate,
                };
                let packet = self.nostr_state_packet(kind, &signed, &to);
                out.nostr.push(NostrSend { to, packet, receipt: Some(receipt) });
            }
        }
    }

    /// After the prune, like [`Self::reoffer_on_mesh`].
    fn outbox_over_nostr(&mut self, out: &mut Ingest) {
        let entries = self.groups.book.outbox.entries().to_vec();
        for entry in entries {
            let Some(group) = self.groups.book.group(&entry.group_id).cloned() else { continue };
            for fp in &entry.pending {
                let Some(to) = group.member(fp).and_then(|m| self.member_nostr(m)) else { continue };
                let receipt = NostrReceipt::Message {
                    group_id: entry.group_id,
                    message_id: entry.message_id.clone(),
                    member: *fp,
                };
                if !self.groups.in_flight.insert(receipt.clone()) {
                    continue;
                }
                let packet = self.nostr_packet(MessageType::GroupMessage, entry.payload.clone(), &to);
                out.nostr.push(NostrSend { to, packet, receipt: Some(receipt) });
            }
        }
    }
}

#[cfg(test)]
#[path = "nostr_route_tests.rs"]
mod tests;
