//! Transitive verification ("vouching"), as iOS v2.1.3 `ChatVouchCoordinator`:
//! when a session comes up with a peer we verified, we attest, over that
//! session, to up to 16 other identities we verified, at most once a day per
//! peer. We accept attestations only from peers we verified, signed by their
//! session-proven (else announced) key, inside a 30-day window. A peer with a
//! valid vouch and no verification of ours is "vouched".

pub mod book;

use crate::events::MeshEvent;
use crate::router::{Ingest, MeshRouter};
use std::collections::HashMap;
use witchat_crypto::vouch::{is_signing_key, sign_vouch, verify_vouch};
use witchat_protocol::packet::now_millis;
use witchat_protocol::vouch::{decode_batch, encode_batch, MAX_BATCH};
use witchat_protocol::{fingerprint_hex, hexutil, NoisePayloadType, PeerCapabilities, PeerId};

pub use book::{most_recently_verified, VouchBook, VouchRecord};

/// iOS `batchInterval`: one batch per peer per day.
pub const BATCH_INTERVAL_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Default)]
pub struct VouchState {
    /// Fingerprints the user verified, with when (ms, 0 if unknown).
    verified: HashMap<String, u64>,
    book: VouchBook,
}

impl MeshRouter {
    /// Load what the app keeps: who the user verified, and the book.
    pub fn set_trust(&mut self, verified: Vec<(String, u64)>, book: VouchBook) {
        self.vouch.verified = verified.into_iter().collect();
        self.vouch.book = book;
    }

    /// The user's verified set changed. A newly verified fingerprint runs a
    /// vouch pass over the peers we can reach (iOS
    /// `vouchToConnectedVerifiedPeers`).
    pub fn set_verified(&mut self, verified: Vec<(String, u64)>) -> Ingest {
        let verified: HashMap<String, u64> = verified.into_iter().collect();
        let added = verified.keys().any(|fp| !self.vouch.verified.contains_key(fp));
        self.vouch.verified = verified;
        let mut out = Ingest::default();
        if added {
            let connected: Vec<PeerId> = self.peers.list().into_iter().filter(|p| p.connected).map(|p| p.id).collect();
            let sent = connected.iter().filter(|peer| self.attempt_vouch(peer, &mut out)).count();
            if sent > 0 {
                tracing::info!(peers = sent, "vouch: verify-triggered pass");
            }
        }
        out
    }

    pub fn vouch_book(&self) -> &VouchBook {
        &self.vouch.book
    }

    /// Whether the user's verified peers vouch for `fingerprint`.
    pub fn is_vouched(&self, fingerprint: &str) -> bool {
        self.vouch.book.is_vouched(fingerprint, now_millis(), &self.vouch.verified)
    }

    /// iOS `attemptVouch`, the policy every trigger shares. True when a batch
    /// went out. Without a session it starts one and sends nothing: the batch
    /// goes when the session comes up, as iOS queues it behind the handshake.
    pub(crate) fn attempt_vouch(&mut self, peer: &PeerId, out: &mut Ingest) -> bool {
        let Some(fingerprint) = self.peer_fingerprint(peer) else { return false };
        if !self.vouch.verified.contains_key(&fingerprint) {
            return false;
        }
        // The vouch bit rides the announce, which can trail the session:
        // only a non-empty set without it rules the peer out.
        let caps = self.peers.get(peer).and_then(|p| p.capabilities).unwrap_or_default();
        if caps.raw != 0 && !caps.contains(PeerCapabilities::VOUCH) {
            tracing::debug!(peer = %peer.hex, "vouch: peer does not take vouches");
            return false;
        }
        let now = now_millis();
        let last_sent = self.vouch.book.batch_sent.get(&fingerprint).copied();
        if !batch_due(last_sent, now) {
            let mins_ago = last_sent.map(|at| now.saturating_sub(at) / 60_000);
            tracing::debug!(peer = %peer.hex, ?mins_ago, "vouch: batch already sent within a day");
            return false;
        }
        let attestations: Vec<_> = most_recently_verified(&self.vouch.verified, MAX_BATCH, &fingerprint)
            .iter()
            .filter_map(|candidate| {
                let fp = <[u8; 32]>::try_from(hexutil::decode(candidate).ok()?).ok()?;
                let key = <[u8; 32]>::try_from(self.signing_key_for(candidate)?).ok()?;
                Some(sign_vouch(fp, key, now, self.identity.signing_key()))
            })
            .collect();
        let Some(payload) = encode_batch(&attestations) else {
            tracing::debug!(peer = %peer.hex, "vouch: nobody else verified to vouch for");
            return false;
        };
        if !self.sessions.is_ready(peer) {
            tracing::debug!(peer = %peer.hex, "vouch: waiting for a session");
            out.outbox.extend(self.ensure_session(peer));
            return false;
        }
        match self.encrypt_typed(peer, NoisePayloadType::Vouch, &payload) {
            Ok(packet) => {
                out.outbox.push(packet);
                self.vouch.book.batch_sent.insert(fingerprint, now);
                out.events.push(MeshEvent::VouchBook(self.vouch.book.clone()));
                tracing::debug!(peer = %peer.hex, count = attestations.len(), "vouch: sent attestations");
                true
            }
            Err(err) => {
                tracing::warn!(peer = %peer.hex, %err, "vouch: encrypt failed");
                false
            }
        }
    }

    /// iOS `handleVouchPayload`.
    pub(crate) fn on_vouch(&mut self, sender: &PeerId, body: &[u8], out: &mut Ingest) {
        let Some(voucher) = self.peer_fingerprint(sender).filter(|fp| self.vouch.verified.contains_key(fp)) else {
            tracing::debug!(peer = %sender.hex, "vouch: ignoring a batch from an unverified peer");
            return;
        };
        let Some(voucher_key) = self.signing_key_for(&voucher) else {
            tracing::debug!(peer = %sender.hex, "vouch: no signing key for the voucher");
            return;
        };
        let now = now_millis();
        let mut accepted = 0;
        for attestation in decode_batch(body) {
            if !verify_vouch(&attestation, &voucher_key)
                || attestation.is_expired(now)
                || !is_signing_key(&attestation.vouchee_signing_key)
            {
                continue;
            }
            let vouchee = attestation.fingerprint_hex();
            let key_hex = hexutil::encode(&attestation.vouchee_signing_key);
            let bound = self.vouch.book.bound_keys.get(&vouchee).cloned();
            if bound.as_ref().is_some_and(|b| *b != key_hex) {
                tracing::warn!(peer = %sender.hex, "vouch: attested key conflicts with the one a session proved");
                continue;
            }
            if self.vouch.book.record(&vouchee, &voucher, attestation.timestamp_ms, now, &self.vouch.verified) {
                if bound.is_none() {
                    self.vouch.book.bind(&vouchee, &key_hex);
                }
                accepted += 1;
            }
        }
        if accepted > 0 {
            tracing::info!(peer = %sender.hex, accepted, "vouch: accepted");
            out.events.push(MeshEvent::VouchBook(self.vouch.book.clone()));
        }
    }

    /// A session proved `peer` signs with `key` (iOS
    /// `applyAuthenticatedPeerState`).
    pub(crate) fn bind_session_key(&mut self, peer: &PeerId, key: &[u8], out: &mut Ingest) {
        let Some(noise) = self.sessions.get(peer).and_then(|s| s.remote_static()) else { return };
        if key.len() == 32 && self.vouch.book.bind(&fingerprint_hex(&noise), &hexutil::encode(key)) {
            out.events.push(MeshEvent::VouchBook(self.vouch.book.clone()));
        }
    }

    /// The bound key, else the key announced for that fingerprint this run.
    pub(crate) fn signing_key_for(&self, fingerprint: &str) -> Option<Vec<u8>> {
        if let Some(key) = self.vouch.book.bound_keys.get(fingerprint).and_then(|k| hexutil::decode(k).ok()) {
            return Some(key);
        }
        self.peers
            .list()
            .into_iter()
            .find(|p| !p.noise_public_key.is_empty() && fingerprint_hex(&p.noise_public_key) == fingerprint)
            .map(|p| p.signing_public_key)
            .filter(|k| k.len() == 32)
    }
}

/// A peer's next batch is due a full interval after its last one.
fn batch_due(last_sent_ms: Option<u64>, now_ms: u64) -> bool {
    last_sent_ms.is_none_or(|at| now_ms.saturating_sub(at) >= BATCH_INTERVAL_MS)
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
