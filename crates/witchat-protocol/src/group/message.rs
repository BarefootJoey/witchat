//! Group messages (iOS `GroupMessageEnvelope`, `GroupCrypto` inner TLV).
//!
//! Envelope, in clear: 0x01 group ID (16), 0x02 epoch (u32 BE), 0x03 nonce
//! (12), 0x04 ciphertext with its 16-byte tag, 0x05 silent-telemetry flag.
//! The AEAD binds the group ID and epoch as associated data ([`GroupMessageEnvelope::aad`]).
//!
//! Sealed inner TLV: 0x01 message ID, 0x02 sender signing key (32),
//! 0x03 nickname, 0x04 timestamp (u64 BE ms), 0x05 text, 0x06 v1 signature,
//! 0x07-0x09 Nostr binding, 0x0A Crew location (15), 0x0B Crew check-in (2),
//! 0x0C Crew telemetry signature, 0x0D v2 signature.

use super::{be_u32, be_u64, parse, put, GroupId, GROUP_ID_LEN, NONCE_LEN, SIGNATURE_LEN, TAG_LEN};

pub const CREW_LOCATION_LEN: usize = 15;
pub const CREW_CHECK_IN_LEN: usize = 2;

const MESSAGE_DOMAIN_V1: &[u8] = b"bitchat-group-msg-v1";
const MESSAGE_DOMAIN_V2: &[u8] = b"bitchat-group-msg-v2";
const NOSTR_BINDING_DOMAIN: &[u8] = b"bitchat-group-nostr-bind-v1";
const CREW_TELEMETRY_DOMAIN: &[u8] = b"bitchat-crew-v1";

const E_GROUP_ID: u8 = 0x01;
const E_EPOCH: u8 = 0x02;
const E_NONCE: u8 = 0x03;
const E_CIPHERTEXT: u8 = 0x04;
const E_SILENT: u8 = 0x05;

const I_MESSAGE_ID: u8 = 0x01;
const I_SENDER_KEY: u8 = 0x02;
const I_NICKNAME: u8 = 0x03;
const I_TIMESTAMP: u8 = 0x04;
const I_CONTENT: u8 = 0x05;
const I_SIGNATURE: u8 = 0x06;
const I_NOSTR_PUBKEY: u8 = 0x07;
const I_NOSTR_ED_SIG: u8 = 0x08;
const I_NOSTR_SCHNORR_SIG: u8 = 0x09;
const I_CREW_LOCATION: u8 = 0x0A;
const I_CREW_CHECK_IN: u8 = 0x0B;
const I_CREW_SIG: u8 = 0x0C;
const I_SIGNATURE_V2: u8 = 0x0D;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupMessageEnvelope {
    pub group_id: GroupId,
    pub epoch: u32,
    pub nonce: [u8; NONCE_LEN],
    /// Ciphertext followed by the 16-byte Poly1305 tag.
    pub ciphertext: Vec<u8>,
    /// A Crew Radar beacon with no text, so nothing should notify.
    pub silent_telemetry: bool,
}

impl GroupMessageEnvelope {
    /// Group ID then epoch (u32 BE), the AEAD's associated data, so a
    /// ciphertext cannot be replayed into another group or epoch.
    pub fn aad(&self) -> Vec<u8> {
        let mut aad = self.group_id.to_vec();
        aad.extend_from_slice(&self.epoch.to_be_bytes());
        aad
    }

    pub fn encode(&self) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(self.ciphertext.len() + GROUP_ID_LEN + NONCE_LEN + 20);
        put(&mut out, E_GROUP_ID, &self.group_id)?;
        put(&mut out, E_EPOCH, &self.epoch.to_be_bytes())?;
        put(&mut out, E_NONCE, &self.nonce)?;
        put(&mut out, E_CIPHERTEXT, &self.ciphertext)?;
        if self.silent_telemetry {
            put(&mut out, E_SILENT, &[0x01])?;
        }
        Some(out)
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        let (mut group_id, mut epoch, mut nonce, mut ciphertext, mut silent) = (None, None, None, None, false);
        for (tag, value) in parse(data)? {
            match tag {
                E_GROUP_ID => group_id = value.try_into().ok().or(group_id),
                E_EPOCH => epoch = be_u32(value),
                E_NONCE => nonce = value.try_into().ok().or(nonce),
                E_CIPHERTEXT if !value.is_empty() => ciphertext = Some(value.to_vec()),
                E_SILENT if value == [0x01] => silent = true,
                _ => {}
            }
        }
        Some(Self {
            group_id: group_id?,
            epoch: epoch?,
            nonce: nonce?,
            ciphertext: ciphertext?,
            silent_telemetry: silent,
        })
    }

    /// Whether the ciphertext is long enough to hold a tag and at least one
    /// byte, which iOS requires before opening.
    pub fn has_body(&self) -> bool {
        self.ciphertext.len() > TAG_LEN
    }
}

/// A sender's claim to an x-only Nostr key, signed both ways.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NostrBinding {
    pub pubkey: [u8; 32],
    pub ed25519_signature: [u8; SIGNATURE_LEN],
    pub schnorr_signature: [u8; SIGNATURE_LEN],
}

/// The decrypted body of a group message, signatures not yet checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInner {
    pub message_id: String,
    pub sender_signing_key: [u8; 32],
    pub sender_nickname: String,
    pub timestamp_ms: u64,
    pub content: String,
    pub signature: [u8; SIGNATURE_LEN],
    pub signature_v2: Option<[u8; SIGNATURE_LEN]>,
    pub nostr_binding: Option<NostrBinding>,
    pub crew_location: Option<[u8; CREW_LOCATION_LEN]>,
    pub crew_check_in: Option<[u8; CREW_CHECK_IN_LEN]>,
    pub crew_signature: Option<[u8; SIGNATURE_LEN]>,
}

impl GroupInner {
    /// Same field order as iOS `sealMessage`.
    pub fn encode(&self) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(self.content.len() + 256);
        put(&mut out, I_MESSAGE_ID, self.message_id.as_bytes())?;
        put(&mut out, I_SENDER_KEY, &self.sender_signing_key)?;
        put(&mut out, I_NICKNAME, self.sender_nickname.as_bytes())?;
        put(&mut out, I_TIMESTAMP, &self.timestamp_ms.to_be_bytes())?;
        put(&mut out, I_CONTENT, self.content.as_bytes())?;
        put(&mut out, I_SIGNATURE, &self.signature)?;
        if let Some(sig) = &self.signature_v2 {
            put(&mut out, I_SIGNATURE_V2, sig)?;
        }
        if let Some(b) = &self.nostr_binding {
            put(&mut out, I_NOSTR_PUBKEY, &b.pubkey)?;
            put(&mut out, I_NOSTR_ED_SIG, &b.ed25519_signature)?;
            put(&mut out, I_NOSTR_SCHNORR_SIG, &b.schnorr_signature)?;
        }
        if let Some(sig) = &self.crew_signature {
            if let Some(loc) = &self.crew_location {
                put(&mut out, I_CREW_LOCATION, loc)?;
            }
            if let Some(check) = &self.crew_check_in {
                put(&mut out, I_CREW_CHECK_IN, check)?;
            }
            put(&mut out, I_CREW_SIG, sig)?;
        }
        Some(out)
    }

    /// `None` without a non-empty message ID, a sender key, nickname,
    /// timestamp, text and v1 signature. The nickname and text may be empty,
    /// as in iOS's silent crew beacons. The Nostr binding is kept only
    /// when all three of its parts are present.
    pub fn decode(data: &[u8]) -> Option<Self> {
        let mut message_id = None;
        let mut sender = None;
        let mut nickname = None;
        let mut timestamp = None;
        let mut content = None;
        let mut signature = None;
        let mut signature_v2 = None;
        let (mut nostr_key, mut nostr_ed, mut nostr_schnorr) = (None, None, None);
        let (mut location, mut check_in, mut crew_sig) = (None, None, None);
        let text = |v: &[u8]| std::str::from_utf8(v).ok().map(str::to_owned);
        for (tag, v) in parse(data)? {
            match tag {
                I_MESSAGE_ID => message_id = text(v),
                I_SENDER_KEY => sender = v.try_into().ok().or(sender),
                I_NICKNAME => nickname = text(v),
                I_TIMESTAMP => timestamp = be_u64(v),
                I_CONTENT => content = text(v),
                I_SIGNATURE => signature = v.try_into().ok().or(signature),
                I_SIGNATURE_V2 => signature_v2 = v.try_into().ok().or(signature_v2),
                I_NOSTR_PUBKEY => nostr_key = v.try_into().ok().or(nostr_key),
                I_NOSTR_ED_SIG => nostr_ed = v.try_into().ok().or(nostr_ed),
                I_NOSTR_SCHNORR_SIG => nostr_schnorr = v.try_into().ok().or(nostr_schnorr),
                I_CREW_LOCATION => location = v.try_into().ok().or(location),
                I_CREW_CHECK_IN => check_in = v.try_into().ok().or(check_in),
                I_CREW_SIG => crew_sig = v.try_into().ok().or(crew_sig),
                _ => {}
            }
        }
        let nostr_binding = match (nostr_key, nostr_ed, nostr_schnorr) {
            (Some(pubkey), Some(ed25519_signature), Some(schnorr_signature)) => {
                Some(NostrBinding { pubkey, ed25519_signature, schnorr_signature })
            }
            _ => None,
        };
        Some(Self {
            message_id: message_id.filter(|id: &String| !id.is_empty())?,
            sender_signing_key: sender?,
            sender_nickname: nickname?,
            timestamp_ms: timestamp?,
            content: content?,
            signature: signature?,
            signature_v2,
            nostr_binding,
            crew_location: location,
            crew_check_in: check_in,
            crew_signature: crew_sig,
        })
    }
}

/// v1 message bytes: domain, group ID, epoch, message ID, timestamp, text,
/// with no length prefixes. Still sent and checked for older clients.
pub fn message_signing_content(
    group_id: &GroupId,
    epoch: u32,
    message_id: &str,
    timestamp_ms: u64,
    content: &str,
) -> Vec<u8> {
    let mut out = MESSAGE_DOMAIN_V1.to_vec();
    out.extend_from_slice(group_id);
    out.extend_from_slice(&epoch.to_be_bytes());
    out.extend_from_slice(message_id.as_bytes());
    out.extend_from_slice(&timestamp_ms.to_be_bytes());
    out.extend_from_slice(content.as_bytes());
    out
}

/// v2 message bytes: u32 BE length prefixes on every variable field, and the
/// nickname bound in, so another member cannot spoof a sender's name.
pub fn message_signing_content_v2(
    group_id: &GroupId,
    epoch: u32,
    message_id: &str,
    nickname: &str,
    timestamp_ms: u64,
    content: &str,
) -> Option<Vec<u8>> {
    let mut out = MESSAGE_DOMAIN_V2.to_vec();
    out.extend_from_slice(group_id);
    out.extend_from_slice(&epoch.to_be_bytes());
    prefixed(&mut out, message_id.as_bytes())?;
    prefixed(&mut out, nickname.as_bytes())?;
    out.extend_from_slice(&timestamp_ms.to_be_bytes());
    prefixed(&mut out, content.as_bytes())?;
    Some(out)
}

fn prefixed(out: &mut Vec<u8>, bytes: &[u8]) -> Option<()> {
    out.extend_from_slice(&u32::try_from(bytes.len()).ok()?.to_be_bytes());
    out.extend_from_slice(bytes);
    Some(())
}

/// What both halves of a [`NostrBinding`] sign (the Schnorr half signs its SHA-256).
pub fn nostr_binding_content(sender_signing_key: &[u8; 32], nostr_pubkey: &[u8; 32]) -> Vec<u8> {
    let mut out = NOSTR_BINDING_DOMAIN.to_vec();
    out.extend_from_slice(sender_signing_key);
    out.extend_from_slice(nostr_pubkey);
    out
}

/// What the Crew telemetry signature (0x0C) covers; a missing part counts
/// as a zero length.
pub fn crew_telemetry_signing_content(
    group_id: &GroupId,
    epoch: u32,
    message_id: &str,
    timestamp_ms: u64,
    location: Option<&[u8]>,
    check_in: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let mut out = CREW_TELEMETRY_DOMAIN.to_vec();
    out.extend_from_slice(group_id);
    out.extend_from_slice(&epoch.to_be_bytes());
    out.extend_from_slice(message_id.as_bytes());
    out.extend_from_slice(&timestamp_ms.to_be_bytes());
    for part in [location, check_in] {
        let part = part.unwrap_or_default();
        out.push(u8::try_from(part.len()).ok()?);
        out.extend_from_slice(part);
    }
    Some(out)
}

#[cfg(test)]
#[path = "message_tests.rs"]
mod tests;
