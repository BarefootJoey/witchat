//! Who is heard across the bridge, and how much relay ingress one signer
//! may cost us (iOS `BridgeService` participants and inbound limits).

use std::collections::HashMap;

/// Someone counts "across the bridge" this long after their last event.
const FRESH_MS: u64 = 10 * 60_000;
const MAX_PARTICIPANTS: usize = 128;
const INBOUND_PER_MINUTE: usize = 600;
const INBOUND_PER_MINUTE_PER_SIGNER: usize = 120;
/// Signers tracked before stale ones are swept.
const MAX_TRACKED_SIGNERS: usize = 512;
const WINDOW_MS: u64 = 60_000;

/// Someone heard across the bridge lately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Participant {
    pub pubkey: String,
    pub nickname: Option<String>,
    pub last_seen_ms: u64,
}

impl Participant {
    /// `nick#abcd`, so two "anon"s stay apart.
    pub fn display_name(&self) -> String {
        let tail = &self.pubkey[self.pubkey.len().saturating_sub(4)..];
        format!("{}#{tail}", self.nickname.as_deref().unwrap_or("anon"))
    }
}

/// Bounded even when an attacker rotates keys: the oldest makes room.
#[derive(Default)]
pub(crate) struct People(HashMap<String, (u64, Option<String>)>);

impl People {
    pub(crate) fn record(&mut self, pubkey: &str, nickname: Option<String>, now_ms: u64) {
        self.prune(now_ms);
        if !self.0.contains_key(pubkey) && self.0.len() >= MAX_PARTICIPANTS {
            let oldest = self.0.iter().min_by_key(|(_, (seen, _))| *seen).map(|(k, _)| k.clone());
            if let Some(oldest) = oldest {
                self.0.remove(&oldest);
            }
        }
        // Presence carries no name: a known one is kept.
        let previous = self.0.get(pubkey).and_then(|(_, n)| n.clone());
        self.0.insert(pubkey.to_string(), (now_ms, nickname.or(previous)));
    }

    pub(crate) fn prune(&mut self, now_ms: u64) {
        let cutoff = now_ms.saturating_sub(FRESH_MS);
        self.0.retain(|_, (seen, _)| *seen >= cutoff);
    }

    /// Newest first.
    pub(crate) fn list(&self, now_ms: u64) -> Vec<Participant> {
        let cutoff = now_ms.saturating_sub(FRESH_MS);
        let mut list: Vec<Participant> = self
            .0
            .iter()
            .filter(|(_, (seen, _))| *seen >= cutoff)
            .map(|(pubkey, (seen, nickname))| Participant {
                pubkey: pubkey.clone(),
                nickname: nickname.clone(),
                last_seen_ms: *seen,
            })
            .collect();
        list.sort_by(|a, b| b.last_seen_ms.cmp(&a.last_seen_ms).then_with(|| a.pubkey.cmp(&b.pubkey)));
        list
    }
}

/// Relay ingress is adversarial: a valid signature proves one key, not a
/// right to unbounded work, so cap accepted events overall and per signer.
#[derive(Default)]
pub(crate) struct InboundLimit {
    times: Vec<u64>,
    by_signer: HashMap<String, Vec<u64>>,
}

impl InboundLimit {
    pub(crate) fn allow(&mut self, signer: &str, now_ms: u64) -> bool {
        let cutoff = now_ms.saturating_sub(WINDOW_MS);
        self.times.retain(|t| *t >= cutoff);
        if self.times.len() >= INBOUND_PER_MINUTE {
            return false;
        }
        let times = self.by_signer.entry(signer.to_string()).or_default();
        times.retain(|t| *t >= cutoff);
        if times.len() >= INBOUND_PER_MINUTE_PER_SIGNER {
            return false;
        }
        times.push(now_ms);
        self.times.push(now_ms);
        if self.by_signer.len() > MAX_TRACKED_SIGNERS {
            self.by_signer.retain(|_, t| t.iter().any(|t| *t >= cutoff));
        }
        true
    }
}

#[cfg(test)]
#[path = "people_tests.rs"]
mod tests;
