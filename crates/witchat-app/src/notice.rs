//! A board notice as the GUI sees it: plain fields, the post id as hex,
//! and whether it is ours (only those can be deleted). Also the geo tab's
//! list, as iOS `UnifiedNotices`: the cell's board posts merged with the
//! Nostr location notes around it, without the bridged copies.

use witchat_nostr::LocationNote;
use witchat_protocol::hexutil;
use witchat_protocol::BoardPost;

/// iOS `bridgeDedupeWindow`: a bridged copy is published at post time.
const BRIDGE_WINDOW_SECS: u64 = 15 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub id: String,
    /// Empty for the mesh board.
    pub geohash: String,
    pub content: String,
    pub nickname: String,
    pub created_at: u64,
    pub expires_at: u64,
    pub urgent: bool,
    pub own: bool,
}

impl Notice {
    pub fn from_post(post: &BoardPost, own: bool) -> Self {
        Self {
            id: hexutil::encode(&post.post_id),
            geohash: post.geohash.clone(),
            content: post.content.clone(),
            nickname: post.nickname.clone(),
            created_at: post.created_at,
            expires_at: post.expires_at,
            urgent: post.is_urgent(),
            own,
        }
    }
}

/// A location note and whether our key for the cell signed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteRow {
    pub note: LocationNote,
    pub own: bool,
}

/// One row of the geo tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeoItem {
    /// A board post id (32 hex) or a note's event id (64 hex).
    pub id: String,
    /// `ana` for a board post, `ana#1a2b` for a note.
    pub author: String,
    pub content: String,
    /// Unix milliseconds.
    pub created_at: u64,
    /// Unix milliseconds; `None` stays until deleted.
    pub expires_at: Option<u64>,
    pub urgent: bool,
    pub own: bool,
    /// Came over Nostr rather than the mesh.
    pub from_nostr: bool,
}

fn nickname_or_anon(nickname: &str) -> &str {
    match nickname.trim() {
        "" => "anon",
        trimmed => trimmed,
    }
}

/// iOS `isBridgedCopy`: same cell, same text and nickname, published
/// within the window. The copies are signed by unlinkable keys, so this is
/// the only way to tell.
pub fn is_bridged_copy(post: &Notice, note: &LocationNote) -> bool {
    post.geohash == note.geohash
        && post.content == note.content
        && nickname_or_anon(&post.nickname) == nickname_or_anon(note.nickname.as_deref().unwrap_or(""))
        && (post.created_at / 1000).abs_diff(note.created_at) <= BRIDGE_WINDOW_SECS
}

/// iOS `bridgedCopy(of:in:)`: among our own notes, the copy of `post`. The
/// bridge set its NIP-40 expiry from the post's, in whole seconds.
pub fn bridged_copy<'a>(post: &Notice, own_notes: &'a [LocationNote]) -> Option<&'a LocationNote> {
    let expiry = post.expires_at / 1000;
    own_notes.iter().find(|n| n.expires_at == Some(expiry) && is_bridged_copy(post, n))
}

/// iOS `UnifiedNotices.merge`: the cell's live board posts and the live
/// notes, minus notes that are a board post's bridged copy (the board copy
/// carries urgency and a merged delete), urgent first, then newest.
pub fn merge(cell: &str, posts: &[Notice], notes: &[NoteRow], now_ms: u64) -> Vec<GeoItem> {
    let live_posts: Vec<&Notice> = posts.iter().filter(|p| p.geohash == cell && p.expires_at > now_ms).collect();
    let mut items: Vec<GeoItem> = live_posts
        .iter()
        .map(|p| GeoItem {
            id: p.id.clone(),
            author: nickname_or_anon(&p.nickname).to_string(),
            content: p.content.clone(),
            created_at: p.created_at,
            expires_at: Some(p.expires_at),
            urgent: p.urgent,
            own: p.own,
            from_nostr: false,
        })
        .collect();
    for row in notes {
        let note = &row.note;
        let live = note.expires_at.is_none_or(|at| at.saturating_mul(1000) > now_ms);
        if !live || live_posts.iter().any(|p| is_bridged_copy(p, note)) {
            continue;
        }
        items.push(GeoItem {
            id: note.id.clone(),
            author: note.display_name(),
            content: note.content.clone(),
            created_at: note.created_at.saturating_mul(1000),
            expires_at: note.expires_at.map(|at| at.saturating_mul(1000)),
            urgent: false,
            own: row.own,
            from_nostr: true,
        });
    }
    items.sort_by(|a, b| b.urgent.cmp(&a.urgent).then(b.created_at.cmp(&a.created_at)));
    items
}

#[cfg(test)]
#[path = "notice_tests.rs"]
mod tests;
