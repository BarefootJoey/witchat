//! Getting signed state to members over Noise (iOS `deliverState`,
//! `distributeState`, `replayPendingGroupKeyUpdates`) and asking admins for
//! the key we lack (iOS `sendKeySyncRequest`). A delivery stays owed until it
//! goes out on a ready session; a session coming up replays what is owed.

use super::model::Group;
use super::DeliveryKind;
use crate::router::{Ingest, MeshRouter};
use std::time::{Duration, Instant};
use witchat_crypto::group::{sign_key_sync, sign_state};
use witchat_protocol::group::{Fingerprint, KEY_LEN};
use witchat_protocol::packet::now_millis;
use witchat_protocol::{NoisePayloadType, PeerId};

/// iOS `keySyncRequestCooldownSeconds`, per group and admin.
pub(crate) const KEY_SYNC_COOLDOWN: Duration = Duration::from_secs(10);

impl MeshRouter {
    /// iOS `signedStatePayload`: signed as us when we are an admin.
    pub(crate) fn signed_state(&self, group: &Group, key: [u8; KEY_LEN]) -> Option<Vec<u8>> {
        let me = self.my_fingerprint();
        let signer = if group.is_admin(&me) { me } else { group.creator };
        sign_state(group.to_state(key, signer), self.identity.signing_key())?.encode()
    }

    /// iOS `distributeState`: to every member but us and `excluding`.
    pub(crate) fn distribute_state(&mut self, group: &Group, excluding: Option<&Fingerprint>, out: &mut Ingest) {
        let me = self.my_fingerprint();
        for member in &group.members {
            if member.fingerprint == me || excluding == Some(&member.fingerprint) {
                continue;
            }
            let peer = self.connected_peer(&member.fingerprint);
            self.deliver_state(group, &member.fingerprint, peer.as_ref(), DeliveryKind::KeyUpdate, out);
        }
    }

    /// iOS `deliverState`, mesh only: owe `member` the state, send it now if
    /// its session is ready (then it is paid), else start a handshake and let
    /// the session replay it.
    pub(crate) fn deliver_state(
        &mut self,
        group: &Group,
        member: &Fingerprint,
        peer: Option<&PeerId>,
        kind: DeliveryKind,
        out: &mut Ingest,
    ) {
        self.groups.book.record_pending(&group.group_id, member, kind, group.epoch);
        let Some(owed) = self.groups.book.pending(&group.group_id, member) else { return };
        let Some(peer) = peer else { return };
        if !self.sessions.is_ready(peer) {
            out.outbox.extend(self.ensure_session(peer));
            return;
        }
        // iOS `isAuthenticatedMeshSessionReady`: the session must prove this member.
        if self.session_fingerprint(peer) == Some(*member) && self.send_state(group, peer, owed.kind, out) {
            self.groups.book.clear_pending(&group.group_id, member);
        }
    }

    fn send_state(&mut self, group: &Group, peer: &PeerId, kind: DeliveryKind, out: &mut Ingest) -> bool {
        let Some(key) = self.groups.book.key(&group.group_id).copied() else { return false };
        let Some(payload) = self.signed_state(group, key) else { return false };
        let typ = match kind {
            DeliveryKind::Invite => NoisePayloadType::GroupInvite,
            DeliveryKind::KeyUpdate => NoisePayloadType::GroupKeyUpdate,
        };
        match self.encrypt_typed(peer, typ, &payload) {
            Ok(packet) => {
                tracing::info!(peer = %peer.hex, ?kind, epoch = group.epoch, "groups: sent state");
                out.outbox.push(packet);
                true
            }
            Err(err) => {
                tracing::warn!(peer = %peer.hex, %err, "groups: state encrypt failed");
                false
            }
        }
    }

    /// iOS `replayPendingGroupKeyUpdates`, on a ready session: pay what we
    /// owe this member, then ask it for keys if it is an admin of a group
    /// whose newer messages we are holding.
    pub(crate) fn replay_group_deliveries(&mut self, peer: &PeerId, out: &mut Ingest) {
        let Some(fp) = self.session_fingerprint(peer).filter(|fp| !self.is_blocked_fingerprint(fp)) else { return };
        let me = self.my_fingerprint();
        let mut changed = false;
        for (group_id, owed) in self.groups.book.pending_for(&fp) {
            let Some(group) = self.groups.book.group(&group_id).cloned() else { continue };
            if group.is_admin(&me) && self.send_state(&group, peer, owed.kind, out) {
                self.groups.book.clear_pending(&group_id, &fp);
                changed = true;
            }
        }
        if changed {
            self.groups_changed(out);
        }
        if fp == me {
            return;
        }
        for (group_id, observed) in self.awaiting_keys() {
            if let Some(group) = self.groups.book.group(&group_id).filter(|g| g.is_admin(&fp)).cloned() {
                self.send_key_sync(&group, observed, &fp, Some(peer), true, out);
            }
        }
    }

    /// iOS `requestGroupKeySyncIfPossible`: every other admin in range.
    pub(crate) fn request_key_sync(&mut self, group: &Group, observed: u32, out: &mut Ingest) {
        let me = self.my_fingerprint();
        for admin in group.all_admins().into_iter().filter(|a| *a != me) {
            let peer = self.connected_peer(&admin);
            self.send_key_sync(group, observed, &admin, peer.as_ref(), false, out);
        }
    }

    /// iOS `sendKeySyncRequest`. Without a ready session the request waits
    /// for the handshake, which replays it. It also goes
    /// over Nostr when the admin's key is known.
    fn send_key_sync(
        &mut self,
        group: &Group,
        observed: u32,
        admin: &Fingerprint,
        peer: Option<&PeerId>,
        bypass_cooldown: bool,
        out: &mut Ingest,
    ) {
        let nostr_to = group.member(admin).and_then(|m| self.member_nostr(m));
        if (peer.is_none() && nostr_to.is_none()) || self.is_blocked_fingerprint(admin) {
            return;
        }
        let now = Instant::now();
        let slot = (group.group_id, *admin);
        if !bypass_cooldown
            && self.groups.last_key_sync.get(&slot).is_some_and(|at| now.duration_since(*at) < KEY_SYNC_COOLDOWN)
        {
            return;
        }
        self.groups.last_key_sync.insert(slot, now);
        let me = self.my_fingerprint();
        let request =
            sign_key_sync(group.group_id, group.epoch, observed, me, now_millis(), self.identity.signing_key());
        if let Some(to) = nostr_to {
            let packet = self.nostr_state_packet(NoisePayloadType::GroupKeyUpdate, &request.encode(), &to);
            out.nostr.push(super::NostrSend { to, packet, receipt: None });
        }
        let Some(peer) = peer else { return };
        if !self.sessions.is_ready(peer) {
            out.outbox.extend(self.ensure_session(peer));
            return;
        }
        match self.encrypt_typed(peer, NoisePayloadType::GroupKeyUpdate, &request.encode()) {
            Ok(packet) => {
                tracing::info!(peer = %peer.hex, epoch = group.epoch, observed, "groups: asked an admin for the key");
                out.outbox.push(packet);
            }
            Err(err) => tracing::warn!(peer = %peer.hex, %err, "groups: key-sync encrypt failed"),
        }
    }
}
