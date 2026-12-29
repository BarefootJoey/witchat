use super::*;
use flate2::write::ZlibEncoder;

const MESSAGE: u8 = MessageType::Message as u8;
const FILE: u8 = MessageType::FileTransfer as u8;
const NOISE: u8 = MessageType::NoiseEncrypted as u8;

/// `n` zeros as a raw DEFLATE stream exactly `len` bytes long, led by empty
/// non-final stored blocks (5 bytes each), if that length can be reached.
fn zeros_stream_of_len(n: usize, len: usize) -> Option<Vec<u8>> {
    let core = compress_raw(&vec![0u8; n]).unwrap();
    let gap = len.checked_sub(core.len())?;
    if gap % 5 != 0 {
        return None;
    }
    let mut stream = [0x00, 0x00, 0x00, 0xFF, 0xFF].repeat(gap / 5);
    stream.extend(core);
    Some(stream)
}

/// The first stream whose declared size is `32 * len + extra`.
fn zeros_stream_at_media_ratio(extra: usize) -> (Vec<u8>, usize) {
    (20..400)
        .find_map(|len| {
            let n = 32 * len + extra;
            zeros_stream_of_len(n, len).map(|stream| (stream, n))
        })
        .expect("some length in range lines up with the 5-byte blocks")
}

#[test]
fn outbound_stream_decodes_without_a_zlib_wrapper() {
    let text = b"bitchat ".repeat(40);
    let encoded = compress(&text, MESSAGE).unwrap();
    let mut decoded = Vec::new();
    DeflateDecoder::new(encoded.as_slice()).read_to_end(&mut decoded).unwrap();
    assert_eq!(decoded, text);
    assert!(decompress(&encoded, text.len() - 1, MESSAGE).is_none());
}

#[test]
fn the_size_threshold_is_inclusive() {
    let at = vec![b'a'; COMPRESSION_THRESHOLD];
    assert!(should_compress(&at));
    assert!(compress(&at, MESSAGE).is_some());
    let under = &at[1..];
    assert!(!should_compress(under));
    assert!(compress(under, MESSAGE).is_none());
}

#[test]
fn nine_in_ten_distinct_bytes_is_too_varied_to_compress() {
    let mut data: Vec<u8> = (0..90).collect();
    data.extend([0; 10]);
    assert_eq!(data.len(), COMPRESSION_THRESHOLD);
    assert!(!should_compress(&data), "90 distinct in 100");
    data[89] = 0;
    assert!(should_compress(&data), "89 distinct in 100");
}

#[test]
fn an_impossible_declared_size_is_refused_before_allocating() {
    assert!(decompress(&[0x03, 0x00], usize::MAX, MESSAGE).is_none());
}

#[test]
fn legacy_zlib_stream_still_decodes() {
    let text = b"bitchat ".repeat(40);
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&text).unwrap();
    assert_eq!(decompress(&encoder.finish().unwrap(), text.len(), MESSAGE).unwrap(), text);
}

#[test]
fn a_bomb_is_refused_without_inflating_it() {
    // compress_raw keeps the bomb independent of the send-side ratio
    // policy: 8 MiB of zeros lands just under `MAX_DEFLATE_RATIO`, so
    // `compress` may legitimately decline it.
    let bomb = compress_raw(&vec![0u8; 8 << 20]).unwrap();
    assert!(bomb.len() * MAX_DEFLATE_RATIO >= 1000, "declared size must pass the ratio check");
    assert!(decompress(&bomb, 1000, MESSAGE).is_none());
    assert!(read_exactly(std::io::repeat(0), 1000).is_none(), "an endless stream must stop at the cap");
}

/// Android `CompressionUtil.decompressExact` inflates raw DEFLATE
/// (`Inflater(nowrap = true)`), trying zlib only when the first bytes
/// look like a zlib header. The wire stream must therefore stay raw.
#[test]
fn wire_stream_is_raw_deflate_without_a_zlib_header() {
    let text = b"bitchat ".repeat(40);
    let encoded = compress(&text, MESSAGE).unwrap();
    assert_ne!(encoded[0], 0x78, "a zlib header would send peers into the zlib path first");
    let mut decoded = Vec::new();
    DeflateDecoder::new(encoded.as_slice()).read_to_end(&mut decoded).unwrap();
    assert_eq!(decoded, text);
    assert!(decompress(&encoded, text.len(), MESSAGE).is_some());
}

/// iOS v2.1.3 `PacketPayloadLimits.maxDeflateRatio(forType:)`.
#[test]
fn files_and_noise_may_inflate_32_times_and_the_rest_1032() {
    assert_eq!(max_deflate_ratio(0x22), 32, "file transfer");
    assert_eq!(max_deflate_ratio(0x11), 32, "noise encrypted");
    for other in [0x01, 0x02, 0x10, 0x12, 0x20, 0x21, 0x23, 0xFF] {
        assert_eq!(max_deflate_ratio(other), 1032, "type {other:#04x}");
    }
}

#[test]
fn the_ratio_is_inclusive_and_cannot_overflow() {
    assert!(within_ratio(320, 10, 32));
    assert!(!within_ratio(321, 10, 32));
    assert!(within_ratio(usize::MAX, usize::MAX, 2), "saturates instead of wrapping");
}

/// A file a phone would drop as an impossible ratio goes out uncompressed;
/// the same bytes as a chat message still compress.
#[test]
fn a_file_past_32_times_is_sent_uncompressed() {
    let zeros = vec![0u8; 4000];
    assert!(compress(&zeros, MESSAGE).is_some());
    assert!(compress(&zeros, FILE).is_none());
    assert!(compress(&zeros, NOISE).is_none());
    let text = b"bitchat ".repeat(40);
    let compressed = compress_raw(&text).unwrap().len();
    assert!(text.len() <= 32 * compressed, "precondition: within the media ratio");
    assert!(compress(&text, FILE).is_some(), "a file within 32 times still compresses");
}

#[test]
fn a_received_file_may_inflate_exactly_32_times_and_no_more() {
    let (at, n) = zeros_stream_at_media_ratio(0);
    assert_eq!(n, 32 * at.len());
    assert_eq!(decompress(&at, n, FILE), Some(vec![0; n]));
    assert_eq!(decompress(&at, n, NOISE), Some(vec![0; n]));

    let (past, n) = zeros_stream_at_media_ratio(1);
    assert_eq!(n, 32 * past.len() + 1);
    assert!(decompress(&past, n, FILE).is_none());
    assert!(decompress(&past, n, NOISE).is_none());
    assert_eq!(decompress(&past, n, MESSAGE), Some(vec![0; n]), "the same stream is fine for a message");
}
