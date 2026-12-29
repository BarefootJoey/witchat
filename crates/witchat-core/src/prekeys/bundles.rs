//! Other peers' verified prekey bundles (iOS `PrekeyBundleStore`): one per
//! Noise key, newest wins. Each prekey is used for one message only, and a
//! message re-deposited with more couriers keeps its prekey. Public keys
//! only; kept on disk so mail can be sealed for someone met days ago.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use witchat_protocol::{Prekey, PrekeyBundle};

/// iOS `Limits.maxPeers`.
const MAX_PEERS: usize = 200;
/// iOS `maxBundleAgeForSealingSeconds`: the owner may have rotated the keys.
pub const MAX_AGE_FOR_SEALING_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// iOS `maxFutureClockSkewSeconds`.
pub const MAX_FUTURE_SKEW_MS: u64 = 5 * 60 * 1000;

/// iOS `isWithinValidWindowLocked`: no older than the sealing age and no
/// further ahead than normal clock drift.
fn within_window(generated_at: u64, now_ms: u64) -> bool {
    now_ms.saturating_sub(generated_at) <= MAX_AGE_FOR_SEALING_MS
        && generated_at.saturating_sub(now_ms) <= MAX_FUTURE_SKEW_MS
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredBundle {
    noise_key: [u8; 32],
    generated_at: u64,
    prekeys: Vec<(u32, [u8; 32])>,
    /// Ids we already sealed with.
    used: BTreeSet<u32>,
    /// Message id to prekey id, so re-deposits share one prekey.
    assignments: BTreeMap<String, u32>,
    updated_ms: u64,
    /// The Ed25519 key that verified this bundle. None only for entries
    /// saved before it was kept; any signed bundle replaces those.
    #[serde(default)]
    signing_key: Option<Vec<u8>>,
}

#[derive(Debug, Default)]
pub struct BundleStore {
    bundles: HashMap<[u8; 32], StoredBundle>,
    dirty: bool,
}

impl BundleStore {
    pub fn from_saved(saved: Vec<StoredBundle>) -> Self {
        Self { bundles: saved.into_iter().map(|b| (b.noise_key, b)).collect(), dirty: false }
    }

    pub fn saved(&self) -> Vec<StoredBundle> {
        self.bundles.values().cloned().collect()
    }

    /// Cache a bundle whose signatures the caller verified with
    /// `signing_key` (iOS `PrekeyBundleStore.ingest`). False when it has no
    /// keys, its generation is outside the clock window, or a fresh
    /// equal-or-newer one under the same signing key is held. A held bundle
    /// that left the window can be replaced by any fresh one, so a far-future
    /// generation cannot freeze out the owner's later bundles. A new signing
    /// key replaces the held bundle whatever its generation and starts its
    /// sealing record afresh.
    pub fn ingest(&mut self, bundle: &PrekeyBundle, signing_key: &[u8], now_ms: u64) -> bool {
        if bundle.prekeys.is_empty() || !within_window(bundle.generated_at, now_ms) {
            return false;
        }
        let held = self.bundles.get(&bundle.noise_static);
        let previous = held.filter(|b| b.signing_key.as_deref() == Some(signing_key));
        if previous.is_some_and(|b| within_window(b.generated_at, now_ms) && b.generated_at >= bundle.generated_at) {
            return false;
        }
        // Usage carries over only for ids still offered with the same public
        // key: a regenerated set can reuse ids for fresh keys.
        let unchanged: BTreeSet<u32> = previous
            .map(|b| bundle.prekeys.iter().filter(|p| b.prekeys.contains(&(p.id, p.public))).map(|p| p.id).collect())
            .unwrap_or_default();
        let used = previous.map(|b| b.used.intersection(&unchanged).copied().collect()).unwrap_or_default();
        let assignments = previous
            .map(|b| {
                b.assignments.iter().filter(|(_, id)| unchanged.contains(id)).map(|(m, id)| (m.clone(), *id)).collect()
            })
            .unwrap_or_default();
        self.bundles.insert(
            bundle.noise_static,
            StoredBundle {
                noise_key: bundle.noise_static,
                generated_at: bundle.generated_at,
                prekeys: bundle.prekeys.iter().map(|p| (p.id, p.public)).collect(),
                used,
                assignments,
                updated_ms: now_ms,
                signing_key: Some(signing_key.to_vec()),
            },
        );
        while self.bundles.len() > MAX_PEERS {
            let Some(oldest) = self.bundles.values().min_by_key(|b| b.updated_ms).map(|b| b.noise_key) else { break };
            self.bundles.remove(&oldest);
        }
        self.dirty = true;
        true
    }

    /// Drop the bundle held for `noise_key` unless `signing_key` verified it
    /// (iOS `invalidate(forNoiseKey:unlessSignedBy:)`), once a session has
    /// proven which signing key the owner uses. True when one was dropped.
    pub fn invalidate(&mut self, noise_key: &[u8; 32], signing_key: &[u8]) -> bool {
        let stale = self.bundles.get(noise_key).is_some_and(|b| b.signing_key.as_deref() != Some(signing_key));
        if stale {
            self.bundles.remove(noise_key);
            self.dirty = true;
        }
        stale
    }

    /// The message's prekey if it has one, else the lowest unused id (now
    /// marked used). None without a fresh bundle with keys to spare.
    pub fn assign(&mut self, message_id: &str, recipient: &[u8; 32], now_ms: u64) -> Option<Prekey> {
        let bundle = self.bundles.get_mut(recipient)?;
        if now_ms.saturating_sub(bundle.generated_at) > MAX_AGE_FOR_SEALING_MS {
            return None;
        }
        let find = |id: u32| {
            bundle.prekeys.iter().find(|(i, _)| *i == id).map(|(id, public)| Prekey { id: *id, public: *public })
        };
        if let Some(prekey) = bundle.assignments.get(message_id).and_then(|id| find(*id)) {
            return Some(prekey);
        }
        let prekey = bundle.prekeys.iter().filter(|(id, _)| !bundle.used.contains(id)).min_by_key(|(id, _)| *id)?;
        let prekey = Prekey { id: prekey.0, public: prekey.1 };
        bundle.used.insert(prekey.id);
        bundle.assignments.insert(message_id.to_string(), prekey.id);
        bundle.updated_ms = now_ms;
        self.dirty = true;
        Some(prekey)
    }

    pub fn len(&self) -> usize {
        self.bundles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bundles.is_empty()
    }

    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
}
