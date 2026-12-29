//! Vouch attestations (`NoisePayloadType::Vouch`, iOS `VouchAttestation.swift`):
//! "I verified this identity", signed by the voucher and sent inside a Noise
//! session to another peer the voucher verified.
//!
//! One attestation is a TLV with a one-byte length:
//! - 0x01 vouchee fingerprint (32 bytes, SHA-256 of their Noise static key)
//! - 0x02 vouchee Ed25519 signing key (32 bytes)
//! - 0x03 timestamp (u64 BE ms, exactly 8 bytes)
//! - 0x04 signature (64-byte Ed25519 over [`VouchAttestation::signable_bytes`])
//!
//! Unknown TLVs are skipped and a repeated one replaces the earlier; a field
//! of the wrong size, a truncated value or a lone trailing byte rejects the
//! attestation, as on iOS.
//!
//! A batch is a count byte, then per attestation a u16 BE length and its
//! bytes. Readers stop at [`MAX_BATCH`] and drop a malformed entry without
//! dropping the rest.

pub const FINGERPRINT_LEN: usize = 32;
pub const KEY_LEN: usize = 32;
pub const SIGNATURE_LEN: usize = 64;
/// At most this many attestations travel in one batch.
pub const MAX_BATCH: usize = 16;
/// An attestation older than 30 days no longer counts.
pub const MAX_AGE_MS: u64 = 30 * 24 * 60 * 60 * 1000;
/// Nor does one dated more than an hour ahead of our clock.
pub const MAX_CLOCK_SKEW_MS: u64 = 60 * 60 * 1000;
const SIGNING_CONTEXT: &[u8] = b"bitchat-vouch-v1";

const T_FINGERPRINT: u8 = 0x01;
const T_SIGNING_KEY: u8 = 0x02;
const T_TIMESTAMP: u8 = 0x03;
const T_SIGNATURE: u8 = 0x04;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VouchAttestation {
    pub vouchee_fingerprint: [u8; FINGERPRINT_LEN],
    pub vouchee_signing_key: [u8; KEY_LEN],
    pub timestamp_ms: u64,
    pub signature: [u8; SIGNATURE_LEN],
}

impl VouchAttestation {
    /// Context, fingerprint, key, then the timestamp as u64 BE.
    pub fn signable_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(SIGNING_CONTEXT.len() + FINGERPRINT_LEN + KEY_LEN + 8);
        out.extend_from_slice(SIGNING_CONTEXT);
        out.extend_from_slice(&self.vouchee_fingerprint);
        out.extend_from_slice(&self.vouchee_signing_key);
        out.extend_from_slice(&self.timestamp_ms.to_be_bytes());
        out
    }

    pub fn fingerprint_hex(&self) -> String {
        crate::hexutil::encode(&self.vouchee_fingerprint)
    }

    /// iOS `isExpired`: older than 30 days, or more than an hour ahead.
    pub fn is_expired(&self, now_ms: u64) -> bool {
        is_outside_window(self.timestamp_ms, now_ms)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 * 2 + FINGERPRINT_LEN + KEY_LEN + 8 + SIGNATURE_LEN);
        for (tag, value) in [
            (T_FINGERPRINT, &self.vouchee_fingerprint[..]),
            (T_SIGNING_KEY, &self.vouchee_signing_key[..]),
            (T_TIMESTAMP, &self.timestamp_ms.to_be_bytes()[..]),
            (T_SIGNATURE, &self.signature[..]),
        ] {
            out.push(tag);
            // Every value is a fixed size well under 256.
            out.push(value.len() as u8);
            out.extend_from_slice(value);
        }
        out
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        let (mut fingerprint, mut key, mut timestamp, mut signature) = (None, None, None, None);
        let mut rest = data;
        while !rest.is_empty() {
            let [tag, len, tail @ ..] = rest else { return None };
            let value = tail.get(..usize::from(*len))?;
            rest = &tail[value.len()..];
            match *tag {
                T_FINGERPRINT => fingerprint = Some(<[u8; FINGERPRINT_LEN]>::try_from(value).ok()?),
                T_SIGNING_KEY => key = Some(<[u8; KEY_LEN]>::try_from(value).ok()?),
                T_TIMESTAMP => timestamp = Some(u64::from_be_bytes(<[u8; 8]>::try_from(value).ok()?)),
                T_SIGNATURE => signature = Some(<[u8; SIGNATURE_LEN]>::try_from(value).ok()?),
                _ => {}
            }
        }
        Some(Self {
            vouchee_fingerprint: fingerprint?,
            vouchee_signing_key: key?,
            timestamp_ms: timestamp?,
            signature: signature?,
        })
    }
}

/// The age window both the attestation and a stored vouch must sit in.
pub fn is_outside_window(timestamp_ms: u64, now_ms: u64) -> bool {
    now_ms.saturating_sub(timestamp_ms) > MAX_AGE_MS || timestamp_ms.saturating_sub(now_ms) > MAX_CLOCK_SKEW_MS
}

/// `None` for an empty batch or one over [`MAX_BATCH`].
pub fn encode_batch(attestations: &[VouchAttestation]) -> Option<Vec<u8>> {
    if attestations.is_empty() || attestations.len() > MAX_BATCH {
        return None;
    }
    let mut out = vec![attestations.len() as u8];
    for attestation in attestations {
        let encoded = attestation.encode();
        out.extend_from_slice(&u16::try_from(encoded.len()).ok()?.to_be_bytes());
        out.extend_from_slice(&encoded);
    }
    Some(out)
}

/// iOS `decodeList`: at most the declared count, capped at [`MAX_BATCH`];
/// a truncated entry ends the batch, a malformed one is skipped.
pub fn decode_batch(data: &[u8]) -> Vec<VouchAttestation> {
    let Some((&declared, mut rest)) = data.split_first() else {
        return Vec::new();
    };
    let limit = usize::from(declared).min(MAX_BATCH);
    let mut out = Vec::new();
    while out.len() < limit && !rest.is_empty() {
        let [hi, lo, tail @ ..] = rest else { break };
        let Some(entry) = tail.get(..usize::from(u16::from_be_bytes([*hi, *lo]))) else { break };
        rest = &tail[entry.len()..];
        out.extend(VouchAttestation::decode(entry));
    }
    out
}

#[cfg(test)]
#[path = "vouch_tests.rs"]
mod tests;
