use super::*;
use crate::message_type::MessageType;
use crate::packet::Packet;

fn sample() -> Vec<u8> {
    let pkt = Packet::new(
        MessageType::Message as u8,
        [0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77],
        vec![0xDE, 0xAD, 0xBE, 0xEF],
    );
    pkt.encode(false).expect("encode")
}

#[test]
fn assembles_single_frame_across_20_byte_chunks() {
    let frame = sample();
    let mut asm = NotificationStreamAssembler::new();
    let split = 20.min(frame.len() / 2).max(1);
    let first = asm.append(&frame[..split]);
    assert!(first.frames.is_empty());
    let second = asm.append(&frame[split..]);
    assert_eq!(second.frames.len(), 1);
    assert_eq!(second.frames[0], frame);
    assert!(Packet::decode(&second.frames[0]).is_some());
}

#[test]
fn whole_frame_in_one_chunk() {
    let frame = sample();
    let mut asm = NotificationStreamAssembler::new();
    let result = asm.append(&frame);
    assert_eq!(result.frames.len(), 1);
    assert_eq!(result.frames[0], frame);
}

#[test]
fn discards_pkcs7_padding_between_frames() {
    let a = Packet::new(MessageType::Message as u8, [1; 8], vec![1, 2, 3]);
    let b = Packet::new(MessageType::Message as u8, [2; 8], vec![4, 5, 6]);
    let padded_a = a.encode(true).unwrap();
    let padded_b = b.encode(true).unwrap();
    let mut asm = NotificationStreamAssembler::new();
    assert_eq!(asm.append(&padded_a).frames.len(), 1);
    let second = asm.append(&padded_b);
    assert_eq!(second.frames.len(), 1);
    let decoded = Packet::decode(&second.frames[0]).unwrap();
    assert_eq!(decoded.payload, vec![4, 5, 6]);
}

#[test]
fn drops_invalid_prefix_byte() {
    let frame = sample();
    let mut noisy = vec![0x00];
    noisy.extend_from_slice(&frame);
    let mut asm = NotificationStreamAssembler::new();
    let result = asm.append(&noisy);
    assert_eq!(result.dropped_prefixes, vec![0x00]);
    assert_eq!(result.frames.len(), 1);
}

/// A raw frame: header, sender, optional recipient and route, `payload_len`
/// bytes of 0x55, and a signature when the flag says so.
fn raw_frame(version: u8, flags: u8, payload_len: usize, route_hops: u8) -> Vec<u8> {
    let mut f = vec![version, MessageType::Message as u8, 7];
    f.extend_from_slice(&[0; 8]);
    f.push(flags);
    if version == 2 {
        f.extend_from_slice(&(payload_len as u32).to_be_bytes());
    } else {
        f.extend_from_slice(&(payload_len as u16).to_be_bytes());
    }
    f.extend_from_slice(&[0xAA; SENDER_ID_SIZE]);
    if flags & FLAG_HAS_RECIPIENT != 0 {
        f.extend_from_slice(&[0xBB; RECIPIENT_ID_SIZE]);
    }
    if version == 2 && flags & FLAG_HAS_ROUTE != 0 {
        f.push(route_hops);
        f.extend(std::iter::repeat_n(0xCC, usize::from(route_hops) * SENDER_ID_SIZE));
    }
    f.extend(std::iter::repeat_n(0x55, payload_len));
    if flags & FLAG_HAS_SIGNATURE != 0 {
        f.extend_from_slice(&[0xDD; SIGNATURE_SIZE]);
    }
    f
}

/// Appends `frames` back to back in one chunk and returns what came out.
fn assemble(frames: &[Vec<u8>]) -> AssembleResult {
    NotificationStreamAssembler::new().append(&frames.concat())
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn empty_chunk_is_a_no_op() {
    let mut asm = NotificationStreamAssembler::new();
    let r = asm.append(&[]);
    assert!(r.frames.is_empty() && r.dropped_prefixes.is_empty() && !r.reset);
}

#[test]
fn smallest_frames_assemble() {
    // 22 bytes, exactly the loop's minimum prefix.
    let v1 = raw_frame(1, 0, 0, 0);
    assert_eq!(v1.len(), 22);
    assert_eq!(assemble(std::slice::from_ref(&v1)).frames, vec![v1]);
    let v2 = raw_frame(2, 0, 0, 0);
    assert_eq!(v2.len(), 24);
    assert_eq!(assemble(std::slice::from_ref(&v2)).frames, vec![v2]);
}

#[test]
fn optional_fields_count_toward_the_frame_length() {
    // Back to back, so a wrong length splits the second frame wrongly.
    let frames = vec![
        raw_frame(1, FLAG_HAS_RECIPIENT, 3, 0),
        raw_frame(1, FLAG_HAS_SIGNATURE, 5, 0),
        raw_frame(1, FLAG_HAS_RECIPIENT | FLAG_HAS_SIGNATURE, 300, 0),
        raw_frame(2, FLAG_HAS_ROUTE, 4, 2),
        raw_frame(2, FLAG_HAS_ROUTE | FLAG_HAS_RECIPIENT, 4, 3),
        raw_frame(2, FLAG_HAS_ROUTE | FLAG_HAS_SIGNATURE, 70_000, 0),
        raw_frame(1, 0, 1, 0),
    ];
    let r = assemble(&frames);
    assert_eq!(r.frames, frames);
    assert!(!r.reset && r.dropped_prefixes.is_empty());
}

#[test]
fn v1_ignores_the_route_flag() {
    let frames = vec![raw_frame(1, FLAG_HAS_ROUTE, 9, 0), raw_frame(1, 0, 2, 0)];
    assert_eq!(assemble(&frames).frames, frames);
}

#[test]
fn compressed_length_shorter_than_its_size_field_is_dropped_alone() {
    for (version, short) in [(1u8, 1usize), (2, 3)] {
        let mut asm = NotificationStreamAssembler::new();
        let r = asm.append(&raw_frame(version, FLAG_IS_COMPRESSED, short, 0));
        assert!(r.frames.is_empty() && !r.reset, "v{version} len {short}");
        assert_eq!(r.dropped_frames, 1);
        let fits = raw_frame(version, FLAG_IS_COMPRESSED, short + 1, 0);
        let r = asm.append(&fits);
        assert_eq!((r.frames, r.dropped_frames), (vec![fits], 0), "v{version} len {}", short + 1);
    }
}

/// Every split of `bad` then `good` across two appends yields `good` once,
/// byte for byte, and drops `bad` without a reset.
fn assert_good_survives_every_split(bad: &[u8], good: &[u8]) {
    let stream = [bad, good].concat();
    for cut in 0..=stream.len() {
        let mut asm = NotificationStreamAssembler::new();
        let (first, second) = (asm.append(&stream[..cut]), asm.append(&stream[cut..]));
        let frames = [first.frames, second.frames].concat();
        assert_eq!(frames, vec![good.to_vec()], "cut at {cut} of {}", stream.len());
        assert_eq!(first.dropped_frames + second.dropped_frames, 1, "cut at {cut}");
        assert!(!first.reset && !second.reset, "cut at {cut}");
    }
}

/// Issue #14: a 23-byte frame that can never decode, then a valid
/// 27-byte public message in the same read. The valid one used to be
/// thrown away with the whole buffer.
#[test]
fn a_frame_that_cannot_decode_keeps_the_frame_after_it() {
    let mut bad = Packet::new(MessageType::Message as u8, [1; 8], vec![0x42]).encode(false).unwrap();
    bad[FLAGS_OFFSET] |= FLAG_IS_COMPRESSED;
    assert_eq!(bad.len(), 23);
    assert!(Packet::decode(&bad).is_none(), "one byte cannot hold the two-byte original size");
    let good = Packet::new(MessageType::Message as u8, [2; 8], b"hello".to_vec()).encode(false).unwrap();
    assert_eq!(good.len(), 27);
    assert_good_survives_every_split(&bad, &good);
}

#[test]
fn a_padded_frame_that_cannot_decode_keeps_the_frame_after_it() {
    let bad = raw_frame(1, FLAG_IS_COMPRESSED, 1, 0);
    let padding = 256 - bad.len();
    let padded = [bad, vec![padding as u8; padding]].concat();
    let good = Packet::new(MessageType::Message as u8, [2; 8], b"hello".to_vec()).encode(true).unwrap();
    let good_frame = good[..good.len() - usize::from(*good.last().unwrap())].to_vec();
    let stream = [padded.as_slice(), good.as_slice()].concat();
    let r = NotificationStreamAssembler::new().append(&stream);
    assert_eq!((r.frames, r.dropped_frames, r.reset), (vec![good_frame], 1, false));
}

#[test]
fn a_v2_frame_with_recipient_and_route_that_cannot_decode_keeps_the_next() {
    let flags = FLAG_IS_COMPRESSED | FLAG_HAS_RECIPIENT | FLAG_HAS_ROUTE | FLAG_HAS_SIGNATURE;
    let bad = raw_frame(2, flags, 3, 2);
    let good = raw_frame(2, FLAG_HAS_RECIPIENT | FLAG_HAS_ROUTE, 6, 1);
    assert_good_survives_every_split(&bad, &good);
}

#[test]
fn a_partial_frame_that_cannot_decode_waits_like_any_other() {
    let bad = raw_frame(2, FLAG_IS_COMPRESSED | FLAG_HAS_SIGNATURE, 2, 0);
    let (head, tail) = bad.split_at(bad.len() - 2);
    let t0 = Instant::now();
    let mut done = NotificationStreamAssembler::new();
    let r = done.append_at(head, t0);
    assert_eq!((r.dropped_frames, r.reset), (0, false), "its end is not here yet");
    assert_eq!(done.append_at(tail, t0 + ms(1)).dropped_frames, 1);

    let mut stalled = NotificationStreamAssembler::new();
    let _ = stalled.append_at(head, t0);
    let r = stalled.append_at(&tail[..1], t0 + STALL_RESET);
    assert_eq!((r.dropped_frames, r.reset), (0, true), "the stall timer still applies");
}

#[test]
fn declared_frame_length_cap_is_inclusive() {
    let at_cap = raw_frame(2, 0, HARD_CAP - 24, 0);
    let mut asm = NotificationStreamAssembler::new();
    assert!(!asm.append(&at_cap[..24]).reset);
    let r = asm.append(&at_cap[24..]);
    assert_eq!(r.frames, vec![at_cap]);

    let mut over = raw_frame(2, 0, 0, 0);
    over[LENGTH_OFFSET..LENGTH_OFFSET + 4].copy_from_slice(&((HARD_CAP - 23) as u32).to_be_bytes());
    assert!(NotificationStreamAssembler::new().append(&over).reset);
    over[LENGTH_OFFSET..LENGTH_OFFSET + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(NotificationStreamAssembler::new().append(&over).reset);
}

#[test]
fn buffer_over_the_cap_resets_before_scanning() {
    // A whole valid frame at the cap plus one byte: the buffer check fires
    // first, so the frame is not emitted.
    let mut chunk = raw_frame(2, 0, HARD_CAP - 24, 0);
    chunk.push(1);
    let mut asm = NotificationStreamAssembler::new();
    let r = asm.append(&chunk);
    assert!(r.reset && r.frames.is_empty());
    let next = raw_frame(1, 0, 1, 0);
    assert_eq!(asm.append(&next).frames, vec![next], "state cleared after the reset");
}

#[test]
fn stall_reset_is_inclusive_at_500ms() {
    let frame = raw_frame(1, 0, 10, 0);
    let t0 = Instant::now();
    let mut asm = NotificationStreamAssembler::new();
    assert!(!asm.append_at(&frame[..25], t0).reset);
    assert!(!asm.append_at(&frame[25..26], t0 + ms(499)).reset);
    assert!(asm.append_at(&frame[26..27], t0 + ms(500)).reset);
    // The partial frame went with the reset; the rest is noise.
    let r = asm.append_at(&frame[27..], t0 + ms(501));
    assert!(r.frames.is_empty());
}

#[test]
fn a_new_partial_frame_restarts_the_stall_timer() {
    let a = raw_frame(1, 0, 10, 0);
    let b = raw_frame(1, 0, 10, 0);
    let t0 = Instant::now();
    let mut asm = NotificationStreamAssembler::new();
    asm.append_at(&a[..25], t0);
    // Completing the frame clears the timer, so b's partial starts fresh.
    assert_eq!(asm.append_at(&a[25..], t0 + ms(100)).frames, vec![a]);
    assert!(!asm.append_at(&b[..25], t0 + ms(700)).reset);
    assert_eq!(asm.append_at(&b[25..], t0 + ms(800)).frames, vec![b]);
}

#[test]
fn v2_header_waits_for_its_sender_without_starting_the_timer() {
    // 22 and 23 bytes of a v2 frame are not a full prefix (24): no timer
    // starts, so a later byte never trips a stall.
    let frame = raw_frame(2, 0, 4, 0);
    let t0 = Instant::now();
    let mut asm = NotificationStreamAssembler::new();
    asm.append_at(&frame[..22], t0);
    assert!(!asm.append_at(&frame[22..23], t0 + ms(600)).reset);
    assert!(!asm.append_at(&frame[23..24], t0 + ms(601)).reset);
}

#[test]
fn v2_route_waits_for_its_count_byte_without_starting_the_timer() {
    let frame = raw_frame(2, FLAG_HAS_ROUTE | FLAG_HAS_RECIPIENT, 0, 1);
    let t0 = Instant::now();
    let mut asm = NotificationStreamAssembler::new();
    asm.append_at(&frame[..32], t0); // header, sender, recipient: no count yet
    assert!(!asm.append_at(&frame[32..33], t0 + ms(600)).reset);
    assert_eq!(asm.append_at(&frame[33..], t0 + ms(601)).frames, vec![frame]);
}

#[test]
fn leading_padding_is_discarded_not_dropped() {
    let frame = raw_frame(1, 0, 2, 0);
    let mut chunk = vec![3, 3, 3];
    chunk.extend_from_slice(&frame);
    let r = NotificationStreamAssembler::new().append(&chunk);
    assert_eq!(r.frames, vec![frame.clone()]);
    assert!(r.dropped_prefixes.is_empty());

    // Not uniform, so not padding: dropped byte by byte.
    let mut chunk = vec![3, 3, 4];
    chunk.extend_from_slice(&frame);
    let r = NotificationStreamAssembler::new().append(&chunk);
    assert_eq!(r.frames, vec![frame]);
    assert_eq!(r.dropped_prefixes, vec![3, 3, 4]);
}

#[test]
fn padding_longer_than_the_buffer_waits() {
    // 200 claims 200 bytes of padding; with two present it must neither
    // panic nor drop them yet.
    let mut asm = NotificationStreamAssembler::new();
    let r = asm.append(&[200, 200]);
    assert!(r.dropped_prefixes.is_empty() && !r.reset);
    assert_eq!(asm.buffer, vec![200, 200]);
}

#[test]
fn version_bytes_are_never_taken_for_padding() {
    // A lone 1 or 2 would look like one byte of padding.
    for v in [1u8, 2] {
        let frame = raw_frame(v, 0, 3, 0);
        let mut asm = NotificationStreamAssembler::new();
        asm.append(&frame[..1]);
        assert_eq!(asm.append(&frame[1..]).frames, vec![frame], "v{v}");
    }
}

#[test]
fn trailing_zeros_are_cleared() {
    let frame = raw_frame(1, 0, 2, 0);
    let mut asm = NotificationStreamAssembler::new();
    asm.append(&[0, 0, 0]);
    let r = asm.append(&frame);
    assert_eq!(r.frames, vec![frame.clone()]);
    assert!(r.dropped_prefixes.is_empty(), "the zeros were cleared, not dropped");

    // Not all zero: kept, then dropped once a frame follows.
    let mut asm = NotificationStreamAssembler::new();
    asm.append(&[0, 0, 7]);
    let r = asm.append(&frame);
    assert_eq!(r.dropped_prefixes, vec![0, 0, 7]);
    assert_eq!(r.frames, vec![frame]);
}

#[test]
fn hard_cap_is_eight_mib() {
    assert_eq!(HARD_CAP, 8_388_608);
    assert_eq!(MIN_PREFIX, 22);
}

#[test]
fn junk_waits_for_a_full_prefix_before_being_dropped() {
    let mut asm = NotificationStreamAssembler::new();
    let r = asm.append(&[7, 8, 9, 10, 11, 12, 13]);
    assert!(r.dropped_prefixes.is_empty(), "under 22 bytes nothing is scanned");
    assert_eq!(asm.buffer.len(), 7);
}

#[test]
fn padding_exactly_filling_the_buffer_is_discarded() {
    let mut asm = NotificationStreamAssembler::new();
    asm.append(&[3, 3, 3]);
    assert!(asm.buffer.is_empty());
}
