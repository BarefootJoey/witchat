//! Location notes (iOS `LocationNotesManager`): kind-1 Nostr notes pinned to
//! a geohash, read for the cell and its 8 neighbors, with NIP-40 expiry and
//! NIP-09 deletes. Unlike kind-20000 chat they are stored by relays and are
//! not mined. Reactions, replies and media attachments are not read here.

use crate::NostrError;
use nostr_sdk::prelude::*;
use std::collections::HashSet;

pub const NOTE_KIND: u16 = 1;
pub const DELETION_KIND: u16 = 5;
/// iOS `geohashFeed(limit: 200)`.
pub const FEED_LIMIT: usize = 200;
/// iOS drops a note whose content is longer than this (in characters).
const MAX_CONTENT_CHARS: usize = 16_000;
/// iOS `String.maxNicknameUTF8Bytes`.
const MAX_NICKNAME_BYTES: usize = 255;
/// iOS clamps `created_at` to now plus the board's clock-skew allowance, so a
/// bridged copy of an accepted board post keeps its timestamp.
pub const CLOCK_SKEW_SECS: u64 = 60 * 60;
/// iOS processes at most this many `e` tags of one deletion.
pub const MAX_DELETE_TARGETS: usize = 64;

const BASE32: &[u8] = b"0123456789bcdefghjkmnpqrstuvwxyz";

/// One top-level note as the notices list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocationNote {
    /// Event id, lowercase hex.
    pub id: String,
    /// Author key, lowercase hex: a per-cell key, unlinkable to the mesh.
    pub pubkey: String,
    pub content: String,
    /// Unix seconds, clamped to now plus [`CLOCK_SKEW_SECS`].
    pub created_at: u64,
    /// The `n` tag, trimmed; `None` shows as `anon`.
    pub nickname: Option<String>,
    /// The matched `g` tag: the cell it was posted to, which can be a
    /// neighbor of the subscribed one.
    pub geohash: String,
    /// NIP-40 `expiration`, Unix seconds.
    pub expires_at: Option<u64>,
    pub teleported: bool,
}

impl LocationNote {
    /// `nick#abcd`, as iOS `displayName`.
    pub fn display_name(&self) -> String {
        let suffix = &self.pubkey[self.pubkey.len().saturating_sub(4)..];
        format!("{}#{suffix}", self.nickname.as_deref().unwrap_or("anon"))
    }
}

/// What one feed event means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteEvent {
    Note(LocationNote),
    /// A NIP-10 reply. iOS threads these under their root; witchat does not
    /// show threads, but keeps the id so a replay is not re-read.
    Reply {
        id: String,
    },
    /// A NIP-09 delete: the deleter and the event ids it names.
    Deletion {
        pubkey: String,
        targets: Vec<String>,
    },
}

/// The center cell and its 8 neighbors, as iOS `Geohash.neighbors`: the
/// center first, then N, NE, E, SE, S, SW, W, NW. Longitude wraps; a row
/// past a pole is left out. Empty for an invalid geohash.
pub fn feed_cells(geohash: &str) -> Vec<String> {
    let geohash = geohash.to_ascii_lowercase();
    match grid(&geohash) {
        Some(g) => std::iter::once(geohash).chain(neighbors(g)).collect(),
        None => Vec::new(),
    }
}

#[derive(Clone, Copy)]
struct Grid {
    lat: u64,
    lon: u64,
    lat_bits: u32,
    lon_bits: u32,
}

fn grid(geohash: &str) -> Option<Grid> {
    if geohash.is_empty() || geohash.len() > 12 {
        return None;
    }
    let mut g = Grid { lat: 0, lon: 0, lat_bits: 0, lon_bits: 0 };
    let mut even = true;
    for byte in geohash.bytes() {
        let value = BASE32.iter().position(|&c| c == byte)? as u64;
        for shift in (0..5).rev() {
            let bit = (value >> shift) & 1;
            if even {
                g.lon = (g.lon << 1) | bit;
                g.lon_bits += 1;
            } else {
                g.lat = (g.lat << 1) | bit;
                g.lat_bits += 1;
            }
            even = !even;
        }
    }
    Some(g)
}

fn neighbors(g: Grid) -> Vec<String> {
    const DELTAS: [(i64, i64); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];
    let lat_cells = 1i64 << g.lat_bits;
    let lon_mask = (1u64 << g.lon_bits) - 1;
    let chars = ((g.lat_bits + g.lon_bits) / 5) as usize;
    DELTAS
        .iter()
        .filter_map(|&(d_lat, d_lon)| {
            let lat = g.lat as i64 + d_lat;
            if !(0..lat_cells).contains(&lat) {
                return None;
            }
            let lon = (g.lon as i64 + d_lon) as u64 & lon_mask;
            Some(encode_grid(lat as u64, lon, g.lat_bits, g.lon_bits, chars))
        })
        .collect()
}

fn encode_grid(lat: u64, lon: u64, lat_bits: u32, lon_bits: u32, chars: usize) -> String {
    let (mut lat_left, mut lon_left) = (lat_bits, lon_bits);
    let mut out = String::with_capacity(chars);
    let (mut value, mut bits, mut even) = (0usize, 0, true);
    while out.len() < chars {
        let bit = if even {
            lon_left -= 1;
            (lon >> lon_left) & 1
        } else {
            lat_left -= 1;
            (lat >> lat_left) & 1
        };
        value = (value << 1) | bit as usize;
        even = !even;
        bits += 1;
        if bits == 5 {
            out.push(BASE32[value] as char);
            (value, bits) = (0, 0);
        }
    }
    out
}

/// Reads one feed event against the subscribed cells, as iOS
/// `ingestTextNote` and `ingestDeletion`. `None` for anything not shown:
/// another kind, no matching `g` tag, oversized, or already expired.
/// The `t=urgent` tag is ignored on purpose: iOS does not let a remote
/// author pin a note to the top.
pub fn parse_feed_event(event: &Event, cells: &HashSet<String>, now_secs: u64) -> Option<NoteEvent> {
    match event.kind.as_u16() {
        NOTE_KIND => parse_note(event, cells, now_secs),
        DELETION_KIND => Some(parse_deletion(event)),
        _ => None,
    }
}

fn parse_note(event: &Event, cells: &HashSet<String>, now_secs: u64) -> Option<NoteEvent> {
    if event.content.chars().count() > MAX_CONTENT_CHARS {
        return None;
    }
    let (mut geohash, mut nickname, mut expires_at, mut teleported, mut root) = (None, None, None, false, false);
    for tag in event.tags.iter() {
        let [key, value, rest @ ..] = tag.as_slice() else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "g" if geohash.is_none() => {
                let cell = value.to_ascii_lowercase();
                if cells.contains(&cell) {
                    geohash = Some(cell);
                }
            }
            "n" if nickname.is_none() => {
                nickname = Some(truncate_bytes(value, MAX_NICKNAME_BYTES).trim().to_string()).filter(|n| !n.is_empty());
            }
            "expiration" if expires_at.is_none() => expires_at = parse_expiration(value),
            "t" if value.eq_ignore_ascii_case("teleport") => teleported = true,
            "e" => root |= is_root_marker(value, rest),
            _ => {}
        }
    }
    let geohash = geohash?;
    if expires_at.is_some_and(|at| at <= now_secs) {
        return None;
    }
    let id = event.id.to_hex();
    if root {
        return Some(NoteEvent::Reply { id });
    }
    Some(NoteEvent::Note(LocationNote {
        id,
        pubkey: event.pubkey.to_hex(),
        content: event.content.clone(),
        created_at: event.created_at.as_secs().min(now_secs.saturating_add(CLOCK_SKEW_SECS)),
        nickname,
        geohash,
        expires_at,
        teleported,
    }))
}

/// NIP-10: an `e` tag marked `root` or `reply`, or (the deprecated
/// positional form) an unmarked one, makes the note a reply.
fn is_root_marker(id: &str, rest: &[String]) -> bool {
    let marker = rest.get(1).map(String::as_str).unwrap_or("");
    is_hex_id(id) && matches!(marker, "root" | "reply" | "")
}

fn parse_deletion(event: &Event) -> NoteEvent {
    let targets = event
        .tags
        .iter()
        .filter_map(|tag| match tag.as_slice() {
            [key, value, ..] if key.eq_ignore_ascii_case("e") => Some(value.trim().to_ascii_lowercase()),
            _ => None,
        })
        .filter(|id| is_hex_id(id))
        .take(MAX_DELETE_TARGETS)
        .collect();
    NoteEvent::Deletion { pubkey: event.pubkey.to_hex(), targets }
}

/// iOS `parseExpirationDate`: Unix seconds; a non-numeric or negative value
/// is no expiry rather than an error.
fn parse_expiration(value: &str) -> Option<u64> {
    let seconds: f64 = value.trim().parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then_some(seconds as u64)
}

fn is_hex_id(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn truncate_bytes(value: &str, max: usize) -> &str {
    if value.len() <= max {
        return value;
    }
    let mut end = max;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

/// iOS `createGeohashTextNote`: `g`, then `n`, `expiration` and
/// `t=urgent` / `t=teleport` when set. Signed, not mined.
pub fn note_event(
    keys: &Keys,
    geohash: &str,
    content: &str,
    nickname: &str,
    expires_at: Option<u64>,
    urgent: bool,
    teleported: bool,
) -> Result<Event, NostrError> {
    let mut tags = vec![Tag::custom("g", [geohash.to_ascii_lowercase()])];
    let nickname = nickname.trim();
    if !nickname.is_empty() {
        tags.push(Tag::custom("n", [nickname]));
    }
    if let Some(at) = expires_at {
        tags.push(Tag::custom("expiration", [at.to_string()]));
    }
    if urgent {
        tags.push(Tag::custom("t", ["urgent"]));
    }
    if teleported {
        tags.push(Tag::custom("t", ["teleport"]));
    }
    Ok(EventBuilder::new(Kind::Custom(NOTE_KIND), content).tags(tags).finalize(keys)?)
}

/// iOS `createDeleteEvent`: one `e` tag and the note's `g` tag.
pub fn delete_event(keys: &Keys, event_id: &str, geohash: &str) -> Result<Event, NostrError> {
    let tags = [Tag::custom("e", [event_id.to_ascii_lowercase()]), Tag::custom("g", [geohash.to_ascii_lowercase()])];
    Ok(EventBuilder::new(Kind::Custom(DELETION_KIND), "").tags(tags).finalize(keys)?)
}

/// iOS `geohashFeed` without kind 7: notes and deletes for these cells.
pub fn feed_filter(cells: &[String]) -> Filter {
    Filter::new()
        .kinds([Kind::Custom(NOTE_KIND), Kind::Custom(DELETION_KIND)])
        .custom_tags(SingleLetterTag::LOWERCASE_G, cells.iter().cloned())
        .limit(FEED_LIMIT)
}

#[cfg(test)]
#[path = "notes_tests.rs"]
mod tests;
