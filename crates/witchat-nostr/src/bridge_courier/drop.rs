//! The kind-1401 drop on the wire (iOS `NostrProtocol.createCourierDropEvent`
//! and `NostrFilter.courierDrops`), the sender-side dedup key, and the
//! aging id sets iOS persists (`ExpiringIDSet`).

use crate::NostrError;
use base64::Engine as _;
use nostr_sdk::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use witchat_protocol::courier::CourierEnvelope;

pub const DROP_KIND: u16 = 1401;
/// iOS `courierDrops(limit:)`.
const DROP_HISTORY_LIMIT: usize = 100;

/// A drop signed by `keys` (a fresh throwaway per publish): the encoded
/// envelope as base64, filterable by its recipient tag, and expiring with it.
pub fn drop_event(keys: &Keys, encoded: &[u8], env: &CourierEnvelope) -> Result<Event, NostrError> {
    let tags = [
        Tag::custom("x", [witchat_protocol::hexutil::encode(&env.recipient_tag)]),
        Tag::custom("expiration", [(env.expiry_ms / 1000).to_string()]),
    ];
    let content = base64::engine::general_purpose::STANDARD.encode(encoded);
    Ok(EventBuilder::new(Kind::Custom(DROP_KIND), content).tags(tags).finalize(keys)?)
}

/// Drops for these recipient tags (hex), parked since `since_secs`.
pub fn drop_filter(tags_hex: &[String], since_secs: u64) -> Filter {
    Filter::new()
        .kind(Kind::Custom(DROP_KIND))
        .custom_tags(SingleLetterTag::LOWERCASE_X, tags_hex.iter().cloned())
        .since(Timestamp::from(since_secs))
        .limit(DROP_HISTORY_LIMIT)
}

/// The envelope a drop carries, if its `x` tag names the envelope's own
/// tag: a mislabeled drop must not ride a subscription it does not belong to.
pub(crate) fn envelope_of(event: &Event, max_bytes: usize, now_ms: u64) -> Option<(CourierEnvelope, String)> {
    if event.kind != Kind::Custom(DROP_KIND) {
        return None;
    }
    let data = base64::engine::general_purpose::STANDARD.decode(event.content.as_bytes()).ok()?;
    if data.len() > max_bytes {
        return None;
    }
    let env = CourierEnvelope::decode(&data).filter(|e| !e.is_expired(now_ms))?;
    let tag_hex = witchat_protocol::hexutil::encode(&env.recipient_tag);
    let labeled = event.tags.iter().map(|t| t.as_slice()).any(|s| s.len() >= 2 && s[0] == "x" && s[1] == tag_hex);
    labeled.then_some((env, tag_hex))
}

/// iOS `senderDropKey`: scoped to the recipient so one conversation's
/// colliding message id cannot suppress another's drop, and hashed so the
/// persisted record holds no recipient keys.
pub fn sender_drop_key(message_id: &str, recipient_noise_key: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"bitchat-bridge-drop-dedup-v2");
    for part in [message_id.as_bytes(), recipient_noise_key] {
        hash.update((part.len() as u32).to_be_bytes());
        hash.update(part);
    }
    format!("v2:{}", witchat_protocol::hexutil::encode(&hash.finalize()))
}

/// Ids remembered for a lifetime, at most `capacity` of them (the oldest
/// go first). iOS `ExpiringIDSet`.
#[derive(Debug, Clone)]
pub struct ExpiringIds {
    entries: HashMap<String, u64>,
    capacity: usize,
    lifetime_ms: u64,
}

impl ExpiringIds {
    pub fn new(capacity: usize, lifetime_ms: u64) -> Self {
        Self { entries: HashMap::new(), capacity, lifetime_ms }
    }

    /// Restored from a saved record; stale and excess entries go.
    pub fn restored(capacity: usize, lifetime_ms: u64, saved: HashMap<String, u64>, now_ms: u64) -> Self {
        let mut set = Self { entries: saved, capacity, lifetime_ms };
        set.prune(now_ms);
        set
    }

    pub fn entries(&self) -> &HashMap<String, u64> {
        &self.entries
    }

    pub fn contains(&self, id: &str, now_ms: u64) -> bool {
        self.entries.get(id).is_some_and(|&at| now_ms.saturating_sub(at) <= self.lifetime_ms)
    }

    /// False when the id is already held.
    pub fn insert(&mut self, id: &str, now_ms: u64) -> bool {
        if self.contains(id, now_ms) {
            return false;
        }
        self.entries.insert(id.to_string(), now_ms);
        self.prune(now_ms);
        true
    }

    fn prune(&mut self, now_ms: u64) {
        let lifetime = self.lifetime_ms;
        self.entries.retain(|_, at| now_ms.saturating_sub(*at) <= lifetime);
        let overflow = self.entries.len().saturating_sub(self.capacity);
        if overflow > 0 {
            let mut by_age: Vec<(String, u64)> = self.entries.iter().map(|(k, &v)| (k.clone(), v)).collect();
            by_age.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
            for (id, _) in by_age.into_iter().take(overflow) {
                self.entries.remove(&id);
            }
        }
    }
}
