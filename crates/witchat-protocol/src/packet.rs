use crate::binary;
use crate::constants::{RECIPIENT_ID_SIZE, SENDER_ID_SIZE};
use crate::padding;

/// Payload bytes as the originator put them on the wire, set by
/// [`Packet::decode`] so re-encodes reuse them (Android `WirePayload`,
/// upstream permissionlesstech/bitchat#2087).
///
/// DEFLATE output is not canonical: clients compress with different encoders
/// (java.util.zip on Android, Apple's COMPRESSION_ZLIB on iOS, miniz_oxide
/// here), so re-compressing a decoded packet can change the bytes a signature
/// covers and reject a valid packet. Signatures are verified over a re-encode
/// (`encode_for_signing`), and a relay re-encodes on TTL decrement, so both
/// must reuse the originator's bytes instead of re-applying the compression
/// policy.
///
/// `bytes` is the compressed stream exactly as received when `compressed`,
/// and empty otherwise (the uncompressed payload is already `Packet::payload`).
/// The decoded payload digest ties the retained wire form to its contents:
/// `payload` is a public field, and editing it invalidates that form, so a
/// fresh encode then follows the normal compression policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WirePayload {
    bytes: Vec<u8>,
    compressed: bool,
    payload_digest: [u8; 32],
}

impl WirePayload {
    /// The only way to attach a retained wire form. The digest must be the
    /// payload the bytes encode, so `encode` cannot emit a stream for
    /// different contents of the same length.
    pub(crate) fn retained(bytes: Vec<u8>, compressed: bool, payload_digest: [u8; 32]) -> Self {
        Self { bytes, compressed, payload_digest }
    }

    /// The originator's wire bytes when `compressed`, empty otherwise.
    pub(crate) fn retained_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn retained_compressed(&self) -> bool {
        self.compressed
    }

    /// Whether these retained bytes still encode the payload with `digest`.
    pub(crate) fn encodes_payload(&self, payload_digest: [u8; 32]) -> bool {
        self.payload_digest == payload_digest
    }
}

/// A mesh packet with its decoded payload and, for received packets, the
/// original wire representation. Construct new packets with [`Packet::new`]
/// and set optional fields before signing. Use [`Packet::decode`] for wire
/// bytes so signature verification and relay keep the original encoding.
#[derive(Debug, Clone)]
pub struct Packet {
    pub version: u8,
    pub type_id: u8,
    pub sender_id: [u8; SENDER_ID_SIZE],
    pub recipient_id: Option<[u8; RECIPIENT_ID_SIZE]>,
    pub timestamp: u64,
    pub payload: Vec<u8>,
    pub signature: Option<[u8; 64]>,
    pub ttl: u8,
    pub route: Option<Vec<[u8; SENDER_ID_SIZE]>>,
    pub is_rsr: bool,
    pub(crate) wire_payload: Option<WirePayload>,
}

/// Equal when every field a peer sees after decoding is equal; the retained
/// wire form is a cache of how those fields were encoded, not a field.
impl PartialEq for Packet {
    fn eq(&self, other: &Self) -> bool {
        self.version == other.version
            && self.type_id == other.type_id
            && self.sender_id == other.sender_id
            && self.recipient_id == other.recipient_id
            && self.timestamp == other.timestamp
            && self.payload == other.payload
            && self.signature == other.signature
            && self.ttl == other.ttl
            && self.route == other.route
            && self.is_rsr == other.is_rsr
    }
}

impl Eq for Packet {}

impl Packet {
    /// Bytes held for the decoded body plus its retained compressed wire form.
    /// Byte-budgeted stores charge this, not `payload.len()`.
    pub fn retained_payload_bytes(&self) -> usize {
        self.payload.len() + self.wire_payload.as_ref().map_or(0, |wire| wire.retained_bytes().len())
    }

    pub fn new(type_id: u8, sender_id: [u8; SENDER_ID_SIZE], payload: Vec<u8>) -> Self {
        Self {
            version: 1,
            type_id,
            sender_id,
            recipient_id: None,
            timestamp: now_millis(),
            payload,
            signature: None,
            ttl: crate::constants::DEFAULT_TTL,
            route: None,
            is_rsr: false,
            wire_payload: None,
        }
    }

    pub fn encode(&self, padding: bool) -> Option<Vec<u8>> {
        binary::encode(self, padding)
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        binary::decode(data)
    }

    /// Signing canonical form: TTL=0, no signature, is_rsr=false, padded encode.
    pub fn encode_for_signing(&self) -> Option<Vec<u8>> {
        let unsigned = self.unsigned_encoding()?;
        Some(padding::pad(&unsigned, padding::optimal_block_size(unsigned.len())))
    }

    /// Preimages a verifier accepts, ours first: the 1.x padding we sign
    /// with, then the 256-byte stride iOS 2.0.0 and 2.1.0 signed with, only
    /// where the two differ (upstream permissionlesstech/bitchat#2020).
    pub fn signing_preimages_for_verification(&self) -> Vec<Vec<u8>> {
        let Some(unsigned) = self.unsigned_encoding() else {
            return Vec::new();
        };
        let ours = padding::pad(&unsigned, padding::optimal_block_size(unsigned.len()));
        let stride = padding::pad(&unsigned, padding::stride_block_size(unsigned.len()));
        if stride.len() == ours.len() {
            vec![ours]
        } else {
            vec![ours, stride]
        }
    }

    /// TTL 0, no signature, `is_rsr` false, unpadded: TTL and RSR change on
    /// relay, so neither is signed. The payload keeps its retained wire form,
    /// so the preimage is the bytes the originator signed, not a re-compression.
    fn unsigned_encoding(&self) -> Option<Vec<u8>> {
        let mut unsigned = self.clone();
        unsigned.signature = None;
        unsigned.ttl = 0;
        unsigned.is_rsr = false;
        binary::encode(&unsigned, false)
    }

    pub fn with_recipient(mut self, id: [u8; RECIPIENT_ID_SIZE]) -> Self {
        self.recipient_id = Some(id);
        self
    }

    pub fn with_ttl(mut self, ttl: u8) -> Self {
        self.ttl = ttl;
        self
    }

    pub fn decrement_ttl(&mut self) -> bool {
        if self.ttl == 0 {
            return false;
        }
        self.ttl -= 1;
        self.ttl > 0
    }
}

pub fn now_millis() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn pad_id(bytes: &[u8], size: usize) -> Vec<u8> {
    let mut out = bytes.iter().take(size).copied().collect::<Vec<_>>();
    if out.len() < size {
        out.resize(size, 0);
    }
    out
}

pub fn trim_nulls(bytes: &[u8]) -> &[u8] {
    let end = bytes.iter().rposition(|b| *b != 0).map(|i| i + 1).unwrap_or(0);
    &bytes[..end]
}

#[cfg(test)]
#[path = "packet_tests.rs"]
mod tests;
