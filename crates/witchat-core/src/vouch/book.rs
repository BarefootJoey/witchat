//! What iOS `SecureIdentityStateManager` keeps for vouching, as one value
//! the app seals with the rest of who-you-know: accepted vouches, when we
//! last sent each peer a batch, and the signing key a session or a vouch
//! proved for each fingerprint.
//!
//! Who *we* verified stays the app's; every rule here takes it as `verified`.
//! Validity is recomputed on read, so unverifying a voucher retires the
//! vouches it gave without deleting them (iOS `validVouchers`).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use witchat_protocol::vouch::{is_outside_window, MAX_AGE_MS};

/// iOS `maxVouchersPerVouchee`: the most recent vouchers kept per vouchee.
pub const MAX_VOUCHERS_PER_VOUCHEE: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VouchRecord {
    pub voucher: String,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VouchBook {
    /// Vouchee fingerprint to its vouchers, newest first.
    #[serde(default)]
    pub vouches: BTreeMap<String, Vec<VouchRecord>>,
    /// Fingerprint to when we last sent it a batch (ms).
    #[serde(default)]
    pub batch_sent: BTreeMap<String, u64>,
    /// Fingerprint to the hex signing key a session or a vouch bound to it.
    #[serde(default)]
    pub bound_keys: BTreeMap<String, String>,
}

impl VouchBook {
    /// iOS `recordVouch`: the voucher must be verified by us, not the
    /// vouchee itself, and the vouchee not already verified; the timestamp
    /// must be inside the window; a voucher seen again keeps its newest
    /// time; only the most recent [`MAX_VOUCHERS_PER_VOUCHEE`] stay. True
    /// when the vouch was stored or refreshed.
    pub fn record(
        &mut self,
        vouchee: &str,
        voucher: &str,
        timestamp_ms: u64,
        now_ms: u64,
        verified: &HashMap<String, u64>,
    ) -> bool {
        if vouchee == voucher || !verified.contains_key(voucher) || verified.contains_key(vouchee) {
            return false;
        }
        if is_outside_window(timestamp_ms, now_ms) {
            return false;
        }
        let mut records = self.vouches.get(vouchee).cloned().unwrap_or_default();
        match records.iter_mut().find(|r| r.voucher == voucher) {
            Some(existing) => existing.timestamp_ms = existing.timestamp_ms.max(timestamp_ms),
            None => records.push(VouchRecord { voucher: voucher.to_string(), timestamp_ms }),
        }
        records.sort_by_key(|r| std::cmp::Reverse(r.timestamp_ms));
        records.truncate(MAX_VOUCHERS_PER_VOUCHEE);
        if !records.iter().any(|r| r.voucher == voucher) {
            return false;
        }
        self.vouches.insert(vouchee.to_string(), records);
        true
    }

    /// iOS `validVouchers`: vouchers we still verify, within 30 days.
    pub fn valid_vouchers<'a>(
        &'a self,
        fingerprint: &'a str,
        now_ms: u64,
        verified: &'a HashMap<String, u64>,
    ) -> impl Iterator<Item = &'a VouchRecord> + 'a {
        self.vouches.get(fingerprint).into_iter().flatten().filter(move |r| {
            r.voucher != fingerprint
                && verified.contains_key(&r.voucher)
                && now_ms.saturating_sub(r.timestamp_ms) <= MAX_AGE_MS
        })
    }

    /// iOS `isVouched`: not verified by us, with at least one valid voucher.
    pub fn is_vouched(&self, fingerprint: &str, now_ms: u64, verified: &HashMap<String, u64>) -> bool {
        !verified.contains_key(fingerprint) && self.valid_vouchers(fingerprint, now_ms, verified).next().is_some()
    }

    /// Bind `key_hex` to `fingerprint`; true when that changed anything.
    pub fn bind(&mut self, fingerprint: &str, key_hex: &str) -> bool {
        self.bound_keys.insert(fingerprint.to_string(), key_hex.to_string()).as_deref() != Some(key_hex)
    }
}

/// iOS `mostRecentlyVerifiedFingerprints`: newest verification first, ties
/// and unknown times (0) broken by fingerprint, descending.
pub fn most_recently_verified(verified: &HashMap<String, u64>, limit: usize, excluding: &str) -> Vec<String> {
    let mut ordered: Vec<(&u64, &String)> =
        verified.iter().filter(|(fp, _)| *fp != excluding).map(|(fp, at)| (at, fp)).collect();
    ordered.sort_by(|a, b| b.cmp(a));
    ordered.into_iter().take(limit).map(|(_, fp)| fp.clone()).collect()
}
