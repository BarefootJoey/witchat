use super::*;
use crate::message_type::MessageType;
use crate::packet::WirePayload;
use flate2::{write::ZlibEncoder, Compression};
use std::io::Write;

const ANNOUNCE: u8 = MessageType::Announce as u8;

/// Bytes that `should_compress` declines (every byte value appears).
fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// A hand-built frame up to and including the sender: TTL 7, timestamp 1.
fn header(version: u8, flags: u8, payload_length: u32) -> Vec<u8> {
    let mut out = vec![version, MessageType::Message as u8, 7];
    out.extend_from_slice(&1u64.to_be_bytes());
    out.push(flags);
    if version == 2 {
        out.extend_from_slice(&payload_length.to_be_bytes());
    } else {
        out.extend_from_slice(&(payload_length as u16).to_be_bytes());
    }
    out.extend_from_slice(&[0xAB; SENDER_ID_SIZE]);
    out
}

fn retained_compressed(payload: &[u8], stream: Vec<u8>) -> Option<WirePayload> {
    Some(WirePayload::retained(stream, true, Sha256::digest(payload).into()))
}

/// A valid raw DEFLATE stream for `payload`, led by `blocks` empty
/// non-final stored blocks (5 bytes each: header, LEN 0, NLEN 0xFFFF).
fn padded_stream(payload: &[u8], blocks: usize) -> Vec<u8> {
    let mut stream = [0x00, 0x00, 0x00, 0xFF, 0xFF].repeat(blocks);
    stream.extend(compression::compress_raw(payload).unwrap());
    stream
}

fn announce_with_stream(payload: &[u8], stream: Vec<u8>) -> Vec<u8> {
    let mut packet = Packet::new(ANNOUNCE, [1; 8], payload.to_vec());
    packet.wire_payload = retained_compressed(payload, stream);
    packet.encode(false).unwrap()
}

#[test]
fn the_reader_reads_exactly_the_bytes_it_has() {
    let mut r = Reader::new(&[1]);
    assert_eq!(r.read_u8(), Some(1));
    assert_eq!(r.read_u8(), None);
    let mut r = Reader::new(&[1, 2]);
    assert_eq!(r.read_u16(), Some(0x0102));
    assert_eq!(r.read_u16(), None);
    assert_eq!(Reader::new(&[1]).read_u16(), None);
    let mut r = Reader::new(&[1, 2, 3, 4]);
    assert_eq!(r.read_u32(), Some(0x0102_0304));
    assert_eq!(r.read_u32(), None);
    assert_eq!(Reader::new(&[1, 2, 3]).read_u32(), None);
}

#[test]
fn header_sizes_and_fixed_ids() {
    assert_eq!(header_size(1), Some(V1_HEADER_SIZE));
    assert_eq!(header_size(2), Some(V2_HEADER_SIZE));
    assert_eq!(header_size(3), None);
    assert_eq!(fixed_id(b"ab"), [b'a', b'b', 0, 0, 0, 0, 0, 0]);
    assert_eq!(fixed_id(&[9; 10]), [9; 8]);
}

#[test]
fn the_smallest_frames_decode_and_one_byte_less_does_not() {
    for version in [1, 2] {
        let frame = header(version, 0, 0);
        let packet = Packet::decode(&frame).expect("a bare header and sender is a frame");
        assert_eq!((packet.version, packet.ttl, packet.timestamp), (version, 7, 1));
        assert_eq!(packet.sender_id, [0xAB; 8]);
        assert!(packet.payload.is_empty());
        assert!(Packet::decode(&frame[..frame.len() - 1]).is_none());
    }
}

#[test]
fn a_route_of_255_hops_encodes_and_256_does_not() {
    let mut packet = Packet::new(MessageType::Message as u8, [1; 8], b"hi".to_vec());
    packet.version = 2;
    packet.route = Some(vec![[3; 8]; 255]);
    let decoded = Packet::decode(&packet.encode(false).unwrap()).unwrap();
    assert_eq!(decoded.route.unwrap().len(), 255);
    packet.route = Some(vec![[3; 8]; 256]);
    assert!(packet.encode(false).is_none());
}

#[test]
fn the_v1_length_field_limit_is_inclusive() {
    let mut packet = Packet::new(MessageType::Message as u8, [1; 8], noise(65_535));
    let wire = packet.encode(false).expect("65535 bytes fit a v1 length field");
    assert_eq!(wire[FLAGS_OFFSET + 1..FLAGS_OFFSET + 3], [0xFF, 0xFF]);
    packet.payload = noise(65_536);
    assert!(packet.encode(false).is_none());
    packet.version = 2;
    assert!(packet.encode(false).is_some());
}

#[test]
fn a_retained_stream_for_a_v1_payload_at_the_length_limit_encodes() {
    let payload = vec![b'a'; 65_535];
    let mut packet = Packet::new(MessageType::Message as u8, [1; 8], payload.clone());
    packet.wire_payload = retained_compressed(&payload, compression::compress_raw(&payload).unwrap());
    let wire = packet.encode(false).expect("the payload fits a v1 original-size field");
    assert_eq!(Packet::decode(&wire).unwrap().payload, payload);
}

#[test]
fn per_type_caps_are_inclusive() {
    let limit = payload_limits::max_payload_bytes(ANNOUNCE);
    let decodes = |payload: Vec<u8>| Packet::decode(&Packet::new(ANNOUNCE, [1; 8], payload).encode(false).unwrap());
    assert!(decodes(noise(limit)).is_some(), "uncompressed at the cap");
    assert!(decodes(noise(limit + 1)).is_none(), "uncompressed past the cap");
    let wire = Packet::new(ANNOUNCE, [1; 8], vec![b'x'; limit]).encode(false).unwrap();
    assert_ne!(wire[FLAGS_OFFSET] & FLAG_IS_COMPRESSED, 0);
    assert!(decodes(vec![b'x'; limit]).is_some(), "compressed, inflating to the cap");
    assert!(decodes(vec![b'x'; limit + 1]).is_none(), "compressed, inflating past the cap");
}

#[test]
fn a_file_frame_at_the_framed_limit_decodes() {
    let mut packet = Packet::new(MessageType::FileTransfer as u8, [1; 8], noise(payload_limits::MAX_FRAMED_FILE_BYTES));
    packet.version = 2;
    let decoded = Packet::decode(&packet.encode(false).unwrap()).unwrap();
    assert_eq!(decoded.payload.len(), payload_limits::MAX_FRAMED_FILE_BYTES);
}

#[test]
fn a_compressed_length_shorter_than_its_size_field_is_refused() {
    let mut frame = header(1, FLAG_IS_COMPRESSED, 1);
    frame.extend_from_slice(&10u16.to_be_bytes());
    frame.extend_from_slice(&[0; 4]);
    assert!(Packet::decode(&frame).is_none());
}

#[test]
fn a_retained_compressed_stream_exactly_at_the_cap_decodes() {
    let limit = payload_limits::max_payload_bytes(ANNOUNCE);
    let (payload, blocks) = (0..5)
        .map(|n| [noise(n), b"nickname and keys ".repeat(8)].concat())
        .find_map(|payload| {
            let gap = limit - compression::compress_raw(&payload).unwrap().len();
            gap.is_multiple_of(5).then_some((payload, gap / 5))
        })
        .unwrap();
    let stream = padded_stream(&payload, blocks);
    assert_eq!(stream.len(), limit);
    assert_eq!(Packet::decode(&announce_with_stream(&payload, stream)).unwrap().payload, payload);
}

#[test]
fn a_retained_compressed_stream_gets_the_per_type_cap() {
    let payload = b"nickname and keys ".repeat(8);
    let limit = payload_limits::max_payload_bytes(ANNOUNCE);
    let base = compression::compress_raw(&payload).unwrap().len();
    let under = (limit - base) / 5;
    let at_or_under = padded_stream(&payload, under);
    assert!(at_or_under.len() <= limit);
    let decoded =
        Packet::decode(&announce_with_stream(&payload, at_or_under)).expect("a stream within the cap decodes");
    assert_eq!(decoded.payload, payload);

    let over = padded_stream(&payload, under + 1);
    assert!(over.len() > limit);
    assert!(
        Packet::decode(&announce_with_stream(&payload, over)).is_none(),
        "a small announce must not carry a compressed stream past its type's cap"
    );
}

#[test]
fn legacy_zlib_survives_relay_and_payload_edits_use_raw_deflate() {
    let payload = b"compress-me".repeat(150);
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&payload).unwrap();
    let zlib = encoder.finish().unwrap();
    let mut origin = Packet::new(0x03, [1; 8], payload);
    origin.wire_payload = retained_compressed(&origin.payload, zlib.clone());
    let original = origin.encode(false).unwrap();
    let preimage = origin.encode_for_signing().unwrap();
    let mut decoded = Packet::decode(&original).unwrap();

    assert!(decoded.decrement_ttl());
    assert_eq!(decoded.encode_for_signing().unwrap(), preimage);
    let relayed = Packet::decode(&decoded.encode(false).unwrap()).unwrap();
    assert_eq!(relayed.wire_payload.unwrap().retained_bytes(), zlib);

    decoded.payload[0] = b'X';
    let amended = Packet::decode(&decoded.encode(false).unwrap()).unwrap();
    assert_eq!(amended.payload, decoded.payload);
    assert_eq!(amended.wire_payload.unwrap().retained_bytes(), compression::compress_raw(&decoded.payload).unwrap());
}

/// iOS v2.1.3 drops a file or Noise packet that inflates past 32 times, so
/// witchat neither sends nor accepts one; other types keep 1032 times.
#[test]
fn files_and_noise_past_32_times_are_never_compressed_and_never_accepted() {
    let zeros = vec![0u8; 4000];
    for (type_id, compressed) in [
        (MessageType::Message as u8, true),
        (MessageType::FileTransfer as u8, false),
        (MessageType::NoiseEncrypted as u8, false),
    ] {
        let wire = Packet::new(type_id, [1; 8], zeros.clone()).encode(false).unwrap();
        assert_eq!(wire[FLAGS_OFFSET] & FLAG_IS_COMPRESSED != 0, compressed, "type {type_id:#04x}");
        assert_eq!(Packet::decode(&wire).unwrap().payload, zeros);
    }

    let stream = compression::compress_raw(&zeros).unwrap();
    let frame = |type_id: u8| {
        let mut frame = header(1, FLAG_IS_COMPRESSED, (2 + stream.len()) as u32);
        frame[1] = type_id;
        frame.extend_from_slice(&(zeros.len() as u16).to_be_bytes());
        frame.extend_from_slice(&stream);
        frame
    };
    assert_eq!(Packet::decode(&frame(MessageType::Message as u8)).unwrap().payload, zeros);
    assert!(Packet::decode(&frame(MessageType::FileTransfer as u8)).is_none());
    assert!(Packet::decode(&frame(MessageType::NoiseEncrypted as u8)).is_none());
}
