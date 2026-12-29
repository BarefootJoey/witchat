//! Private groups wire formats (iOS `GroupProtocol.swift`, `GroupModels.swift`).
//!
//! - [`GroupStatePayload`]: admin-signed group state, sent inside Noise as
//!   `GroupInvite` (0x06) or `GroupKeyUpdate` (0x07).
//! - [`GroupMessageEnvelope`]: the `MessageType::GroupMessage` (0x25)
//!   payload. Only the group ID, epoch and nonce travel in clear; the sealed
//!   [`GroupInner`] carries the sender, text and signatures.
//! - [`GroupKeySyncRequest`]: a member asking an admin to replay the latest
//!   state, sent as a `GroupKeyUpdate` with a magic prefix.
//!
//! All three are TLVs with a one-byte type and a **two-byte** BE length.
//! Unknown types are skipped, and a value of the wrong size is ignored as if
//! absent, as on iOS. This crate only frames bytes and builds the bytes that
//! get signed; signing, verifying and sealing live in `witchat-crypto`.

mod keysync;
mod message;
mod state;
#[cfg(test)]
mod tests;

pub use keysync::GroupKeySyncRequest;
pub use message::{
    crew_telemetry_signing_content, message_signing_content, message_signing_content_v2, nostr_binding_content,
    GroupInner, GroupMessageEnvelope, NostrBinding, CREW_CHECK_IN_LEN, CREW_LOCATION_LEN,
};
pub use state::GroupStatePayload;

use sha2::{Digest, Sha256};

pub const MAX_MEMBERS: usize = 64;
pub const MAX_GROUPS: usize = 64;
/// Group names are at most 40 characters and 160 UTF-8 bytes.
pub const MAX_NAME_CHARS: usize = 40;
pub const MAX_NAME_BYTES: usize = 160;
pub const GROUP_ID_LEN: usize = 16;
pub const KEY_LEN: usize = 32;
pub const NONCE_LEN: usize = 12;
pub const TAG_LEN: usize = 16;
pub const SIGNATURE_LEN: usize = 64;
/// Roster nicknames are cut to at most this many UTF-8 bytes.
pub const MAX_NICKNAME_BYTES: usize = 64;

pub type Fingerprint = [u8; 32];
pub type GroupId = [u8; GROUP_ID_LEN];

/// One member as pinned in the signed roster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupMember {
    /// SHA-256 of the member's Noise static key.
    pub fingerprint: Fingerprint,
    /// The member's Ed25519 signing key.
    pub signing_key: [u8; 32],
    /// Nickname at invite time, shown when the member is offline.
    pub nickname: String,
    /// x-only Nostr key the admin distributes so members can reach each
    /// other over Nostr (iOS `nostrPubkeyHex`). Kept, not yet used.
    pub nostr_pubkey: Option<[u8; 32]>,
}

pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Lowercase hex, which is what iOS hashes when a signature covers a
/// fingerprint (`hexEncodedString()`).
pub(crate) fn hex(bytes: &[u8]) -> String {
    crate::hexutil::encode(bytes)
}

/// Appends a (type, u16 BE length, value) triple; `None` if the value does
/// not fit, so an oversize field fails instead of shipping a truncated one.
pub(crate) fn put(out: &mut Vec<u8>, tag: u8, value: &[u8]) -> Option<()> {
    let len = u16::try_from(value.len()).ok()?;
    out.push(tag);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(value);
    Some(())
}

/// Every (type, value) pair in order; `None` on broken framing.
pub(crate) fn parse(mut data: &[u8]) -> Option<Vec<(u8, &[u8])>> {
    let mut fields = Vec::new();
    while !data.is_empty() {
        let [tag, hi, lo, rest @ ..] = data else { return None };
        let len = usize::from(u16::from_be_bytes([*hi, *lo]));
        if rest.len() < len {
            return None;
        }
        let (value, tail) = rest.split_at(len);
        fields.push((*tag, value));
        data = tail;
    }
    Some(fields)
}

pub(crate) fn be_u32(value: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(value.try_into().ok()?))
}

pub(crate) fn be_u64(value: &[u8]) -> Option<u64> {
    Some(u64::from_be_bytes(value.try_into().ok()?))
}

/// Count byte, then per member fingerprint, signing key, and a
/// length-prefixed nickname. State signatures cover the SHA-256 of these
/// exact bytes. `None` over [`MAX_MEMBERS`].
pub fn encode_roster(members: &[GroupMember]) -> Option<Vec<u8>> {
    if members.len() > MAX_MEMBERS {
        return None;
    }
    let mut out = vec![members.len() as u8];
    for member in members {
        out.extend_from_slice(&member.fingerprint);
        out.extend_from_slice(&member.signing_key);
        let nick = truncate_utf8(&member.nickname, MAX_NICKNAME_BYTES);
        out.push(nick.len() as u8);
        out.extend_from_slice(nick.as_bytes());
    }
    Some(out)
}

/// Inverse of [`encode_roster`]; rejects trailing bytes, invalid UTF-8 and
/// more than [`MAX_MEMBERS`]. Routing keys are filled in by the state decoder.
pub fn decode_roster(data: &[u8]) -> Option<Vec<GroupMember>> {
    let (&count, mut rest) = data.split_first()?;
    if usize::from(count) > MAX_MEMBERS {
        return None;
    }
    let mut members = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        if rest.len() < 65 {
            return None;
        }
        let (fingerprint, tail) = rest.split_at(32);
        let (signing_key, tail) = tail.split_at(32);
        let (&nick_len, tail) = tail.split_first()?;
        let nick_len = usize::from(nick_len);
        if tail.len() < nick_len {
            return None;
        }
        let (nick, tail) = tail.split_at(nick_len);
        members.push(GroupMember {
            fingerprint: fingerprint.try_into().ok()?,
            signing_key: signing_key.try_into().ok()?,
            nickname: std::str::from_utf8(nick).ok()?.to_owned(),
            nostr_pubkey: None,
        });
        rest = tail;
    }
    rest.is_empty().then_some(members)
}

/// The longest prefix of `text` within `max` bytes that ends on a char
/// boundary, so the cut never splits a multi-byte character.
pub fn truncate_utf8(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
