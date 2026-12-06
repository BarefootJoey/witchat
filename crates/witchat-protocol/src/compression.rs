//! Raw DEFLATE on the wire, with legacy zlib decoding.
//!
//! [Apple's COMPRESSION_ZLIB](https://developer.apple.com/documentation/compression/compression_zlib)
//! uses raw DEFLATE.

use crate::constants::{COMPRESSION_THRESHOLD, MAX_DEFLATE_RATIO};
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

pub fn compress(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < COMPRESSION_THRESHOLD {
        return None;
    }
    let out = compress_raw(data)?;
    if out.is_empty() || out.len() >= data.len() || data.len() > out.len().saturating_mul(MAX_DEFLATE_RATIO) {
        None
    } else {
        Some(out)
    }
}

pub fn decompress(compressed: &[u8], original_size: usize) -> Option<Vec<u8>> {
    if original_size > compressed.len().saturating_mul(MAX_DEFLATE_RATIO) {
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
mod tests {
    use super::*;
    use flate2::write::ZlibEncoder;

    #[test]
    fn outbound_stream_decodes_without_a_zlib_wrapper() {
        let text = b"bitchat ".repeat(40);
        let encoded = compress(&text).unwrap();
        let mut decoded = Vec::new();
        DeflateDecoder::new(encoded.as_slice()).read_to_end(&mut decoded).unwrap();
        assert_eq!(decoded, text);
        assert!(decompress(&encoded, text.len() - 1).is_none());
    }

    #[test]
    fn legacy_zlib_stream_still_decodes() {
        let text = b"bitchat ".repeat(40);
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&text).unwrap();
        assert_eq!(decompress(&encoder.finish().unwrap(), text.len()).unwrap(), text);
    }

    #[test]
    fn a_bomb_is_refused_without_inflating_it() {
        // compress_raw keeps the bomb independent of the send-side ratio
        // policy: 8 MiB of zeros lands just under `MAX_DEFLATE_RATIO`, so
        // `compress` may legitimately decline it.
        let bomb = compress_raw(&vec![0u8; 8 << 20]).unwrap();
        assert!(bomb.len() * MAX_DEFLATE_RATIO >= 1000, "declared size must pass the ratio check");
        assert!(decompress(&bomb, 1000).is_none());
        assert!(read_exactly(std::io::repeat(0), 1000).is_none(), "an endless stream must stop at the cap");
    }

    /// Android `CompressionUtil.decompressExact` inflates raw DEFLATE
    /// (`Inflater(nowrap = true)`), trying zlib only when the first bytes
    /// look like a zlib header. The wire stream must therefore stay raw.
    #[test]
    fn wire_stream_is_raw_deflate_without_a_zlib_header() {
        let text = b"bitchat ".repeat(40);
        let encoded = compress(&text).unwrap();
        assert_ne!(encoded[0], 0x78, "a zlib header would send peers into the zlib path first");
        let mut decoded = Vec::new();
        DeflateDecoder::new(encoded.as_slice()).read_to_end(&mut decoded).unwrap();
        assert_eq!(decoded, text);
        assert!(decompress(&encoded, text.len()).is_some());
    }
}
