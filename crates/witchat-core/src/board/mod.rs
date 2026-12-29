//! Mesh boards (iOS `BoardManager` and the `BLEService` board handlers):
//! signed notices pinned to the mesh board or a geohash board, kept on
//! every node until their expiry, deleted by their author's tombstone, and
//! carried to new neighbors by a slow gossip-sync round of their own.

mod store;

pub(crate) use store::BoardStore;
pub use store::{BoardEntry, Ingested};

use crate::events::MeshEvent;
use crate::router::{Ingest, MeshRouter};
use std::time::{Duration, Instant};
use witchat_crypto::board::{sign_post, sign_tombstone, verify_board};
use witchat_crypto::sign_packet;
use witchat_protocol::board::{
    BoardPost, BoardTombstone, BoardWire, CONTENT_MAX_BYTES, GEOHASH_MAX_LEN, MAX_LIFETIME_MS, NICKNAME_MAX_BYTES,
    POST_ID_LEN, URGENT,
};
use witchat_protocol::group::truncate_utf8;
use witchat_protocol::packet::now_millis;
use witchat_protocol::{MessageType, Packet, PeerId, DEFAULT_TTL};

/// iOS `boardSyncIntervalSeconds`: posts are few and live for days.
pub(crate) const ASK_BOARDS_EVERY: Duration = Duration::from_secs(60);
/// iOS `boardCapacity`: most board packets one sync filter describes.
pub(crate) const BOARD_SYNC_CAP: usize = 200;
const GEOHASH_ALPHABET: &str = "0123456789bcdefghjkmnpqrstuvwxyz";

impl MeshRouter {
    /// iOS `handleBoardPost`: a post carries its author's key and signature,
    /// so it verifies without the author around. Invalid, expired or
    /// deleted posts are not relayed.
    pub(crate) fn handle_board(&mut self, sender: &PeerId, packet: &Packet, out: &mut Ingest) {
        let Some(wire) = BoardWire::decode(&packet.payload) else {
            tracing::debug!(sender = %sender.hex, "board: undecodable payload dropped");
            self.drop_packet("board undecodable");
            return;
        };
        if !verify_board(&wire) {
            tracing::debug!(sender = %sender.hex, "board: bad signature dropped");
            self.drop_packet("board signature");
            return;
        }
        let result = self.store_board(wire, packet, out);
        if result == Ingested::Rejected {
            tracing::debug!(sender = %sender.hex, "board: rejected (expired, deleted, or out of bounds)");
            return;
        }
        out.relay = self.maybe_relay(packet);
    }

    /// Store a verified board packet and say what changed.
    fn store_board(&mut self, wire: BoardWire, packet: &Packet, out: &mut Ingest) -> Ingested {
        let before = self.board.revision();
        let arrived = match &wire {
            BoardWire::Post(post) => Some(post.clone()),
            BoardWire::Tombstone(_) => None,
        };
        let result = self.board.ingest(wire, packet, now_millis());
        if result == Ingested::Accepted {
            // Still there after the caps: a real arrival, for alerts.
            if let Some(post) = arrived.filter(|p| self.board.has_post(&p.post_id)) {
                tracing::info!(post = %witchat_protocol::hexutil::encode(&post.post_id), urgent = post.is_urgent(), "board: post stored");
                out.events.push(MeshEvent::BoardArrival(post));
            }
        }
        if self.board.revision() != before {
            out.events.push(MeshEvent::BoardPosts(self.board.posts()));
        }
        result
    }

    /// Sign and send a notice. `geohash` is empty for the mesh board.
    /// The lifetime is clamped to 1 s..=7 days, as iOS `createPost`.
    pub fn post_board(
        &mut self,
        content: &str,
        geohash: &str,
        urgent: bool,
        lifetime: Duration,
    ) -> Result<(Packet, Ingest), String> {
        let content = content.trim();
        if content.is_empty() || content.len() > CONTENT_MAX_BYTES {
            return Err(format!("a notice is 1 to {CONTENT_MAX_BYTES} bytes"));
        }
        let geohash = geohash.to_lowercase();
        if geohash.len() > GEOHASH_MAX_LEN || !geohash.chars().all(|c| GEOHASH_ALPHABET.contains(c)) {
            return Err("not a geohash".into());
        }
        let created_at = now_millis();
        let lifetime_ms = u64::try_from(lifetime.as_millis()).unwrap_or(MAX_LIFETIME_MS).clamp(1_000, MAX_LIFETIME_MS);
        let mut post = BoardPost {
            post_id: random_post_id(),
            geohash,
            content: content.to_string(),
            author_key: [0; 32],
            nickname: truncate_utf8(&self.identity.nickname, NICKNAME_MAX_BYTES).to_string(),
            created_at,
            expires_at: created_at + lifetime_ms,
            flags: if urgent { URGENT } else { 0 },
            signature: [0; 64],
        };
        sign_post(&mut post, self.identity.signing_key());
        self.send_board(BoardWire::Post(post))
    }

    /// Sign and send a tombstone for one of our own posts.
    pub fn delete_board(&mut self, post_id: &[u8; POST_ID_LEN]) -> Result<(Packet, Ingest), String> {
        let own = self.board.post(post_id).is_some_and(|p| p.author_key == self.identity.signing_public());
        if !own {
            return Err("only your own notices can be deleted".into());
        }
        let mut tombstone =
            BoardTombstone { post_id: *post_id, author_key: [0; 32], deleted_at: now_millis(), signature: [0; 64] };
        sign_tombstone(&mut tombstone, self.identity.signing_key());
        self.send_board(BoardWire::Tombstone(tombstone))
    }

    /// iOS `sendBoardPayload`: a signed broadcast, stored here first so it
    /// shows at once and joins sync. The router drops its echo as our own.
    fn send_board(&mut self, wire: BoardWire) -> Result<(Packet, Ingest), String> {
        let mut packet = Packet::new(MessageType::BoardPost as u8, self.identity.sender_id(), wire.encode());
        packet.ttl = DEFAULT_TTL;
        if !sign_packet(&mut packet, self.identity.signing_key()) {
            return Err("could not sign the notice".into());
        }
        let mut out = Ingest::default();
        if self.store_board(wire, &packet, &mut out) == Ingested::Rejected {
            return Err("the notice was refused".into());
        }
        Ok((packet, out))
    }

    /// Whether a post is ours, for the delete control.
    pub fn is_own_board_post(&self, post: &BoardPost) -> bool {
        post.author_key == self.identity.signing_public()
    }

    /// Live posts, for a view opened before any event arrived.
    pub fn board_posts(&self) -> Vec<BoardPost> {
        self.board.posts()
    }

    /// Expiry sweep; call every few seconds. Says when the posts changed.
    pub fn tick_board(&mut self) -> Option<MeshEvent> {
        self.board.prune(now_millis()).then(|| MeshEvent::BoardPosts(self.board.posts()))
    }

    pub(crate) fn maybe_request_board_sync(&mut self, peer: &PeerId) -> Option<Packet> {
        if !crate::gossip::due(&mut self.gossip.asked_boards, &peer.hex, Instant::now(), ASK_BOARDS_EVERY) {
            return None;
        }
        let now_ms = now_millis();
        self.board.prune(now_ms);
        let ask = crate::gossip::ask_boards(self.board.sync_packets().collect());
        self.sync_packet(peer, ask)
    }

    /// Saved posts and tombstones back after a launch. True when the file
    /// should be rewritten because something in it was dropped.
    pub fn restore_board(&mut self, entries: Vec<BoardEntry>) -> bool {
        self.board.restore(entries, now_millis())
    }

    /// Everything to save, once the store changed since the last take.
    pub fn take_board_archive(&mut self) -> Option<Vec<BoardEntry>> {
        self.board.take_archive()
    }

    pub fn mark_board_dirty(&mut self) {
        self.board.mark_dirty();
    }
}

/// 16 random bytes, as iOS `SecRandomCopyBytes`.
fn random_post_id() -> [u8; POST_ID_LEN] {
    rand::random()
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[cfg(test)]
#[path = "bounds_tests.rs"]
mod bounds_tests;
