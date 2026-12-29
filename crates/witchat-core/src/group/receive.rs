//! Opening sealed group messages as a member (iOS
//! `handleGroupMessagePayload`). A message for a newer epoch, or one our key
//! cannot open, waits up to 60 s for the key while we ask an admin for it.

use crate::events::{ChatLine, MeshEvent};
use crate::router::{Ingest, MeshRouter};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use witchat_crypto::group::{open_message, GroupCryptoError};
use witchat_protocol::group::{GroupId, GroupMessageEnvelope};
use witchat_protocol::packet::now_millis;
use witchat_protocol::PeerId;

/// iOS `bufferedMessageTTLSeconds`, `maxBufferedMessagesPerGroup`,
/// `maxBufferedPayloadBytes`.
pub(crate) const BUFFER_TTL: Duration = Duration::from_secs(60);
pub(crate) const BUFFER_PER_GROUP: usize = 32;
pub(crate) const BUFFER_MAX_PAYLOAD: usize = 65_536;
/// Message ids remembered so a copy by mesh and another by Nostr show once.
const SEEN_IDS: usize = 1024;

#[derive(Debug, Clone)]
pub(super) struct Buffered {
    pub(super) payload: Vec<u8>,
    pub(super) timestamp_ms: u64,
    pub(super) received: Instant,
    pub(super) epoch: u32,
}

#[derive(Debug, Default)]
pub(crate) struct Buffers {
    pub(super) by_group: HashMap<GroupId, Vec<Buffered>>,
    /// True while buffered messages are replayed, so a failure then is not
    /// buffered again (iOS `isDrainingBufferedMessages`).
    draining: bool,
    /// iOS `messagesAwaitingInvite`: from Nostr, for a group we do not hold
    /// yet (the invite may be a moment behind), 32 in all.
    pub(super) awaiting: Vec<(GroupId, Buffered)>,
    /// Shown messages, newest last.
    seen: VecDeque<(GroupId, String)>,
}

impl MeshRouter {
    /// Opened and shown, or buffered for a key, or dropped: stale epochs,
    /// senders missing from the roster, our own echo, blocked members, and
    /// silent crew telemetry, which has no view here yet.
    pub(crate) fn open_group_message(&mut self, payload: &[u8], timestamp_ms: u64, out: &mut Ingest) {
        self.prune_group_buffers(Instant::now());
        let Some(envelope) = GroupMessageEnvelope::decode(payload) else { return };
        let Some(group) = self.groups.book.group(&envelope.group_id).cloned() else { return };
        if envelope.epoch < group.epoch {
            tracing::debug!(epoch = envelope.epoch, held = group.epoch, "groups: stale group message dropped");
            return;
        }
        let Some(key) = self.groups.book.key(&group.group_id).copied() else { return };
        let opened = if envelope.epoch > group.epoch {
            Err(GroupCryptoError::Decryption)
        } else {
            open_message(&envelope, &key)
        };
        let opened = match opened {
            Ok(opened) => opened,
            Err(GroupCryptoError::Decryption) => {
                if !self.groups.receive.draining {
                    tracing::info!(epoch = envelope.epoch, held = group.epoch, "groups: holding a message for its key");
                    self.buffer_group_message(group.group_id, payload, timestamp_ms, envelope.epoch);
                    self.request_key_sync(&group, envelope.epoch, out);
                }
                return;
            }
            Err(err) => {
                tracing::debug!(%err, "groups: group message refused");
                return;
            }
        };
        // Key possession is not authorship: the sender must be in the roster.
        let Some(member) = group.member_with_signing_key(&opened.sender_signing_key).cloned() else {
            tracing::warn!("groups: message from a sender not in the roster");
            return;
        };
        if opened.sender_signing_key == self.identity.signing_public()
            || self.is_blocked_fingerprint(&member.fingerprint)
        {
            return;
        }
        if let Some(pubkey) = opened.sender_nostr_pubkey {
            if self.groups.book.record_verified_nostr(&group.group_id, &member, pubkey) {
                self.groups_changed(out);
            }
        }
        let telemetry = opened.crew_location.is_some() || opened.crew_check_in.is_some();
        if telemetry && opened.content.trim().is_empty() {
            return;
        }
        let seen = (group.group_id, opened.message_id.clone());
        if self.groups.receive.seen.contains(&seen) {
            return;
        }
        if self.groups.receive.seen.len() >= SEEN_IDS {
            self.groups.receive.seen.pop_front();
        }
        self.groups.receive.seen.push_back(seen);
        let from = if member.nickname.is_empty() { opened.sender_nickname } else { member.nickname };
        out.events.push(MeshEvent::GroupMessage {
            group_id: group.group_id,
            line: ChatLine {
                id: opened.message_id,
                from,
                peer_id: PeerId::from_routing_bytes(&member.fingerprint[..8]),
                content: opened.content,
                // The signed inner time, clamped so a future-dated message
                // cannot pin itself to the bottom of the thread.
                timestamp_ms: opened.timestamp_ms.min(now_millis()),
                is_self: false,
                is_private: true,
            },
        });
    }

    /// iOS `handleGroupMessagePayload(viaNostr: true)`: a message for a group
    /// we do not hold (and were not removed from) waits for its invite.
    pub(crate) fn open_group_message_from_nostr(&mut self, payload: &[u8], timestamp_ms: u64, out: &mut Ingest) {
        let Some(envelope) = GroupMessageEnvelope::decode(payload) else { return };
        let book = &self.groups.book;
        if book.group(&envelope.group_id).is_some() {
            self.open_group_message(payload, timestamp_ms, out);
            return;
        }
        if payload.len() > BUFFER_MAX_PAYLOAD || book.is_removed(&envelope.group_id, envelope.epoch) {
            return;
        }
        let now = Instant::now();
        let awaiting = &mut self.groups.receive.awaiting;
        awaiting.retain(|(_, b)| now.duration_since(b.received) <= BUFFER_TTL);
        if awaiting.iter().any(|(_, b)| b.payload == payload) {
            return;
        }
        if awaiting.len() >= BUFFER_PER_GROUP {
            awaiting.remove(0);
        }
        let held = Buffered { payload: payload.to_vec(), timestamp_ms, received: now, epoch: envelope.epoch };
        awaiting.push((envelope.group_id, held));
    }

    /// iOS `drainMessagesAwaitingMembership`, once we hold the group: its
    /// waiting messages join the group's buffer, which is drained next.
    pub(crate) fn adopt_awaiting(&mut self, group_id: &GroupId) {
        let receive = &mut self.groups.receive;
        let (mine, rest): (Vec<_>, Vec<_>) = receive.awaiting.drain(..).partition(|(g, _)| g == group_id);
        receive.awaiting = rest;
        if !mine.is_empty() {
            receive.by_group.entry(*group_id).or_default().extend(mine.into_iter().map(|(_, b)| b));
        }
    }

    fn buffer_group_message(&mut self, group_id: GroupId, payload: &[u8], timestamp_ms: u64, epoch: u32) {
        if payload.len() > BUFFER_MAX_PAYLOAD {
            return;
        }
        let queue = self.groups.receive.by_group.entry(group_id).or_default();
        if queue.iter().any(|b| b.payload == payload) {
            return;
        }
        if queue.len() >= BUFFER_PER_GROUP {
            queue.drain(..=queue.len() - BUFFER_PER_GROUP);
        }
        queue.push(Buffered { payload: payload.to_vec(), timestamp_ms, received: Instant::now(), epoch });
    }

    fn prune_group_buffers(&mut self, now: Instant) {
        self.groups.receive.by_group.retain(|_, queue| {
            queue.retain(|b| now.duration_since(b.received) <= BUFFER_TTL);
            !queue.is_empty()
        });
    }

    /// iOS `drainBufferedGroupMessages`, after the group's state changed:
    /// open what matches the new epoch, keep what is newer still.
    pub(crate) fn drain_group_buffer(&mut self, group_id: &GroupId, out: &mut Ingest) {
        if self.groups.receive.draining {
            return;
        }
        self.prune_group_buffers(Instant::now());
        let Some(epoch) = self.groups.book.group(group_id).map(|g| g.epoch) else { return };
        let Some(queue) = self.groups.receive.by_group.remove(group_id) else { return };
        let (ready, waiting): (Vec<_>, Vec<_>) =
            queue.into_iter().filter(|b| b.epoch >= epoch).partition(|b| b.epoch == epoch);
        if !waiting.is_empty() {
            self.groups.receive.by_group.insert(*group_id, waiting);
        }
        self.groups.receive.draining = true;
        for entry in ready {
            self.open_group_message(&entry.payload, entry.timestamp_ms, out);
        }
        self.groups.receive.draining = false;
    }

    /// Groups with held messages, and the newest epoch seen in each.
    pub(crate) fn awaiting_keys(&mut self) -> Vec<(GroupId, u32)> {
        self.prune_group_buffers(Instant::now());
        self.groups
            .receive
            .by_group
            .iter()
            .filter_map(|(g, queue)| Some((*g, queue.iter().map(|b| b.epoch).max()?)))
            .collect()
    }

    pub(crate) fn clear_group_buffers(&mut self, group_id: &GroupId) {
        self.groups.receive.by_group.remove(group_id);
        self.groups.last_key_sync.retain(|(g, _), _| g != group_id);
    }
}
