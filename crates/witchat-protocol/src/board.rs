//! Mesh board payloads (`MessageType::BoardPost`, iOS `BoardPackets.swift`):
//! signed public notices that live until an author-chosen expiry (at most
//! 7 days), and signed tombstones that delete them.
//!
//! TLV (type u8, length u16 BE, value):
//! - 0x01 kind (u8): 0x01 post, 0x02 tombstone
//! - 0x02 post id (16 random bytes)
//! - 0x03 geohash (UTF-8, empty for the mesh board, at most 12 chars)
//! - 0x04 content (UTF-8, 1..=512 bytes) [post]
//! - 0x05 author signing key (32-byte Ed25519 public key)
//! - 0x06 author nickname (UTF-8, at most 64 bytes)
//! - 0x07 created at (u64 BE ms) [post]
//! - 0x08 expires at (u64 BE ms, at most 7 days after creation) [post]
//! - 0x09 flags (u8, bit 0 urgent) [post]
//! - 0x0A signature (64-byte Ed25519)
//! - 0x0B deleted at (u64 BE ms) [tombstone]
//!
//! Unknown TLVs are skipped; a repeated TLV replaces the earlier one, and
//! fewer than three trailing bytes end the payload, as on iOS.

pub const POST_ID_LEN: usize = 16;
pub const KEY_LEN: usize = 32;
pub const SIGNATURE_LEN: usize = 64;
pub const CONTENT_MAX_BYTES: usize = 512;
pub const NICKNAME_MAX_BYTES: usize = 64;
pub const GEOHASH_MAX_LEN: usize = 12;
/// A post may live at most 7 days past its creation time.
pub const MAX_LIFETIME_MS: u64 = 7 * 24 * 60 * 60 * 1000;
pub const URGENT: u8 = 0x01;
const POST_CONTEXT: &[u8] = b"bitchat-board-v1";
const TOMBSTONE_CONTEXT: &[u8] = b"bitchat-board-del-v1";
const GEOHASH_ALPHABET: &[u8] = b"0123456789bcdefghjkmnpqrstuvwxyz";

const T_KIND: u8 = 0x01;
const T_POST_ID: u8 = 0x02;
const T_GEOHASH: u8 = 0x03;
const T_CONTENT: u8 = 0x04;
const T_AUTHOR_KEY: u8 = 0x05;
const T_NICKNAME: u8 = 0x06;
const T_CREATED_AT: u8 = 0x07;
const T_EXPIRES_AT: u8 = 0x08;
const T_FLAGS: u8 = 0x09;
const T_SIGNATURE: u8 = 0x0A;
const T_DELETED_AT: u8 = 0x0B;
const KIND_POST: u8 = 0x01;
const KIND_TOMBSTONE: u8 = 0x02;

/// A signed board notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardPost {
    pub post_id: [u8; POST_ID_LEN],
    /// Empty for the mesh board, else the board's geohash.
    pub geohash: String,
    pub content: String,
    pub author_key: [u8; KEY_LEN],
    pub nickname: String,
    pub created_at: u64,
    pub expires_at: u64,
    pub flags: u8,
    pub signature: [u8; SIGNATURE_LEN],
}

impl BoardPost {
    pub fn is_urgent(&self) -> bool {
        self.flags & URGENT != 0
    }

    /// What the signature covers. Variable fields are length-prefixed so
    /// no two field combinations produce the same bytes.
    pub fn signable_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(1 + POST_CONTEXT.len() + 160 + self.content.len());
        context(&mut out, POST_CONTEXT);
        out.extend_from_slice(&self.post_id);
        length_prefixed(&mut out, self.geohash.as_bytes());
        length_prefixed(&mut out, self.content.as_bytes());
        out.extend_from_slice(&self.author_key);
        length_prefixed(&mut out, self.nickname.as_bytes());
        out.extend_from_slice(&self.created_at.to_be_bytes());
        out.extend_from_slice(&self.expires_at.to_be_bytes());
        out.push(self.flags);
        out
    }
}

/// A signed deletion. Only the post's author key can make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardTombstone {
    pub post_id: [u8; POST_ID_LEN],
    pub author_key: [u8; KEY_LEN],
    pub deleted_at: u64,
    pub signature: [u8; SIGNATURE_LEN],
}

impl BoardTombstone {
    pub fn signable_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(1 + TOMBSTONE_CONTEXT.len() + POST_ID_LEN + 8);
        context(&mut out, TOMBSTONE_CONTEXT);
        out.extend_from_slice(&self.post_id);
        out.extend_from_slice(&self.deleted_at.to_be_bytes());
        out
    }
}

/// A decoded board payload. Decoding checks shape only; the caller must
/// verify the signature before storing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardWire {
    Post(BoardPost),
    Tombstone(BoardTombstone),
}

impl BoardWire {
    pub fn post_id(&self) -> &[u8; POST_ID_LEN] {
        match self {
            Self::Post(p) => &p.post_id,
            Self::Tombstone(t) => &t.post_id,
        }
    }

    pub fn author_key(&self) -> &[u8; KEY_LEN] {
        match self {
            Self::Post(p) => &p.author_key,
            Self::Tombstone(t) => &t.author_key,
        }
    }

    pub fn signature(&self) -> &[u8; SIGNATURE_LEN] {
        match self {
            Self::Post(p) => &p.signature,
            Self::Tombstone(t) => &t.signature,
        }
    }

    pub fn signable_bytes(&self) -> Vec<u8> {
        match self {
            Self::Post(p) => p.signable_bytes(),
            Self::Tombstone(t) => t.signable_bytes(),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            Self::Post(p) => {
                tlv(&mut out, T_KIND, &[KIND_POST]);
                tlv(&mut out, T_POST_ID, &p.post_id);
                tlv(&mut out, T_GEOHASH, p.geohash.as_bytes());
                tlv(&mut out, T_CONTENT, p.content.as_bytes());
                tlv(&mut out, T_AUTHOR_KEY, &p.author_key);
                tlv(&mut out, T_NICKNAME, p.nickname.as_bytes());
                tlv(&mut out, T_CREATED_AT, &p.created_at.to_be_bytes());
                tlv(&mut out, T_EXPIRES_AT, &p.expires_at.to_be_bytes());
                tlv(&mut out, T_FLAGS, &[p.flags]);
                tlv(&mut out, T_SIGNATURE, &p.signature);
            }
            Self::Tombstone(t) => {
                tlv(&mut out, T_KIND, &[KIND_TOMBSTONE]);
                tlv(&mut out, T_POST_ID, &t.post_id);
                tlv(&mut out, T_AUTHOR_KEY, &t.author_key);
                tlv(&mut out, T_DELETED_AT, &t.deleted_at.to_be_bytes());
                tlv(&mut out, T_SIGNATURE, &t.signature);
            }
        }
        out
    }

    /// iOS `BoardWire.decode`: a field of the wrong size rejects the whole
    /// payload, even when the kind does not use it.
    pub fn decode(data: &[u8]) -> Option<Self> {
        let mut f = Fields::default();
        let mut rest = data;
        while rest.len() >= 3 {
            let ty = rest[0];
            let len = u16::from_be_bytes([rest[1], rest[2]]) as usize;
            let value = rest.get(3..3 + len)?;
            rest = &rest[3 + len..];
            f.take(ty, value)?;
        }
        let (post_id, author_key, signature) = (f.post_id?, f.author_key?, f.signature?);
        match f.kind? {
            KIND_POST => {
                let (created_at, expires_at) = (f.created_at?, f.expires_at?);
                let (geohash, content, nickname, flags) = (f.geohash?, f.content?, f.nickname?, f.flags?);
                let valid = !content.is_empty()
                    && geohash.bytes().all(|b| GEOHASH_ALPHABET.contains(&b))
                    && expires_at > created_at
                    && expires_at - created_at <= MAX_LIFETIME_MS;
                valid.then_some(Self::Post(BoardPost {
                    post_id,
                    geohash,
                    content,
                    author_key,
                    nickname,
                    created_at,
                    expires_at,
                    flags,
                    signature,
                }))
            }
            KIND_TOMBSTONE => {
                Some(Self::Tombstone(BoardTombstone { post_id, author_key, deleted_at: f.deleted_at?, signature }))
            }
            _ => None,
        }
    }
}

/// iOS `BoardWire.urgentFlag(in:)`: a cheap peek for relay policy.
pub fn urgent_flag(data: &[u8]) -> bool {
    let mut rest = data;
    while rest.len() >= 3 {
        let ty = rest[0];
        let len = u16::from_be_bytes([rest[1], rest[2]]) as usize;
        let Some(value) = rest.get(3..3 + len) else { return false };
        if ty == T_FLAGS && len == 1 {
            return value[0] & URGENT != 0;
        }
        rest = &rest[3 + len..];
    }
    false
}

/// Decoder state. A text field that is not UTF-8 decodes to `None`, as
/// Swift's `String(data:encoding:)` does, so a post carrying one is rejected.
#[derive(Default)]
struct Fields {
    kind: Option<u8>,
    post_id: Option<[u8; POST_ID_LEN]>,
    geohash: Option<String>,
    content: Option<String>,
    author_key: Option<[u8; KEY_LEN]>,
    nickname: Option<String>,
    created_at: Option<u64>,
    expires_at: Option<u64>,
    flags: Option<u8>,
    signature: Option<[u8; SIGNATURE_LEN]>,
    deleted_at: Option<u64>,
}

impl Fields {
    /// `None` rejects the payload: a size limit or exact length is broken,
    /// as iOS `guard … else { return nil }`.
    fn take(&mut self, ty: u8, v: &[u8]) -> Option<()> {
        let limit = match ty {
            T_GEOHASH => GEOHASH_MAX_LEN,
            T_CONTENT => CONTENT_MAX_BYTES,
            T_NICKNAME => NICKNAME_MAX_BYTES,
            _ => usize::MAX,
        };
        if v.len() > limit {
            return None;
        }
        let text = |v: &[u8]| String::from_utf8(v.to_vec()).ok();
        // iOS `readBigEndian` yields nil unless the value is exactly 8 bytes.
        let int = |v: &[u8]| <[u8; 8]>::try_from(v).ok().map(u64::from_be_bytes);
        match ty {
            T_KIND => self.kind = Some(*one(v)?),
            T_POST_ID => self.post_id = Some(v.try_into().ok()?),
            T_GEOHASH => self.geohash = text(v),
            T_CONTENT => self.content = text(v),
            T_AUTHOR_KEY => self.author_key = Some(v.try_into().ok()?),
            T_NICKNAME => self.nickname = text(v),
            T_CREATED_AT => self.created_at = int(v),
            T_EXPIRES_AT => self.expires_at = int(v),
            T_FLAGS => self.flags = Some(*one(v)?),
            T_SIGNATURE => self.signature = Some(v.try_into().ok()?),
            T_DELETED_AT => self.deleted_at = int(v),
            _ => {}
        }
        Some(())
    }
}

fn one(v: &[u8]) -> Option<&u8> {
    (v.len() == 1).then(|| v.first()).flatten()
}

fn context(out: &mut Vec<u8>, ctx: &[u8]) {
    out.push(ctx.len().min(255) as u8);
    out.extend_from_slice(&ctx[..ctx.len().min(255)]);
}

fn length_prefixed(out: &mut Vec<u8>, value: &[u8]) {
    let len = value.len().min(u16::MAX as usize);
    out.extend_from_slice(&(len as u16).to_be_bytes());
    out.extend_from_slice(&value[..len]);
}

fn tlv(out: &mut Vec<u8>, ty: u8, value: &[u8]) {
    let len = value.len().min(u16::MAX as usize);
    out.push(ty);
    out.extend_from_slice(&(len as u16).to_be_bytes());
    out.extend_from_slice(&value[..len]);
}

#[cfg(test)]
#[path = "board_tests.rs"]
mod tests;
