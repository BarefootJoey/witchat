//! Reassemble BLE GATT notifications into complete BitChat frames.
//!
//! Pinned to `NotificationStreamAssembler.swift`. Windows (and many
//! phones) deliver a 256-byte padded packet as several ATT notifications;
//! `Packet::decode` on a partial chunk silently drops the message.

use crate::constants::{
    FLAGS_OFFSET, FLAG_HAS_RECIPIENT, FLAG_HAS_ROUTE, FLAG_HAS_SIGNATURE, FLAG_IS_COMPRESSED, RECIPIENT_ID_SIZE,
    SENDER_ID_SIZE, SIGNATURE_SIZE, V1_HEADER_SIZE, V2_HEADER_SIZE,
};
use std::time::{Duration, Instant};

const HARD_CAP: usize = 8 * 1024 * 1024;
const STALL_RESET: Duration = Duration::from_millis(500);
const LENGTH_OFFSET: usize = 12;
const MIN_PREFIX: usize = V1_HEADER_SIZE + SENDER_ID_SIZE;

#[derive(Debug, Default)]
pub struct NotificationStreamAssembler {
    buffer: Vec<u8>,
    /// When the partial frame at the front started waiting. Its length is
    /// fixed once known (the header bytes never change), and completing or
    /// resetting the frame clears this, so no expected length is kept.
    pending_started: Option<Instant>,
}

#[derive(Debug, Default)]
pub struct AssembleResult {
    pub frames: Vec<Vec<u8>>,
    pub dropped_prefixes: Vec<u8>,
    /// Whole frames skipped because they can never decode, with the bytes
    /// after them kept.
    pub dropped_frames: usize,
    /// The whole buffer was discarded.
    pub reset: bool,
}

impl NotificationStreamAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    fn reset_state(&mut self) {
        self.buffer.clear();
        self.clear_pending();
    }

    fn discard_leading_padding(&mut self) -> bool {
        let first = match self.buffer.first().copied() {
            Some(b) => b,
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
        self.clear_pending();
        true
    }

    pub fn append(&mut self, chunk: &[u8]) -> AssembleResult {
        self.append_at(chunk, Instant::now())
    }

    /// `append` with the clock passed in, so the stall reset is testable.
    fn append_at(&mut self, chunk: &[u8], now: Instant) -> AssembleResult {
        let mut out = AssembleResult::default();
        if chunk.is_empty() {
            return out;
        }
        self.buffer.extend_from_slice(chunk);
        if self.buffer.len() > HARD_CAP {
            self.reset_state();
            out.reset = true;
            return out;
        }

        while self.buffer.len() >= MIN_PREFIX {
            let Some(&version) = self.buffer.first() else { break };
            if version != 1 && version != 2 {
                if !self.discard_leading_padding() {
                    out.dropped_prefixes.push(self.buffer.remove(0));
                    self.clear_pending();
                }
                continue;
            }
            let (frame_length, valid) = match scan(&self.buffer, version) {
                Scan::NeedMore => break,
                Scan::Corrupt => {
                    self.reset_state();
                    out.reset = true;
                    break;
                }
                Scan::Frame(len) => (len, true),
                Scan::Invalid(len) => (len, false),
            };
            if self.buffer.len() < frame_length {
                out.reset = self.note_partial(now);
                break;
            }
            self.clear_pending();
            let frame: Vec<u8> = self.buffer.drain(..frame_length).collect();
            if valid {
                out.frames.push(frame);
            } else {
                out.dropped_frames += 1;
            }
            let _ = self.discard_leading_padding();
        }

        if !self.discard_leading_padding() && !self.buffer.is_empty() && self.buffer.iter().all(|b| *b == 0) {
            self.reset_state();
        }
        out
    }

    fn clear_pending(&mut self) {
        self.pending_started = None;
    }

    /// Starts the stall timer for the partial frame at the front, or resets
    /// the stream when it has waited `STALL_RESET`. Returns whether it reset.
    fn note_partial(&mut self, now: Instant) -> bool {
        match self.pending_started {
            Some(started) => {
                if now.saturating_duration_since(started) >= STALL_RESET {
                    self.reset_state();
                    return true;
                }
            }
            None => self.pending_started = Some(now),
        }
        false
    }
}

enum Scan {
    /// The header is not all here yet.
    NeedMore,
    /// The header can never start a valid frame.
    Corrupt,
    /// The whole frame is this many bytes.
    Frame(usize),
    /// A frame of this many bytes that can never decode. Its end is as
    /// certain as a valid frame's, so only it is skipped (issue #14;
    /// iOS resets the whole stream here and loses the frames after it).
    Invalid(usize),
}

/// Reads the frame length from the header at the start of `buf`, whose
/// first byte is version 1 or 2.
fn scan(buf: &[u8], version: u8) -> Scan {
    let (header_size, length_bytes) = if version == 2 { (V2_HEADER_SIZE, 4) } else { (V1_HEADER_SIZE, 2) };
    let frame_prefix = header_size + SENDER_ID_SIZE;
    if buf.len() < frame_prefix {
        return Scan::NeedMore;
    }
    let Some(&flags) = buf.get(FLAGS_OFFSET) else {
        return Scan::NeedMore;
    };
    let length_field = buf.get(LENGTH_OFFSET..LENGTH_OFFSET + length_bytes);
    let payload_length = if version == 2 {
        length_field.and_then(|b| <[u8; 4]>::try_from(b).ok()).map(|b| u32::from_be_bytes(b) as usize)
    } else {
        length_field.and_then(|b| <[u8; 2]>::try_from(b).ok()).map(|b| usize::from(u16::from_be_bytes(b)))
    };
    let Some(payload_length) = payload_length else {
        return Scan::NeedMore;
    };
    let has_recipient = flags & FLAG_HAS_RECIPIENT != 0;

    let mut overhead = frame_prefix;
    if has_recipient {
        overhead += RECIPIENT_ID_SIZE;
    }
    if flags & FLAG_HAS_SIGNATURE != 0 {
        overhead += SIGNATURE_SIZE;
    }
    if version >= 2 && flags & FLAG_HAS_ROUTE != 0 {
        let route_count_offset = frame_prefix + if has_recipient { RECIPIENT_ID_SIZE } else { 0 };
        let Some(&route_count) = buf.get(route_count_offset) else {
            return Scan::NeedMore;
        };
        overhead += 1 + usize::from(route_count) * SENDER_ID_SIZE;
    }

    // Saturating: a v2 length near u32::MAX must not wrap on 32-bit targets.
    let frame_length = overhead.saturating_add(payload_length);
    if frame_length > HARD_CAP {
        return Scan::Corrupt;
    }
    // Too short to hold the compressed payload's original-size field.
    if flags & FLAG_IS_COMPRESSED != 0 && payload_length < length_bytes {
        return Scan::Invalid(frame_length);
    }
    Scan::Frame(frame_length)
}

#[cfg(test)]
#[path = "notify_stream_tests.rs"]
mod tests;
