//! Blocking a mesh peer, as iOS `CommandProcessor.blockPeer`: their courier
//! envelopes are dropped from then on, and the public lines of theirs we
//! carry are purged once, so sync stops handing them out (iOS
//! `purgeArchivedPublicMessages`). Lines they send later are carried again,
//! as on iOS, which purges only at block time.

use crate::router::MeshRouter;
use std::collections::HashSet;
use witchat_protocol::constants::SENDER_ID_SIZE;
use witchat_protocol::PeerId;

impl MeshRouter {
    /// Replace the blocked fingerprints. True when the purge removed carried
    /// public lines, so the caller can save the archive at once: a restart
    /// before the next save would restore them.
    pub fn set_blocked(&mut self, fingerprints: impl IntoIterator<Item = String>) -> bool {
        let blocked: HashSet<String> = fingerprints.into_iter().collect();
        let senders: HashSet<[u8; SENDER_ID_SIZE]> =
            blocked.iter().filter(|fp| !self.courier.blocked.contains(*fp)).filter_map(|fp| sender_id_of(fp)).collect();
        self.courier.blocked = blocked;
        let purged = self.gossip.remove_public_from(&senders);
        if purged {
            tracing::info!(senders = senders.len(), "block: purged carried public lines");
        }
        purged
    }
}

/// A mesh peer id is the first 8 bytes of the fingerprint, so this also
/// finds lines from a blocked peer who is no longer in range.
fn sender_id_of(fingerprint: &str) -> Option<[u8; SENDER_ID_SIZE]> {
    PeerId::from_hex(fingerprint.get(..SENDER_ID_SIZE * 2)?).routing_bytes()
}

#[cfg(test)]
#[path = "block_tests.rs"]
mod tests;
