//! Reassemble BLE GATT notifications into complete BitChat frames.
//!
//! Pinned to `NotificationStreamAssembler.swift`. Windows (and many
//! phones) deliver a 256-byte padded packet as several ATT notifications;
//! `Packet::decode` on a partial chunk silently drops the message.
//!
//! An ATT byte stream does not identify packet boundaries after an abandoned
//! prefix. Do not guess from a version byte in arbitrary payload data. The
//! parser discards an idle or over-age prefix before accepting more bytes.
//! Transport owners can also discard it during idle maintenance.
//!
//! A header whose declared payload exceeds the decoder's gate can never
//! decode. Discard a complete rejected frame at its structural boundary
//! so the next frame survives. Reset immediately on an incomplete
//! rejection rather than waiting for bytes the decoder cannot use.

use crate::constants::{
    FLAGS_OFFSET, FLAG_HAS_RECIPIENT, FLAG_HAS_ROUTE, FLAG_HAS_SIGNATURE, FLAG_IS_COMPRESSED, RECIPIENT_ID_SIZE,
    SENDER_ID_SIZE, SIGNATURE_SIZE, V1_HEADER_SIZE, V2_HEADER_SIZE,
};
use crate::payload_limits::{max_payload_bytes, MAX_FRAMED_FILE_BYTES};
use std::time::{Duration, Instant};

const HARD_CAP: usize = 8 * 1024 * 1024;
// Keep a small reusable buffer, not the allocation of a completed large frame.
const REUSE_CAP: usize = 4 * 1024;
// Slow ATT links can make progress for minutes, but an abandoned prefix
// must not consume unrelated traffic indefinitely.
const STALL_RESET: Duration = Duration::from_secs(30);
const MAX_FRAME_AGE: Duration = Duration::from_secs(600);
const LENGTH_OFFSET: usize = 12;

#[derive(Debug, Default)]
pub struct NotificationStreamAssembler {
    buffer: Vec<u8>,
    last_chunk: Option<Instant>,
    started_at: Option<Instant>,
}

#[derive(Debug, Default)]
pub struct AssembleResult {
    pub frames: Vec<Vec<u8>>,
    pub dropped_prefixes: Vec<u8>,
    pub reset: bool,
}

/// What a parsed header fixes about a frame's length: the prefix bytes ahead
/// of the payload, the declared payload length, and the flag-driven
/// additions.
#[derive(Clone, Copy)]
struct FrameShape {
    frame_prefix: usize,
    payload_length: usize,
    has_recipient: bool,
    has_signature: bool,
    has_route: bool,
}

impl FrameShape {
    /// The frame's structural length once every field the length depends on
    /// has arrived; `None` while the route count is outstanding or the
    /// length cannot be represented.
    fn resolved_length(&self, buffer: &[u8]) -> Option<usize> {
        let route_count_offset = self.frame_prefix + usize::from(self.has_recipient) * RECIPIENT_ID_SIZE;
        let mut frame_length = route_count_offset.checked_add(self.payload_length)?;
        if self.has_signature {
            frame_length = frame_length.checked_add(SIGNATURE_SIZE)?;
        }
        if self.has_route {
            let route_count = usize::from(*buffer.get(route_count_offset)?);
            frame_length = frame_length.checked_add(1 + route_count * SENDER_ID_SIZE)?;
        }
        Some(frame_length)
    }
}

impl NotificationStreamAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    fn reset_state(&mut self) {
        self.buffer = Vec::new();
        self.last_chunk = None;
        self.started_at = None;
    }

    /// A gate rejected this frame. When its structural end is already
    /// buffered, the frame is complete on the wire: drop exactly it and keep
    /// parsing (returns false). An incomplete rejection has no known end and
    /// may be lying about its own length, so the caller resets the stream
    /// (returns true).
    fn discard_rejected_frame_or_reset(&mut self, shape: FrameShape, now: Instant) -> bool {
        let Some(frame_length) = shape.resolved_length(&self.buffer) else {
            return true;
        };
        if self.buffer.len() < frame_length {
            return true;
        }
        self.buffer.drain(..frame_length);
        self.started_at = Some(now);
        false
    }

    fn discard_leading_padding(&mut self, now: Instant) -> bool {
        let first = match self.buffer.first().copied() {
            Some(first) => first,
            None => return false,
        };
        if first == 1 || first == 2 {
            return false;
        }
        let padding_length = first as usize;
        if padding_length == 0 || padding_length > self.buffer.len() {
            return false;
        }
        if !self.buffer[..padding_length].iter().all(|b| *b == first) {
            return false;
        }
        self.buffer.drain(..padding_length);
        self.last_chunk = None;
        // Whatever follows the padding starts a new frame, so its age must not
        // inherit the discarded bytes' origin.
        self.started_at = Some(now);
        true
    }

    /// Whether a stream needs to retain any incomplete bytes between writes.
    pub fn is_pending(&self) -> bool {
        !self.buffer.is_empty()
    }

    pub fn append(&mut self, chunk: &[u8]) -> AssembleResult {
        self.append_at(chunk, Instant::now())
    }

    /// Release an expired partial frame. Transport owners can call this on
    /// their maintenance tick even when the peer has stopped sending.
    pub fn discard_expired(&mut self, now: Instant) -> bool {
        let expired = self.last_chunk.is_some_and(|last| now.saturating_duration_since(last) >= STALL_RESET)
            || self.started_at.is_some_and(|start| now.saturating_duration_since(start) >= MAX_FRAME_AGE);
        if expired {
            self.reset_state();
        }
        expired
    }

    fn append_at(&mut self, chunk: &[u8], now: Instant) -> AssembleResult {
        let mut did_reset = self.discard_expired(now);
        if chunk.is_empty() {
            return AssembleResult { reset: did_reset, ..AssembleResult::default() };
        }
        if chunk.len() > HARD_CAP - self.buffer.len() {
            self.reset_state();
            return AssembleResult { reset: true, ..AssembleResult::default() };
        }
        self.started_at.get_or_insert(now);
        self.buffer.extend_from_slice(chunk);
        let mut frames = Vec::new();
        let mut dropped = Vec::new();
        let min_prefix = V1_HEADER_SIZE + SENDER_ID_SIZE;

        while self.buffer.len() >= min_prefix {
            let version = self.buffer[0];
            if version != 1 && version != 2 {
                if self.discard_leading_padding(now) {
                    continue;
                }
                dropped.push(self.buffer.remove(0));
                // The dropped byte exposed a different frame candidate.
                self.started_at = Some(now);
                continue;
            }
            let header_size = match version {
                1 => V1_HEADER_SIZE,
                2 => V2_HEADER_SIZE,
                _ => {
                    dropped.push(self.buffer.remove(0));
                    self.started_at = Some(now);
                    continue;
                }
            };
            let frame_prefix = header_size + SENDER_ID_SIZE;
            if self.buffer.len() < frame_prefix {
                break;
            }
            if FLAGS_OFFSET >= self.buffer.len() {
                break;
            }
            let flags = self.buffer[FLAGS_OFFSET];
            let has_recipient = flags & FLAG_HAS_RECIPIENT != 0;
            let has_signature = flags & FLAG_HAS_SIGNATURE != 0;
            let is_compressed = flags & FLAG_IS_COMPRESSED != 0;
            let has_route = version >= 2 && flags & FLAG_HAS_ROUTE != 0;

            let payload_length = if version == 2 {
                if self.buffer.len() < LENGTH_OFFSET + 4 {
                    break;
                }
                u32::from_be_bytes([
                    self.buffer[LENGTH_OFFSET],
                    self.buffer[LENGTH_OFFSET + 1],
                    self.buffer[LENGTH_OFFSET + 2],
                    self.buffer[LENGTH_OFFSET + 3],
                ]) as usize
            } else {
                if self.buffer.len() < LENGTH_OFFSET + 2 {
                    break;
                }
                u16::from_be_bytes([self.buffer[LENGTH_OFFSET], self.buffer[LENGTH_OFFSET + 1]]) as usize
            };

            // Mirror `Packet::decode`'s payload gates: anything past them is
            // rejected on arrival, so absorbing bytes toward such a claim only
            // parks memory a decoder can never release as a frame. A rejected
            // frame that is complete on the wire costs exactly its own bytes;
            // an incomplete one has no known end, so it resets the stream.
            let shape = FrameShape { frame_prefix, payload_length, has_recipient, has_signature, has_route };
            let reject = |asm: &mut Self| -> bool {
                if asm.discard_rejected_frame_or_reset(shape, now) {
                    asm.reset_state();
                    true
                } else {
                    false
                }
            };
            let payload_cap = if is_compressed { MAX_FRAMED_FILE_BYTES } else { max_payload_bytes(self.buffer[1]) };
            if payload_length > payload_cap {
                if reject(self) {
                    did_reset = true;
                    break;
                }
                continue;
            }

            // A compressed payload must be able to hold its decoded-size
            // field. Check that from the header alone: a routed header that
            // has not delivered its route count yet must not keep an
            // already-invalid prefix pending.
            let raw_len_bytes = if version == 2 { 4 } else { 2 };
            if is_compressed && payload_length <= raw_len_bytes {
                if reject(self) {
                    did_reset = true;
                    break;
                }
                continue;
            }

            let Some(frame_length) = shape.resolved_length(&self.buffer) else {
                // The route count has not arrived yet; wait for it.
                break;
            };

            if is_compressed {
                let payload_start = frame_length - payload_length - if has_signature { SIGNATURE_SIZE } else { 0 };
                if let Some(prefix) = self.buffer.get(payload_start..payload_start + raw_len_bytes) {
                    let decoded_size = if version == 2 {
                        u32::from_be_bytes(prefix.try_into().expect("four-byte prefix")) as usize
                    } else {
                        u16::from_be_bytes(prefix.try_into().expect("two-byte prefix")) as usize
                    };
                    if decoded_size > max_payload_bytes(self.buffer[1])
                        || decoded_size
                            > (payload_length - raw_len_bytes).saturating_mul(crate::constants::MAX_DEFLATE_RATIO)
                    {
                        if reject(self) {
                            did_reset = true;
                            break;
                        }
                        continue;
                    }
                }
            }

            if self.buffer.len() < frame_length {
                break;
            }

            frames.push(self.buffer[..frame_length].to_vec());
            self.buffer.drain(..frame_length);
            self.started_at = Some(now);
            let _ = self.discard_leading_padding(now);
        }

        self.discard_leading_padding(now);

        if !self.buffer.is_empty() && self.buffer.iter().all(|b| *b == 0) {
            self.reset_state();
        }

        self.last_chunk = self.is_pending().then_some(now);
        if self.last_chunk.is_none() {
            self.started_at = None;
        }
        // A complete frame may leave a megabyte-sized allocation even when
        // only a short prefix (or nothing) remains. Preserve that prefix and
        // its age, but release the excess instead of waiting for another write.
        if self.buffer.capacity() > REUSE_CAP && self.buffer.len() <= REUSE_CAP {
            self.buffer.shrink_to(REUSE_CAP);
        }
        AssembleResult { frames, dropped_prefixes: dropped, reset: did_reset }
    }
}

#[cfg(test)]
mod tests {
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
    fn progress_across_slow_att_chunks_does_not_expire() {
        let body: Vec<u8> = (0..500).map(|i| (i % 251) as u8).collect();
        let frame = Packet::new(MessageType::Message as u8, [1; 8], body).encode(false).unwrap();
        let mut asm = NotificationStreamAssembler::new();
        let start = Instant::now();
        let mut frames = Vec::new();
        for (i, chunk) in frame.chunks(20).enumerate() {
            let result = asm.append_at(chunk, start + Duration::from_secs(i as u64 * 20));
            assert!(!result.reset);
            frames.extend(result.frames);
        }
        assert_eq!(frames, vec![frame]);
        assert!(!asm.is_pending());
    }

    #[test]
    fn idle_partial_frame_is_cleared_before_next_frame() {
        let frame = sample();
        let mut asm = NotificationStreamAssembler::new();
        let start = Instant::now();
        assert!(asm.append_at(&frame[..20], start).frames.is_empty());
        let result = asm.append_at(&frame, start + STALL_RESET);
        assert!(result.reset);
        assert_eq!(result.frames, vec![frame]);
    }

    #[test]
    fn rejected_length_cannot_wrap_the_frame_boundary() {
        let shape = FrameShape {
            frame_prefix: V2_HEADER_SIZE + SENDER_ID_SIZE,
            payload_length: usize::MAX,
            has_recipient: true,
            has_signature: true,
            has_route: false,
        };
        assert_eq!(shape.resolved_length(&[]), None);

        let oversized = v2_wire(MessageType::FileTransfer as u8, 0, u32::MAX as usize);
        let mut asm = NotificationStreamAssembler::new();
        assert!(asm.append(&oversized).reset);
        assert!(!asm.is_pending());
        let frame = sample();
        assert_eq!(asm.append(&frame).frames, vec![frame]);
    }

    #[test]
    fn a_complete_large_frame_releases_excess_capacity_and_keeps_the_next_prefix() {
        let mut large = v2_wire(MessageType::FileTransfer as u8, 0, 64 * 1024);
        large.resize(large.len() + 64 * 1024, 0xA5);
        let next = sample();
        let mut chunk = large.clone();
        chunk.extend_from_slice(&next[..20]);
        let start = Instant::now();
        let mut asm = NotificationStreamAssembler::new();
        let first = asm.append_at(&chunk, start);
        assert_eq!(first.frames, vec![large.clone()]);
        assert!(!first.reset);
        assert_eq!(&asm.buffer, &next[..20]);
        assert!(asm.buffer.capacity() <= REUSE_CAP);
        assert_eq!(asm.started_at, Some(start));
        assert_eq!(asm.append_at(&next[20..], start + Duration::from_secs(1)).frames, vec![next]);
        assert!(!asm.is_pending());
        assert_eq!(asm.append(&large).frames, vec![large]);
        assert!(asm.buffer.capacity() <= REUSE_CAP);
    }

    #[test]
    fn an_idle_stream_releases_its_allocation_without_another_write() {
        let frame = sample();
        let mut asm = NotificationStreamAssembler::new();
        let start = Instant::now();
        assert!(asm.append_at(&frame[..20], start).frames.is_empty());
        assert!(!asm.discard_expired(start + STALL_RESET - Duration::from_millis(1)));
        assert!(asm.discard_expired(start + STALL_RESET));
        assert_eq!(asm.buffer.capacity(), 0);
        assert!(!asm.discard_expired(start + STALL_RESET));
        assert!(asm.append_at(&frame[..20], start + STALL_RESET).frames.is_empty());
        assert!(asm.append_at(&[], start + STALL_RESET * 2).reset);
        assert_eq!(asm.append_at(&frame, start + STALL_RESET * 2).frames, vec![frame]);
    }

    #[test]
    fn abandoned_prefix_cannot_consume_traffic_forever() {
        let frame = sample();
        let mut prefix = v2_wire(MessageType::FileTransfer as u8, 0, 100_000);
        prefix.truncate(V2_HEADER_SIZE + SENDER_ID_SIZE);
        let mut asm = NotificationStreamAssembler::new();
        let start = Instant::now();
        assert!(asm.append_at(&prefix, start).frames.is_empty());
        for secs in (5..600).step_by(5) {
            let result = asm.append_at(&frame, start + Duration::from_secs(secs));
            assert!(!result.reset);
            assert!(result.frames.is_empty());
        }
        let result = asm.append_at(&frame, start + MAX_FRAME_AGE);
        assert!(result.reset);
        assert_eq!(result.frames, vec![frame]);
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

    const ALL_TYPES: &[MessageType] = &[
        MessageType::Announce,
        MessageType::Message,
        MessageType::Leave,
        MessageType::CourierEnvelope,
        MessageType::NoiseHandshake,
        MessageType::NoiseEncrypted,
        MessageType::Fragment,
        MessageType::RequestSync,
        MessageType::FileTransfer,
        MessageType::BoardPost,
        MessageType::PrekeyBundle,
        MessageType::GroupMessage,
        MessageType::Ping,
        MessageType::Pong,
        MessageType::NostrCarrier,
        MessageType::VoiceFrame,
        MessageType::AnnounceV2,
    ];

    fn v2_wire(type_id: u8, flags: u8, payload_length: usize) -> Vec<u8> {
        let mut wire = Vec::new();
        wire.push(2u8);
        wire.push(type_id);
        wire.push(8); // ttl
        wire.extend_from_slice(&0u64.to_be_bytes()); // timestamp
        wire.push(flags);
        wire.extend_from_slice(&(payload_length as u32).to_be_bytes());
        wire.extend_from_slice(&[0x11u8; 8]); // sender
        wire
    }

    /// Raw-DEFLATE stored blocks: five header bytes per block plus the data
    /// verbatim, so the stream spans a chosen wire size while decoding to
    /// `data`.
    fn stored_deflate(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut rest = data;
        while rest.len() > u16::MAX as usize {
            let (head, tail) = rest.split_at(u16::MAX as usize);
            out.push(0u8); // not final, stored
            out.extend_from_slice(&(head.len() as u16).to_le_bytes());
            out.extend_from_slice(&(!(head.len() as u16)).to_le_bytes());
            out.extend_from_slice(head);
            rest = tail;
        }
        out.push(1u8); // final stored block
        out.extend_from_slice(&(rest.len() as u16).to_le_bytes());
        out.extend_from_slice(&(!(rest.len() as u16)).to_le_bytes());
        out.extend_from_slice(rest);
        out
    }

    #[test]
    fn the_largest_legitimate_frame_of_every_header_type_survives_the_stream() {
        for ty in ALL_TYPES {
            let cap = crate::payload_limits::max_payload_bytes(*ty as u8);
            // A 256-byte-cycled pattern stays uncompressed by the local policy,
            // so the wire frame lands exactly at the type's payload maximum.
            let body: Vec<u8> = (0..cap).map(|i| (i as u8) ^ 0xA5).collect();
            let mut pkt = Packet::new(*ty as u8, [0x11; 8], body);
            pkt.version = 2;
            let frame = pkt.encode(false).unwrap();
            let mut asm = NotificationStreamAssembler::new();
            let mut frames = Vec::new();
            for chunk in frame.chunks(997) {
                let result = asm.append(chunk);
                assert!(!result.reset, "{ty:?} must not reset at its largest legitimate frame");
                frames.extend(result.frames);
            }
            assert_eq!(frames.len(), 1, "{ty:?}");
            assert_eq!(frames[0], frame, "{ty:?}");
            assert!(Packet::decode(&frames[0]).is_some(), "{ty:?}");
            assert!(!asm.is_pending());
        }
    }

    #[test]
    fn a_compressed_frame_at_the_wire_cap_assembles_across_chunks() {
        let original = vec![0xa5u8; 1_179_661];
        let deflate = stored_deflate(&original);
        let mut wire = v2_wire(MessageType::FileTransfer as u8, FLAG_IS_COMPRESSED, deflate.len() + 4);
        wire.extend_from_slice(&(original.len() as u32).to_be_bytes()); // original size
        wire.extend_from_slice(&deflate);
        assert_eq!(deflate.len() + 4, crate::payload_limits::MAX_FRAMED_FILE_BYTES);
        let mut asm = NotificationStreamAssembler::new();
        let mut frames = Vec::new();
        for chunk in wire.chunks(64 * 1024) {
            let result = asm.append(chunk);
            assert!(!result.reset);
            frames.extend(result.frames);
        }
        assert_eq!(frames.len(), 1);
        assert_eq!(Packet::decode(&frames[0]).unwrap().payload, original);
        assert!(!asm.is_pending());
    }

    #[test]
    fn impossible_routed_length_is_refused_before_route_metadata() {
        let wire = v2_wire(MessageType::Ping as u8, FLAG_HAS_ROUTE, 100_000);
        let mut asm = NotificationStreamAssembler::new();
        assert!(asm.append(&wire).reset);
        assert!(!asm.is_pending());
    }

    #[test]
    fn impossible_compressed_length_is_refused_at_the_decoded_size_prefix() {
        let mut wire = v2_wire(MessageType::Ping as u8, FLAG_IS_COMPRESSED | FLAG_HAS_ROUTE, 1000);
        wire.push(1); // one route hop
        wire.extend_from_slice(&[7; SENDER_ID_SIZE]);
        wire.extend_from_slice(&5000u32.to_be_bytes());
        let mut asm = NotificationStreamAssembler::new();
        assert!(!asm.append(&wire[..wire.len() - 1]).reset);
        assert!(asm.append(&wire[wire.len() - 1..]).reset);
        assert!(!asm.is_pending());
    }

    #[test]
    fn a_claim_past_its_decoder_gate_resets_the_stream_at_once() {
        // An uncompressed ping claiming 100 KiB: the type's payload cap is 4 KiB,
        // and no decoder would ever accept the frame, so the bytes are not held.
        let mut oversized = v2_wire(MessageType::Ping as u8, 0, 100_000);
        oversized.extend_from_slice(&[0u8; 64]);
        let mut asm = NotificationStreamAssembler::new();
        let result = asm.append(&oversized);
        assert!(result.reset);
        assert!(result.frames.is_empty() && !asm.is_pending(), "the impossible claim is not retained");
        // The stream recovers on the next clean frame.
        let frame = sample();
        assert_eq!(asm.append(&frame).frames, vec![frame]);
        // A compressed claim past the wire cap resets the same way.
        let mut compressed = v2_wire(MessageType::FileTransfer as u8, FLAG_IS_COMPRESSED, MAX_FRAMED_FILE_BYTES + 1);
        compressed.extend_from_slice(&[0u8; 64]);
        let result = asm.append(&compressed);
        assert!(result.reset);
        assert!(result.frames.is_empty() && !asm.is_pending());
        let frame = sample();
        assert_eq!(asm.append(&frame).frames, vec![frame]);
    }
    #[test]
    fn discarded_padding_does_not_age_the_next_frame() {
        // Padding left incomplete at t=0 and finished by the next append's
        // prefix, then a ~30-chunk frame on the 20 s cadence that only
        // completes at t=600 s from the first append. Its age origin is the
        // padding discard at t=20 s, so it survives the 600 s frame lifetime
        // that a t=0 origin would have blown, and no gap reaches the idle
        // bound. The control starts the same frame at t=0: its chunk
        // arriving 600 s after its own start trips the lifetime and the
        // frame is abandoned, so the bound cannot pass vacuously.
        let body: Vec<u8> = (0..600).map(|i| (i as u8) ^ 0xA5).collect();
        let frame = Packet::new(MessageType::Message as u8, [1; 8], body).encode(false).unwrap();
        let chunks: Vec<Vec<u8>> = frame.chunks(21).map(<[u8]>::to_vec).collect();
        assert_eq!(chunks.len(), 30, "30 chunks at 20 s complete 580 s after their own start");

        let mut asm = NotificationStreamAssembler::new();
        let start = Instant::now();
        assert!(asm.append_at(&[4u8, 4u8], start).frames.is_empty(), "padding incomplete at t=0");
        let mut first = vec![4u8, 4u8];
        first.extend_from_slice(&chunks[0]);
        let opening = asm.append_at(&first, start + Duration::from_secs(20));
        assert!(opening.frames.is_empty() && !opening.reset, "the padding is discarded and the frame starts at t=20 s");
        let mut frames = Vec::new();
        for (i, chunk) in chunks.iter().enumerate().skip(1) {
            let at = start + Duration::from_secs(20 + i as u64 * 20);
            let result = asm.append_at(chunk, at);
            assert!(!result.reset, "no gap reaches the idle bound");
            frames.extend(result.frames);
        }
        assert_eq!(frames, [&frame[..]], "a frame behind discarded padding keeps its own age origin");

        // The same frame, chunked so it would complete 620 s after its own
        // t=0 start: the lifetime abandons it at the 600 s chunk instead.
        let mut control = NotificationStreamAssembler::new();
        let mut completed = Vec::new();
        let mut abandoned = false;
        for (i, chunk) in frame.chunks(20).enumerate() {
            let result = control.append_at(chunk, start + Duration::from_secs(i as u64 * 20));
            completed.extend(result.frames);
            abandoned |= result.reset;
        }
        assert!(completed.is_empty() && abandoned, "a frame 600 s past its own start is abandoned");
    }

    #[test]
    fn a_directed_v2_route_follows_the_entire_recipient_id() {
        let mut packet = Packet::new(MessageType::Message as u8, [0x11; 8], vec![0x42; 64]);
        packet.version = 2;
        packet.recipient_id = Some([0xaa; 8]);
        packet.route = Some(vec![[0x22; 8], [0x33; 8]]);
        let frame = packet.encode(false).unwrap();
        let trailing = sample();
        let route_count_offset = V2_HEADER_SIZE + SENDER_ID_SIZE + RECIPIENT_ID_SIZE;

        let mut asm = NotificationStreamAssembler::new();
        assert!(asm.append(&frame[..route_count_offset]).frames.is_empty());
        assert!(asm.is_pending());
        let tail: Vec<_> = frame[route_count_offset..].iter().chain(&trailing).copied().collect();
        let result = asm.append(&tail);
        assert_eq!(result.frames, vec![frame, trailing]);
        assert!(!result.reset);
        assert!(!asm.is_pending());
    }

    #[test]
    fn an_undersized_compressed_claim_resets_before_route_metadata() {
        // A routed v2 header declaring a three-byte compressed payload cannot
        // hold its four-byte decoded-size field. Only the fixed header and
        // sender have arrived, so the route count is still unknown.
        let mut routed = v2_wire(MessageType::FileTransfer as u8, FLAG_IS_COMPRESSED | FLAG_HAS_ROUTE, 3);
        routed.truncate(V2_HEADER_SIZE + SENDER_ID_SIZE);
        let mut asm = NotificationStreamAssembler::new();
        let result = asm.append(&routed);
        assert!(result.reset, "an impossible compressed claim must not stay pending");
        assert!(!asm.is_pending());
        let frame = sample();
        assert_eq!(asm.append(&frame).frames, vec![frame]);
    }

    /// A rejected frame that is complete on the wire costs exactly its own
    /// bytes: the frame behind it in the same append still decodes, no reset
    /// happens.
    #[test]
    fn a_complete_oversized_claim_is_discarded_and_the_next_frame_survives() {
        // An uncompressed ping claiming one byte past its 4 KiB payload cap.
        let mut rejected = v2_wire(MessageType::Ping as u8, 0, 4097);
        rejected.extend_from_slice(&[0u8; 4097]);
        let frame = sample();
        rejected.extend_from_slice(&frame);
        let mut asm = NotificationStreamAssembler::new();
        let result = asm.append(&rejected);
        assert_eq!(result.frames, vec![frame]);
        assert!(!result.reset);
    }

    #[test]
    fn a_complete_undersized_compressed_claim_is_discarded_and_the_next_frame_survives() {
        // A compressed payload of three bytes cannot hold its four-byte
        // decoded-size field, and the whole frame is already on the wire.
        let mut rejected = v2_wire(MessageType::FileTransfer as u8, FLAG_IS_COMPRESSED, 3);
        rejected.extend_from_slice(&[0u8; 3]);
        let frame = sample();
        rejected.extend_from_slice(&frame);
        let mut asm = NotificationStreamAssembler::new();
        let result = asm.append(&rejected);
        assert_eq!(result.frames, vec![frame]);
        assert!(!result.reset);
    }

    #[test]
    fn a_complete_invalid_decoded_size_claim_is_discarded_and_the_next_frame_survives() {
        // The decoded-size prefix claims 5000 bytes, past the ping payload
        // cap, and the whole frame is already on the wire.
        let mut rejected = v2_wire(MessageType::Ping as u8, FLAG_IS_COMPRESSED, 100);
        rejected.extend_from_slice(&5000u32.to_be_bytes());
        rejected.extend_from_slice(&[0u8; 96]);
        let frame = sample();
        rejected.extend_from_slice(&frame);
        let mut asm = NotificationStreamAssembler::new();
        let result = asm.append(&rejected);
        assert_eq!(result.frames, vec![frame]);
        assert!(!result.reset);
    }
}
