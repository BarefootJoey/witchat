//! Key-sync request (iOS `GroupKeySyncRequestPayload`): a member who saw a
//! message it could not open, or a newer epoch, asks an admin to replay the
//! latest state. It travels as a `GroupKeyUpdate` Noise payload; the magic
//! prefix keeps it from ever parsing as a [`super::GroupStatePayload`].
//!
//! After the magic: 0x01 group ID (16), 0x02 current epoch, 0x03 observed
//! epoch (u32 BE each), 0x04 requester fingerprint (32), 0x05 timestamp
//! (u64 BE ms), 0x06 signature (64).

use super::{be_u32, be_u64, parse, Fingerprint, GroupId, SIGNATURE_LEN};

pub const MAGIC: &[u8] = b"BCKS1\0";
const SIGNING_DOMAIN: &[u8] = b"bitchat-group-keysync-v1";

const T_GROUP_ID: u8 = 0x01;
const T_CURRENT_EPOCH: u8 = 0x02;
const T_OBSERVED_EPOCH: u8 = 0x03;
const T_REQUESTER: u8 = 0x04;
const T_TIMESTAMP: u8 = 0x05;
const T_SIGNATURE: u8 = 0x06;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupKeySyncRequest {
    pub group_id: GroupId,
    /// The epoch the requester holds.
    pub current_epoch: u32,
    /// The epoch it saw on a message it could not open.
    pub observed_epoch: u32,
    pub requester: Fingerprint,
    pub timestamp_ms: u64,
    pub signature: [u8; SIGNATURE_LEN],
}

impl GroupKeySyncRequest {
    /// Domain, group ID, both epochs, requester, timestamp.
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut out = SIGNING_DOMAIN.to_vec();
        out.extend_from_slice(&self.group_id);
        out.extend_from_slice(&self.current_epoch.to_be_bytes());
        out.extend_from_slice(&self.observed_epoch.to_be_bytes());
        out.extend_from_slice(&self.requester);
        out.extend_from_slice(&self.timestamp_ms.to_be_bytes());
        out
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        // Every field is a fixed size far below the u16 length limit.
        for (tag, value) in [
            (T_GROUP_ID, &self.group_id[..]),
            (T_CURRENT_EPOCH, &self.current_epoch.to_be_bytes()[..]),
            (T_OBSERVED_EPOCH, &self.observed_epoch.to_be_bytes()[..]),
            (T_REQUESTER, &self.requester[..]),
            (T_TIMESTAMP, &self.timestamp_ms.to_be_bytes()[..]),
            (T_SIGNATURE, &self.signature[..]),
        ] {
            out.push(tag);
            out.extend_from_slice(&(value.len() as u16).to_be_bytes());
            out.extend_from_slice(value);
        }
        out
    }

    /// Whether a `GroupKeyUpdate` body is a key-sync request rather than state.
    pub fn is_request(data: &[u8]) -> bool {
        data.starts_with(MAGIC)
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        let body = data.strip_prefix(MAGIC)?;
        let (mut group_id, mut current, mut observed, mut requester, mut timestamp, mut signature) =
            (None, None, None, None, None, None);
        for (tag, v) in parse(body)? {
            match tag {
                T_GROUP_ID => group_id = v.try_into().ok().or(group_id),
                T_CURRENT_EPOCH => current = be_u32(v),
                T_OBSERVED_EPOCH => observed = be_u32(v),
                T_REQUESTER => requester = v.try_into().ok().or(requester),
                T_TIMESTAMP => timestamp = be_u64(v),
                T_SIGNATURE => signature = v.try_into().ok().or(signature),
                _ => {}
            }
        }
        Some(Self {
            group_id: group_id?,
            current_epoch: current?,
            observed_epoch: observed?,
            requester: requester?,
            timestamp_ms: timestamp?,
            signature: signature?,
        })
    }
}
