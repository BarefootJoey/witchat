//! Mesh-bridge rendezvous events, as iOS `NostrProtocol.createBridgeMeshEvent`
//! and `createBridgePresenceEvent`, and the radio message id they hint at
//! (`MeshMessageIdentity`). The `r` tag keeps bridge traffic out of geohash
//! channels, which filter on `g`.

use crate::NostrError;
use nostr_sdk::prelude::*;
use sha2::{Digest, Sha256};

pub const MESSAGE_KIND: u16 = 20000;
pub const PRESENCE_KIND: u16 = 20001;
/// Content cap, as the public-message pipeline's own.
pub const MAX_CONTENT_BYTES: usize = 16_000;
/// iOS `NostrFilter.bridgeRendezvous` default.
const HISTORY_LIMIT: usize = 200;

/// The id every device derives for a public mesh message, since the wire
/// carries none: the first 32 hex chars of
/// `sha256(lowercase sender hex | timestamp ms | trimmed content)`.
pub fn mesh_message_id(sender_hex: &str, timestamp_ms: u64, content: &str) -> String {
    let input = format!("{}|{timestamp_ms}|{}", sender_hex.to_lowercase(), content.trim());
    let digest = Sha256::digest(input.as_bytes());
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// Our public mesh line, signed for the bridge with the per-cell identity.
/// `m` is `[radio id, mesh sender hex, wire timestamp ms]`: element 1 for
/// older parsers that dedup on it, elements 2 and 3 for a radio-copy hint.
pub fn message_event(
    keys: &Keys,
    cell: &str,
    content: &str,
    nickname: Option<&str>,
    mesh_origin: Option<(&str, u64)>,
) -> Result<Event, NostrError> {
    let mut tags = vec![Tag::custom("r", [cell])];
    if let Some(nick) = nickname.map(str::trim).filter(|n| !n.is_empty()) {
        tags.push(Tag::custom("n", [nick]));
    }
    if let Some((sender, ts)) = mesh_origin.filter(|(s, _)| !s.trim().is_empty()) {
        let sender = sender.trim();
        tags.push(Tag::custom("m", [mesh_message_id(sender, ts, content), sender.to_string(), ts.to_string()]));
    }
    Ok(EventBuilder::new(Kind::Custom(MESSAGE_KIND), content).tags(tags).finalize(keys)?)
}

/// A heartbeat on the cell, so silent people still count across the bridge.
pub fn presence_event(keys: &Keys, cell: &str) -> Result<Event, NostrError> {
    let tags = [Tag::custom("r", [cell])];
    Ok(EventBuilder::new(Kind::Custom(PRESENCE_KIND), "").tags(tags).finalize(keys)?)
}

/// Rendezvous chat and presence for `cells` (ours and the 8 around it).
pub fn filter(cells: &[String], since_secs: u64) -> Filter {
    Filter::new()
        .kinds([Kind::Custom(MESSAGE_KIND), Kind::Custom(PRESENCE_KIND)])
        .custom_tags(SingleLetterTag::LOWERCASE_R, cells.iter().cloned())
        .since(Timestamp::from(since_secs))
        .limit(HISTORY_LIMIT)
}

/// A rendezvous line ready for `#mesh`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgedMessage {
    /// The signed event id: it owns dedup.
    pub id: String,
    /// The radio id the `m` tag names. Public and unauthenticated: it may
    /// only notice that the radio copy is already here, never own dedup.
    pub radio_hint: Option<String>,
    /// `nick#abcd`, the geohash-chat convention, so two "anon"s differ.
    pub sender: String,
    pub nickname: Option<String>,
    pub pubkey: String,
    pub content: String,
    /// Unix seconds.
    pub created_at: u64,
}

pub(crate) enum Incoming {
    Message(BridgedMessage),
    Presence,
}

/// What a fresh event tagged `r` with `cell` says; None rejects it.
pub(crate) fn classify(event: &Event, cell: &str, fresh: bool) -> Option<Incoming> {
    if !fresh || !crate::geo::is_valid_geohash(cell) || !crate::gateway::has_tag(event, "r", cell) {
        return None;
    }
    match event.kind.as_u16() {
        PRESENCE_KIND => Some(Incoming::Presence),
        MESSAGE_KIND => {
            let content = event.content.as_str();
            if content.trim().is_empty() || content.len() > MAX_CONTENT_BYTES {
                return None;
            }
            let nickname = first_tag(event, "n").and_then(|t| t.get(1)).map(|n| n.trim().to_string());
            let nickname = nickname.filter(|n| !n.is_empty());
            let pubkey = event.pubkey.to_hex();
            let tail = &pubkey[pubkey.len().saturating_sub(4)..];
            Some(Incoming::Message(BridgedMessage {
                id: event.id.to_hex(),
                radio_hint: radio_hint(event, content),
                sender: format!("{}#{tail}", nickname.as_deref().unwrap_or("anon")),
                nickname,
                pubkey,
                content: content.to_string(),
                created_at: event.created_at.as_secs(),
            }))
        }
        _ => None,
    }
}

/// Recomputed from the `m` tag's sender and timestamp, never taken from its
/// first element: a copied tag can then only make its own event look like
/// a duplicate.
fn radio_hint(event: &Event, content: &str) -> Option<String> {
    let m = first_tag(event, "m")?;
    let (sender, ts) = (m.get(2)?, m.get(3)?);
    let hex16 = sender.len() == 16 && sender.bytes().all(|b| b.is_ascii_hexdigit());
    let ts: u64 = ts.parse().ok()?;
    hex16.then(|| mesh_message_id(sender, ts, content))
}

fn first_tag<'a>(event: &'a Event, name: &str) -> Option<&'a [String]> {
    event.tags.iter().map(|t| t.as_slice()).find(|s| s.len() >= 2 && s[0] == name)
}
