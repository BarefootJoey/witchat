//! Signed group state arriving over a Noise session or Nostr (iOS `applyGroupState`)
//! and key-sync requests from members (iOS `handleGroupKeySyncRequest`).

use super::model::{name_is_valid, Group};
use super::DeliveryKind;
use super::StateFrom;
use crate::events::MeshEvent;
use crate::router::{Ingest, MeshRouter};
use witchat_crypto::group::{verify_key_sync, verify_state};
use witchat_protocol::group::{GroupKeySyncRequest, GroupStatePayload};

impl MeshRouter {
    /// A `0x06` invite, or a `0x07` key update or key-sync request.
    pub(crate) fn on_group_state(&mut self, sender: &StateFrom, body: &[u8], invite: bool, out: &mut Ingest) {
        if !self.groups_enabled() {
            tracing::debug!(from = %sender, "groups: off (no OS keystore); state ignored");
            return;
        }
        if !invite {
            if let Some(request) = GroupKeySyncRequest::decode(body) {
                self.on_key_sync_request(sender, &request, out);
                return;
            }
        }
        let Some(state) = GroupStatePayload::decode(body) else {
            tracing::warn!(from = %sender, "groups: malformed group state");
            return;
        };
        if let Some(group) = self.accept_state(sender, &state) {
            self.store_state(sender, state, group, out);
        }
    }

    /// Every check iOS makes before a state may touch the store. Returns the
    /// group as stored now, if any, wrapped so a refusal is `None`.
    fn accept_state(&self, sender: &StateFrom, state: &GroupStatePayload) -> Option<Option<Group>> {
        let existing = self.groups.book.group(&state.group_id).cloned();
        let Some(from) = self.state_sender(sender, existing.as_ref()) else {
            tracing::warn!(from = %sender, "groups: state without a proven sender");
            return None;
        };
        // An existing group takes state only from an admin it already lists;
        // a new invite from its creator or a co-admin it lists itself.
        let admins = existing.as_ref().map(Group::all_admins);
        let authorized = match &admins {
            Some(admins) => admins.contains(&from),
            None => from == state.creator || state.admins.contains(&from),
        };
        if from != state.signer || !authorized {
            tracing::warn!(from = %sender, "groups: state from an unauthorized sender");
            return None;
        }
        if self.is_blocked_fingerprint(&from) {
            tracing::warn!(from = %sender, "groups: state from a blocked sender");
            return None;
        }
        if !name_is_valid(&state.name) {
            tracing::warn!(from = %sender, bytes = state.name.len(), "groups: state with an invalid name");
            return None;
        }
        let pinned = match &existing {
            Some(group) => match group.member(&state.signer) {
                Some(signer) => Some(signer.signing_key),
                None => {
                    tracing::warn!(from = %sender, "groups: signer missing from the stored roster");
                    return None;
                }
            },
            None => None,
        };
        if !verify_state(state, admins.as_deref(), pinned.as_ref()) {
            tracing::warn!(from = %sender, "groups: state signature does not verify");
            return None;
        }
        if let Some(group) = &existing {
            self.supersedes(group, state).then_some(())?;
        }
        Some(existing)
    }

    /// For a group we hold: the same creator (fingerprint and key), never an
    /// older epoch, and at an equal epoch with another key the
    /// lexicographically smaller key wins, so concurrent co-admin rotations
    /// converge on every device whatever the arrival order.
    fn supersedes(&self, group: &Group, state: &GroupStatePayload) -> bool {
        if !group.has_same_creator(&Group::from_state(state)) {
            tracing::warn!("groups: state claims another creator for a known group");
            return false;
        }
        if state.epoch < group.epoch {
            tracing::warn!(epoch = state.epoch, held = group.epoch, "groups: stale group state");
            return false;
        }
        let held = self.groups.book.key(&group.group_id);
        if state.epoch == group.epoch && held.is_some_and(|k| state.key > *k) {
            tracing::info!(epoch = state.epoch, "groups: losing concurrent rotation dropped");
            return false;
        }
        true
    }

    fn store_state(&mut self, sender: &StateFrom, state: GroupStatePayload, existing: Option<Group>, out: &mut Ingest) {
        let me = self.my_fingerprint();
        let from = state.signer;
        // A signed roster without us is our removal.
        if !state.members.iter().any(|m| m.fingerprint == me) {
            if let Some(group) = existing {
                self.groups.book.remove(&group.group_id, Some(state.epoch));
                self.clear_group_buffers(&group.group_id);
                tracing::info!(from = %sender, "groups: removed from a group");
                out.events.push(MeshEvent::GroupRemoved { group_id: group.group_id, name: group.name });
                self.groups_changed(out);
            }
            return;
        }
        let mut group = Group::from_state(&state);
        group.name = state.name.trim().to_string();
        if !self.groups.book.upsert(group.clone(), state.key) {
            tracing::warn!(from = %sender, "groups: store refused the group state");
            return;
        }
        if group.is_admin(&me) {
            self.groups.book.clear_pending(&group.group_id, &from);
        } else {
            self.groups.book.clear_all_pending(&group.group_id);
        }
        self.groups.last_key_sync.retain(|(g, _), _| *g != group.group_id);
        match existing {
            None => {
                let inviter =
                    group.creator_member().map(|m| m.nickname.clone()).unwrap_or_else(|| self.state_nickname(sender));
                tracing::info!(from = %sender, "groups: joined a group");
                out.events.push(MeshEvent::GroupJoined { group_id: group.group_id, name: group.name.clone(), inviter });
            }
            Some(old) if state.epoch > old.epoch => {
                tracing::info!(epoch = state.epoch, "groups: group rotated");
            }
            Some(_) => {}
        }
        self.groups_changed(out);
        self.adopt_awaiting(&group.group_id);
        self.drain_group_buffer(&group.group_id, out);
    }

    /// iOS `handleGroupKeySyncRequest`: an admin answers a member whose
    /// session proves the requesting fingerprint and whose roster key signed
    /// the request, with the current state (as an invite if one is owed).
    fn on_key_sync_request(&mut self, sender: &StateFrom, request: &GroupKeySyncRequest, out: &mut Ingest) {
        let me = self.my_fingerprint();
        let Some(group) = self.groups.book.group(&request.group_id).filter(|g| g.is_admin(&me)).cloned() else {
            return;
        };
        let member = self
            .request_sender(sender, &group)
            .filter(|fp| *fp == request.requester && !self.is_blocked_fingerprint(fp))
            .and_then(|fp| group.member(&fp).cloned())
            .filter(|m| verify_key_sync(request, &m.signing_key));
        let Some(member) = member else {
            tracing::warn!(from = %sender, "groups: unauthorized or unverified key-sync request");
            return;
        };
        if group.epoch < request.current_epoch {
            return;
        }
        let kind =
            self.groups.book.pending(&group.group_id, &member.fingerprint).map_or(DeliveryKind::KeyUpdate, |p| p.kind);
        let peer = self.connected_peer(&member.fingerprint);
        self.deliver_state(&group, &member.fingerprint, peer.as_ref(), kind, out);
        self.groups_changed(out);
    }
}
