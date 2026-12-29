//! Raw DEFLATE on the wire, with legacy zlib decoding.
//!
//! [Apple's COMPRESSION_ZLIB](https://developer.apple.com/documentation/compression/compression_zlib)
//! uses raw DEFLATE.

use crate::constants::{COMPRESSION_THRESHOLD, MAX_DEFLATE_RATIO, MAX_MEDIA_DEFLATE_RATIO};
use crate::message_type::MessageType;
use flate2::read::{DeflateDecoder, ZlibDecoder};
use flate2::write::DeflateEncoder;
use flate2::Compression;
use std::io::{Read, Write};

pub fn should_compress(data: &[u8]) -> bool {
    if data.len() < COMPRESSION_THRESHOLD {
        return false;
    }
    let unique = data.iter().copied().collect::<std::collections::HashSet<_>>().len();
    let sample = data.len().min(256) as f64;
    (unique as f64 / sample) < 0.9
}

/// How far a packet of this type may inflate, as iOS v2.1.3
/// `PacketPayloadLimits.maxDeflateRatio(forType:)`.
pub fn max_deflate_ratio(type_id: u8) -> usize {
    if type_id == MessageType::FileTransfer as u8 || type_id == MessageType::NoiseEncrypted as u8 {
        MAX_MEDIA_DEFLATE_RATIO
    } else {
        MAX_DEFLATE_RATIO
    }
}

/// `original` bytes from `compressed` is a ratio the receiver accepts.
fn within_ratio(original: usize, compressed: usize, ratio: usize) -> bool {
    original <= compressed.saturating_mul(ratio)
}

/// The payload compressed for a packet of `type_id`, or nothing when that
/// does not pay or would inflate past the type's ratio: a v2.1.3 phone drops
/// such a packet, so it goes out uncompressed, as iOS sends it.
pub fn compress(data: &[u8], type_id: u8) -> Option<Vec<u8>> {
    if data.len() < COMPRESSION_THRESHOLD {
        return None;
    }
    let out = compress_raw(data)?;
    if out.is_empty() || out.len() >= data.len() || !within_ratio(data.len(), out.len(), max_deflate_ratio(type_id)) {
        None
    } else {
        Some(out)
    }
}

pub fn decompress(compressed: &[u8], original_size: usize, type_id: u8) -> Option<Vec<u8>> {
    if !within_ratio(original_size, compressed.len(), max_deflate_ratio(type_id)) {
        return None;
    }
    if let Some(out) = try_zlib(compressed, original_size) {
        return Some(out);
    }
    try_raw_deflate(compressed, original_size)
}

fn try_zlib(compressed: &[u8], original_size: usize) -> Option<Vec<u8>> {
    read_exactly(ZlibDecoder::new(compressed), original_size)
}

fn try_raw_deflate(compressed: &[u8], original_size: usize) -> Option<Vec<u8>> {
    read_exactly(DeflateDecoder::new(compressed), original_size)
}

/// The declared size, or nothing. Stops one byte past it, so a stream that
/// inflates further (a few KB can expand to a GB) is never held in memory.
fn read_exactly(reader: impl Read, size: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(size);
    reader.take(size as u64 + 1).read_to_end(&mut out).ok()?;
    (out.len() == size).then_some(out)
}

/// Encode raw DEFLATE independently of the packet compression policy.
pub fn compress_raw(data: &[u8]) -> Option<Vec<u8>> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).ok()?;
    encoder.finish().ok()
}

#[cfg(test)]
#[path = "compression_tests.rs"]
mod tests;
