//! The board store (iOS `BoardStore`): live posts until their author's
//! expiry, and tombstones until the deleted post's original expiry so the
//! delete keeps outrunning stale copies. It holds the signed packets
//! themselves, which gossip sync replays and the app saves. Time is passed
//! in, so nothing here reads a clock.

use witchat_protocol::board::{BoardPost, BoardTombstone, BoardWire, MAX_LIFETIME_MS, POST_ID_LEN};
use witchat_protocol::{MessageType, Packet};

/// iOS `BoardStore.Limits`.
pub(crate) const MAX_POSTS: usize = 200;
pub(crate) const MAX_POSTS_PER_AUTHOR: usize = 5;
/// A tombstone for a post we never saw: its expiry is unknown, so it is
/// kept as long as any post could live.
const ORPHAN_TOMBSTONE_LIFETIME_MS: u64 = MAX_LIFETIME_MS;
pub(crate) const MAX_ORPHAN_TOMBSTONES: usize = 100;
pub(crate) const MAX_ORPHAN_TOMBSTONES_PER_AUTHOR: usize = 5;
/// Allowance for clock skew when judging a received timestamp.
pub(crate) const CLOCK_SKEW_MS: u64 = 60 * 60 * 1000;

/// What feeding a board packet into the store did, which decides whether
/// it is still worth relaying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ingested {
    /// New, or valid but evicted here by a cap: other nodes may have room.
    Accepted,
    Duplicate,
    /// Expired, deleted, out of bounds, or a delete by the wrong key.
    Rejected,
}

/// One saved packet. A tombstone keeps the deadline its post set, which
/// cannot be recovered once the post is gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardEntry {
    pub packet: Vec<u8>,
    pub retain_until: Option<u64>,
}

struct StoredPost {
    post: BoardPost,
    packet: Packet,
}

struct StoredTombstone {
    tombstone: BoardTombstone,
    packet: Packet,
    retain_until: u64,
    /// No matching post was known when it arrived; only these count
    /// against the orphan caps.
    orphan: bool,
}

#[derive(Default)]
pub(crate) struct BoardStore {
    posts: Vec<StoredPost>,
    tombstones: Vec<StoredTombstone>,
    /// Bumped whenever the set of live posts changes.
    revision: u64,
    dirty: bool,
}

impl BoardStore {
    /// Store a board packet whose payload decoded to `wire`. The caller has
    /// verified the signature.
    pub(crate) fn ingest(&mut self, wire: BoardWire, packet: &Packet, now_ms: u64) -> Ingested {
        let result = self.ingest_at(wire, packet, now_ms, None);
        if result == Ingested::Accepted {
            self.dirty = true;
        }
        result
    }

    fn ingest_at(&mut self, wire: BoardWire, packet: &Packet, now_ms: u64, retain: Option<u64>) -> Ingested {
        self.prune(now_ms);
        let mut packet = packet.clone();
        packet.is_rsr = false;
        match wire {
            BoardWire::Post(post) => self.ingest_post(post, packet, now_ms),
            BoardWire::Tombstone(tombstone) => self.ingest_tombstone(tombstone, packet, now_ms, retain),
        }
    }

    fn ingest_post(&mut self, post: BoardPost, packet: Packet, now_ms: u64) -> Ingested {
        // Checked here, the one path for radio, sync and disk: the decoder
        // bounds only the lifetime, so a future creation time would sort
        // ahead of honest posts and hold a slot without ever expiring.
        let in_bounds = post.expires_at > now_ms
            && post.created_at <= now_ms.saturating_add(CLOCK_SKEW_MS)
            && post.expires_at <= now_ms.saturating_add(MAX_LIFETIME_MS).saturating_add(CLOCK_SKEW_MS);
        if !in_bounds {
            return Ingested::Rejected;
        }
        let deleted = self
            .tombstones
            .iter()
            .any(|t| t.tombstone.post_id == post.post_id && t.tombstone.author_key == post.author_key);
        if deleted {
            return Ingested::Rejected;
        }
        if self.posts.iter().any(|p| p.post.post_id == post.post_id) {
            return Ingested::Duplicate;
        }
        let author = post.author_key;
        self.posts.push(StoredPost { post, packet });
        self.evict_oldest(|p| p.author_key == author, MAX_POSTS_PER_AUTHOR);
        self.evict_oldest(|_| true, MAX_POSTS);
        self.revision += 1;
        Ingested::Accepted
    }

    fn ingest_tombstone(
        &mut self,
        tombstone: BoardTombstone,
        packet: Packet,
        now_ms: u64,
        retain: Option<u64>,
    ) -> Ingested {
        // Keyed by post and author, so another key's orphan tombstone cannot
        // stop the real author's delete.
        let same = |t: &StoredTombstone| {
            t.tombstone.post_id == tombstone.post_id && t.tombstone.author_key == tombstone.author_key
        };
        if self.tombstones.iter().any(same) {
            return Ingested::Duplicate;
        }
        // `deleted_at` is the sender's to choose, so retention is capped by
        // the receive time too.
        let max_retain = tombstone
            .deleted_at
            .saturating_add(ORPHAN_TOMBSTONE_LIFETIME_MS)
            .min(now_ms.saturating_add(ORPHAN_TOMBSTONE_LIFETIME_MS).saturating_add(CLOCK_SKEW_MS));
        let (retain_until, orphan) = match self.posts.iter().position(|p| p.post.post_id == tombstone.post_id) {
            Some(i) => {
                let target = &self.posts[i].post;
                if target.author_key != tombstone.author_key {
                    return Ingested::Rejected;
                }
                let until = target.expires_at;
                self.posts.remove(i);
                self.revision += 1;
                self.tombstones.retain(|t| {
                    !(t.tombstone.post_id == tombstone.post_id && t.tombstone.author_key != tombstone.author_key)
                });
                (until, false)
            }
            // From disk: the post is gone, so trust the deadline saved when
            // the delete was first applied. Orphans were capped back then.
            None => match retain {
                Some(saved) => (saved.min(max_retain), false),
                None => (max_retain, true),
            },
        };
        if retain_until <= now_ms {
            return Ingested::Rejected;
        }
        let author = tombstone.author_key;
        self.tombstones.push(StoredTombstone { tombstone, packet, retain_until, orphan });
        if orphan {
            self.cap_orphans(&author);
        }
        Ingested::Accepted
    }

    /// Orphan tombstones name posts nobody here saw, so a peer can mint any
    /// number; bound them per author and overall, oldest received first.
    fn cap_orphans(&mut self, author: &[u8; 32]) {
        let drop_first = |of_author: bool, keep: usize, tombstones: &mut Vec<StoredTombstone>| {
            let matches = |t: &StoredTombstone| t.orphan && (!of_author || t.tombstone.author_key == *author);
            let excess = tombstones.iter().filter(|t| matches(t)).count().saturating_sub(keep);
            let mut dropped = 0;
            tombstones.retain(|t| {
                if dropped < excess && matches(t) {
                    dropped += 1;
                    return false;
                }
                true
            });
        };
        drop_first(true, MAX_ORPHAN_TOMBSTONES_PER_AUTHOR, &mut self.tombstones);
        drop_first(false, MAX_ORPHAN_TOMBSTONES, &mut self.tombstones);
    }

    /// Drops the oldest-created posts matching `which` beyond `keep`.
    fn evict_oldest(&mut self, which: impl Fn(&BoardPost) -> bool, keep: usize) {
        let mut matching: Vec<(u64, [u8; POST_ID_LEN])> =
            self.posts.iter().filter(|p| which(&p.post)).map(|p| (p.post.created_at, p.post.post_id)).collect();
        if matching.len() <= keep {
            return;
        }
        matching.sort_by_key(|(created, _)| *created);
        let victims: Vec<[u8; POST_ID_LEN]> = matching[..matching.len() - keep].iter().map(|(_, id)| *id).collect();
        self.posts.retain(|p| !victims.contains(&p.post.post_id));
    }

    /// Drops what expired. True when the live posts changed.
    pub(crate) fn prune(&mut self, now_ms: u64) -> bool {
        let (posts, tombstones) = (self.posts.len(), self.tombstones.len());
        self.posts.retain(|p| p.post.expires_at > now_ms);
        self.tombstones.retain(|t| t.retain_until > now_ms);
        let posts_changed = self.posts.len() != posts;
        if posts_changed {
            self.revision += 1;
        }
        if posts_changed || self.tombstones.len() != tombstones {
            self.dirty = true;
        }
        posts_changed
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn has_post(&self, post_id: &[u8; POST_ID_LEN]) -> bool {
        self.posts.iter().any(|p| p.post.post_id == *post_id)
    }

    pub(crate) fn post(&self, post_id: &[u8; POST_ID_LEN]) -> Option<&BoardPost> {
        self.posts.iter().map(|p| &p.post).find(|p| p.post_id == *post_id)
    }

    /// Live posts, in arrival order.
    pub(crate) fn posts(&self) -> Vec<BoardPost> {
        self.posts.iter().map(|p| p.post.clone()).collect()
    }

    /// Signed packets for gossip sync: live posts and tombstones.
    pub(crate) fn sync_packets(&self) -> impl Iterator<Item = &Packet> {
        self.posts.iter().map(|p| &p.packet).chain(self.tombstones.iter().map(|t| &t.packet))
    }

    pub(crate) fn sync_count(&self) -> usize {
        self.posts.len() + self.tombstones.len()
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Everything to save, once something changed since the last take.
    pub(crate) fn take_archive(&mut self) -> Option<Vec<BoardEntry>> {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        let posts = self.posts.iter().map(|p| (&p.packet, None));
        let tombstones = self.tombstones.iter().map(|t| (&t.packet, Some(t.retain_until)));
        Some(
            posts
                .chain(tombstones)
                .filter_map(|(packet, retain_until)| Some(BoardEntry { packet: packet.encode(false)?, retain_until }))
                .collect(),
        )
    }

    /// Re-check and re-store saved packets. True when one was dropped, so
    /// the caller rewrites the file.
    pub(crate) fn restore(&mut self, entries: Vec<BoardEntry>, now_ms: u64) -> bool {
        let mut dropped = false;
        for entry in entries {
            let wire = Packet::decode(&entry.packet)
                .filter(|p| p.type_id == MessageType::BoardPost as u8)
                .and_then(|p| BoardWire::decode(&p.payload).map(|w| (p, w)))
                .filter(|(_, w)| witchat_crypto::board::verify_board(w));
            let Some((packet, wire)) = wire else {
                dropped = true;
                continue;
            };
            dropped |= self.ingest_at(wire, &packet, now_ms, entry.retain_until) != Ingested::Accepted;
        }
        self.dirty = dropped;
        dropped
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
