//! Private groups over the mesh, as iOS v2.1.3 `ChatGroupCoordinator` and
//! `GroupStore`. Every node carries sealed `0x25` group messages like public
//! chat (validated framing, gossip backfill for 6 h, relay) whether or not it
//! is a member; members open them. Signed group state travels inside Noise
//! sessions: invites (`0x06`), and key updates and key-sync requests (`0x07`).
//! Messages carry our signed Nostr key, and members learn each other's from
//! them; delivery over Nostr is not here yet.

mod apply;
pub mod book;
mod commands;
mod deliver;
pub mod model;
mod nostr_route;
pub mod outbox;
mod receive;

use crate::router::{Ingest, MeshRouter};
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use witchat_protocol::group::{Fingerprint, GroupId, GroupMessageEnvelope, NostrBinding};
use witchat_protocol::packet::now_millis;
use witchat_protocol::{Packet, PeerId};

pub use book::{DeliveryKind, GroupBook, PendingDelivery, StoredGroups};
pub use commands::GroupError;
pub use model::Group;
pub(crate) use nostr_route::StateFrom;
pub use nostr_route::{NostrReceipt, NostrSend};

/// iOS `bleMaxTimestampSkewMs`: how far ahead of our clock a broadcast may be.
pub(crate) const MAX_FUTURE_MS: u64 = 120_000;

#[derive(Debug, Default)]
pub struct GroupState {
    /// Off until the app can keep group keys sealed (iOS keeps them in the
    /// Keychain). Off: no bit 3, incoming state is ignored, nothing is created.
    enabled: bool,
    pub(crate) book: GroupBook,
    pub(crate) receive: receive::Buffers,
    /// iOS `lastKeySyncRequestAt`, keyed by group and admin.
    last_key_sync: HashMap<(GroupId, Fingerprint), Instant>,
    /// Our Nostr key, signed both ways, for every message we seal.
    nostr: Option<NostrBinding>,
    /// Favorites' Nostr keys, by fingerprint, from the app.
    nostr_contacts: HashMap<Fingerprint, [u8; 32]>,
    /// Sends a relay has not answered yet.
    in_flight: HashSet<NostrReceipt>,
    /// The outbox changed outside a flush (a send queued a message).
    outbox_dirty: bool,
}

impl MeshRouter {
    /// Turn groups on with what the app kept (see [`GroupBook::from_stored`]).
    /// Only with an OS keystore: a key that cannot be sealed is never kept.
    /// A panic wipe replaces the router, which drops groups and keys with it.
    pub fn enable_groups(&mut self, book: GroupBook) {
        self.groups.enabled = true;
        self.groups.book = book;
    }

    /// Our Nostr identity, once the app has it: `schnorr_signature` is the
    /// Nostr key's signature over [`witchat_crypto::group_nostr::schnorr_digest`]
    /// of our signing key and `pubkey`. Our roster entries take the key, as
    /// iOS `refreshMemberNostrRoutingFromFavorites` does for us. Refused when
    /// the signature does not verify.
    pub fn set_group_nostr(&mut self, pubkey: [u8; 32], schnorr_signature: [u8; 64]) -> Result<Ingest, GroupError> {
        let binding = witchat_crypto::group_nostr::binding(self.identity.signing_key(), pubkey, schnorr_signature)
            .ok_or(GroupError::Failed)?;
        self.groups.nostr = Some(binding);
        let mut out = Ingest::default();
        if self.groups.book.set_member_nostr(&self.my_fingerprint(), pubkey) {
            self.groups_changed(&mut out);
        }
        Ok(out)
    }

    pub(crate) fn group_nostr(&self) -> Option<&NostrBinding> {
        self.groups.nostr.as_ref()
    }

    pub fn groups_enabled(&self) -> bool {
        self.groups.enabled
    }

    pub fn group_book(&self) -> &GroupBook {
        &self.groups.book
    }

    /// iOS `handleGroupMessage`: the outer packet is unsigned (the sender's
    /// signature is inside the ciphertext), so only the framing and age are
    /// checked before it is carried. A packet that fails is neither kept for
    /// sync nor relayed. A member then opens it.
    pub(crate) fn handle_group_message(&mut self, sender: &PeerId, packet: &Packet, out: &mut Ingest) {
        if !carriable(packet, now_millis()) {
            tracing::debug!(sender = %sender.hex, bytes = packet.payload.len(), "drop: group message not carriable");
            self.drop_packet("group message refused");
            return;
        }
        self.remember_public(packet);
        out.relay = self.maybe_relay(packet);
        self.open_group_message(&packet.payload, packet.timestamp, out);
    }

    pub(crate) fn my_fingerprint(&self) -> Fingerprint {
        fingerprint_of(&self.identity.noise_public())
    }

    /// The fingerprint a live Noise session proved for `peer`.
    pub(crate) fn session_fingerprint(&self, peer: &PeerId) -> Option<Fingerprint> {
        self.sessions.get(peer).and_then(|s| s.remote_static()).map(|key| fingerprint_of(&key))
    }

    /// iOS `connectedPeerID(forFingerprint:)`: the short id is the first 8
    /// bytes of the fingerprint; the peer must be linked and announce that key.
    pub(crate) fn connected_peer(&self, fingerprint: &Fingerprint) -> Option<PeerId> {
        let id = PeerId::from_routing_bytes(&fingerprint[..8])?;
        let peer = self.peers.get(&id)?;
        (peer.connected && fingerprint_of(&peer.noise_public_key) == *fingerprint).then_some(id)
    }

    pub(crate) fn is_blocked_fingerprint(&self, fingerprint: &Fingerprint) -> bool {
        self.courier.blocked.contains(&witchat_protocol::hexutil::encode(fingerprint))
    }

    fn groups_changed(&self, out: &mut Ingest) {
        out.events.push(crate::events::MeshEvent::Groups(self.groups.book.clone()));
    }
}

fn fingerprint_of(noise_public_key: &[u8]) -> Fingerprint {
    use sha2::{Digest, Sha256};
    Sha256::digest(noise_public_key).into()
}

/// Broadcast, inside the 6 h window and not over 2 min ahead, with an
/// envelope whose ciphertext holds more than a tag.
fn carriable(packet: &Packet, now_ms: u64) -> bool {
    crate::gossip::Gossip::broadcast(packet)
        && !packet.payload.is_empty()
        && packet.timestamp <= now_ms.saturating_add(MAX_FUTURE_MS)
        && now_ms.saturating_sub(packet.timestamp) <= crate::public_message::PUBLIC_MESSAGE_MAX_AGE_MS
        && GroupMessageEnvelope::decode(&packet.payload).is_some_and(|e| e.has_body())
}

#[cfg(test)]
#[path = "carry_tests.rs"]
mod carry_tests;

#[cfg(test)]
mod test_support;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[cfg(test)]
#[path = "rules_tests.rs"]
mod rules_tests;

#[cfg(test)]
#[path = "nostr_tests.rs"]
mod nostr_tests;

#[cfg(test)]
#[path = "bounds_tests.rs"]
mod bounds_tests;

#[cfg(test)]
#[path = "telemetry_tests.rs"]
mod telemetry_tests;
