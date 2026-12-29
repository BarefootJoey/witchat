//! Fragment payload: 8-byte id + u16 index + u16 total + original type + chunk.

use crate::constants::{DEFAULT_FRAGMENT_SIZE, SENDER_ID_SIZE};
use crate::message_type::MessageType;
use crate::packet::Packet;
use crate::payload_limits;
use crate::request_sync::MAX_FRAGMENT_IDS;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fragment {
    pub id: [u8; 8],
    pub index: u16,
    pub total: u16,
    pub original_type: u8,
    pub data: Vec<u8>,
}

impl Fragment {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(13 + self.data.len());
        out.extend_from_slice(&self.id);
        out.extend_from_slice(&self.index.to_be_bytes());
        out.extend_from_slice(&self.total.to_be_bytes());
        out.push(self.original_type);
        out.extend_from_slice(&self.data);
        out
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() < 13 {
            return None;
        }
        let mut id = [0u8; 8];
        id.copy_from_slice(&data[..8]);
        let index = u16::from_be_bytes([data[8], data[9]]);
        let total = u16::from_be_bytes([data[10], data[11]]);
        let original_type = data[12];
        Some(Self { id, index, total, original_type, data: data[13..].to_vec() })
    }
}

/// Fragment header bytes around each chunk: packet header, sender, recipient
/// and the 13-byte fragment prefix (iOS `fragmentFrameOverhead` plus one).
const FRAGMENT_FRAME_OVERHEAD: usize = 14 + 8 + 8 + 13;
/// Android rejects fragment sets larger than this; iOS treats it as the
/// private-media contract (`privateMediaV1MaxFragments`).
pub const MAX_FRAGMENTS: usize = 256;
const MIN_CHUNK: usize = 64;
/// Open fragment streams at once; past this the oldest is dropped, so a
/// neighbor minting fresh ids cannot grow the table without bound.
const MAX_ASSEMBLIES: usize = 128;
/// Pieces per stream a receiver accepts, as the iOS fragment header check.
pub const MAX_RECEIVED_FRAGMENTS: usize = 10_000;
/// Bytes held across all open streams, as iOS
/// `defaultMaxTotalBufferedBytes`; also caps any one stream.
const MAX_BUFFERED_BYTES: usize = 16 * 1024 * 1024;

/// Chunk size so each fragment fits one write of `link_limit` bytes, as iOS
/// `fragmentChunkSize(forLinkLimit:)`, but never more than `max_pieces`
/// pieces (those then exceed the limit and travel as long writes).
pub fn chunk_for_link(link_limit: Option<usize>, packet_len: usize, max_pieces: usize) -> usize {
    let fit = link_limit.map_or(DEFAULT_FRAGMENT_SIZE, |l| l.saturating_sub(FRAGMENT_FRAME_OVERHEAD));
    let floor = packet_len.div_ceil(max_pieces.max(1));
    fit.min(DEFAULT_FRAGMENT_SIZE).max(floor).max(MIN_CHUNK)
}

pub fn split_packet(packet: &Packet, chunk_size: Option<usize>) -> Option<Vec<Packet>> {
    let full = packet.encode(false)?;
    let chunk = chunk_size.unwrap_or(DEFAULT_FRAGMENT_SIZE).max(1);
    if full.len() <= chunk {
        return Some(vec![packet.clone()]);
    }
    let chunks: Vec<&[u8]> = full.chunks(chunk).collect();
    // A count no receiver accepts would also wrap the u16 `total`.
    if chunks.len() > MAX_RECEIVED_FRAGMENTS {
        return None;
    }
    let total = chunks.len() as u16;
    // Random per packet, as in iOS: two fragmented packets from one sender
    // may be in flight at once (a file and a long DM) and must not merge.
    let mut id = [0u8; 8];
    id.copy_from_slice(&uuid::Uuid::new_v4().as_bytes()[..8]);
    Some(
        chunks
            .into_iter()
            .enumerate()
            .map(|(index, data)| {
                let frag =
                    Fragment { id, index: index as u16, total, original_type: packet.type_id, data: data.to_vec() };
                let mut out = Packet::new(MessageType::Fragment as u8, packet.sender_id, frag.encode());
                out.recipient_id = packet.recipient_id;
                out.timestamp = packet.timestamp;
                out.ttl = packet.ttl;
                out.is_rsr = packet.is_rsr;
                out
            })
            .collect(),
    )
}

/// Where a fragment came from, read off its outer packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FragmentEnvelope {
    pub sender: [u8; SENDER_ID_SIZE],
    /// No recipient (or the broadcast address): any neighbor may hold the
    /// missing pieces, so the stream can be recovered through gossip sync.
    pub broadcast: bool,
    /// A gossip-sync replay (`is_rsr`) rather than a live send.
    pub rsr: bool,
}

/// Reassembles fragment streams the way iOS `BLEFragmentAssemblyBuffer`
/// does (v2.1.3): streams keyed by sender and fragment id
/// (`BLEFragmentKey`), the first copy of each piece kept, expiry from the
/// last new piece, and a byte budget across all open streams.
#[derive(Default)]
pub struct FragmentAssembler {
    assemblies: HashMap<AssemblyKey, Assembly>,
    buffered_bytes: usize,
}

type AssemblyKey = ([u8; SENDER_ID_SIZE], [u8; 8]);

struct Assembly {
    original_type: u8,
    total: u16,
    broadcast: bool,
    chunks: HashMap<u16, Chunk>,
    bytes: usize,
    /// First piece: eviction order, as iOS `timestamp`.
    started: Instant,
    /// Last new piece: expiry and stall detection (upstream #2270).
    last_new: Instant,
    resync_asked: Option<Instant>,
}

struct Chunk {
    data: Vec<u8>,
    rsr: bool,
}

impl Assembly {
    fn new(fragment: &Fragment, broadcast: bool, now: Instant) -> Self {
        Self {
            original_type: fragment.original_type,
            total: fragment.total,
            broadcast,
            chunks: HashMap::new(),
            bytes: 0,
            started: now,
            last_new: now,
            resync_asked: None,
        }
    }

    /// The reassembled packet. It counts as a sync replay only when every
    /// piece arrived as one, as iOS requires before marking it `isRSR`; a
    /// live stream whose inner packet claims the flag is dropped (iOS
    /// `BLEFragmentHandler`), since the flag is not signed. So is a packet
    /// whose type is not the one the pieces claimed: the size budget and
    /// the sync gate judged the stream by that claim.
    fn into_packet(self) -> Option<Packet> {
        let mut full = Vec::with_capacity(self.bytes);
        let mut all_rsr = true;
        for index in 0..self.total {
            let chunk = self.chunks.get(&index)?;
            full.extend_from_slice(&chunk.data);
            all_rsr &= chunk.rsr;
        }
        let mut packet = Packet::decode(&full)?;
        if packet.type_id != self.original_type || (packet.is_rsr && !all_rsr) {
            return None;
        }
        packet.is_rsr = all_rsr;
        Some(packet)
    }
}

impl FragmentAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add one piece; the reassembled packet once the stream is complete.
    pub fn ingest(&mut self, envelope: FragmentEnvelope, fragment: Fragment) -> Option<Packet> {
        // An empty piece would let a sparse stream bypass the byte budget;
        // a nested fragment would recurse (upstream #2105).
        if fragment.data.is_empty()
            || fragment.total == 0
            || usize::from(fragment.total) > MAX_RECEIVED_FRAGMENTS
            || fragment.index >= fragment.total
            || fragment.original_type == MessageType::Fragment as u8
        {
            return None;
        }
        let key = (envelope.sender, fragment.id);
        let limit = payload_limits::max_frame_bytes(fragment.original_type).min(MAX_BUFFERED_BYTES);
        let held_bytes = match self.assemblies.get_mut(&key) {
            Some(open) => {
                if open.total != fragment.total
                    || open.original_type != fragment.original_type
                    || open.broadcast != envelope.broadcast
                {
                    return None;
                }
                if let Some(held) = open.chunks.get_mut(&fragment.index) {
                    // First copy wins and a repeat does not extend the
                    // stream's life; a sync replay of the same bytes may
                    // mark the piece as replayed.
                    if envelope.rsr && held.data == fragment.data {
                        held.rsr = true;
                    }
                    return None;
                }
                open.bytes
            }
            None => 0,
        };
        // Checked before any eviction, so an oversized piece costs another
        // stream nothing (upstream #2044); an open stream keeps its pieces.
        if held_bytes + fragment.data.len() > limit {
            return None;
        }

        let now = Instant::now();
        let (mut assembly, started) = match self.assemblies.remove(&key) {
            Some(open) => {
                self.buffered_bytes -= open.bytes;
                (open, false)
            }
            None => (Assembly::new(&fragment, envelope.broadcast, now), true),
        };
        assembly.bytes += fragment.data.len();
        assembly.last_new = now;
        assembly.chunks.insert(fragment.index, Chunk { data: fragment.data, rsr: envelope.rsr });
        if assembly.chunks.len() == usize::from(assembly.total) {
            return assembly.into_packet();
        }
        self.store_incomplete(key, assembly, started);
        None
    }

    /// Caps apply only when an incomplete stream is stored, so a rejected or
    /// single-piece fragment never evicts one in flight. Oldest-started goes
    /// first, as in iOS.
    fn store_incomplete(&mut self, key: AssemblyKey, assembly: Assembly, started: bool) {
        if started && self.assemblies.len() >= MAX_ASSEMBLIES {
            self.evict_oldest();
        }
        while self.buffered_bytes + assembly.bytes > MAX_BUFFERED_BYTES && self.evict_oldest() {}
        self.buffered_bytes += assembly.bytes;
        self.assemblies.insert(key, assembly);
    }

    fn evict_oldest(&mut self) -> bool {
        let Some(oldest) = self.assemblies.iter().min_by_key(|(key, a)| (a.started, **key)).map(|(key, _)| *key) else {
            return false;
        };
        if let Some(evicted) = self.assemblies.remove(&oldest) {
            self.buffered_bytes -= evicted.bytes;
        }
        true
    }

    /// Drop streams with no new piece for `max_age`.
    pub fn gc(&mut self, max_age: Duration) {
        let mut freed = 0;
        self.assemblies.retain(|_, a| {
            let keep = a.last_new.elapsed() < max_age;
            if !keep {
                freed += a.bytes;
            }
            keep
        });
        self.buffered_bytes -= freed;
    }

    /// iOS `stalledBroadcastFragmentIDs`: broadcast streams still missing
    /// pieces with no new one for `stalled_after`, not asked about within
    /// `retry_after`, longest-quiet first, at most [`MAX_FRAGMENT_IDS`].
    /// Fragmented REQUEST_SYNC is link-local and never asked about. The
    /// returned streams count as asked about.
    pub fn stalled_broadcast(&mut self, stalled_after: Duration, retry_after: Duration, now: Instant) -> Vec<[u8; 8]> {
        let mut stalled: Vec<(AssemblyKey, Instant)> = self
            .assemblies
            .iter()
            .filter(|(_, a)| {
                a.broadcast
                    && a.original_type != MessageType::RequestSync as u8
                    && a.chunks.len() < usize::from(a.total)
                    && now.saturating_duration_since(a.last_new) >= stalled_after
                    && a.resync_asked.is_none_or(|t| now.saturating_duration_since(t) >= retry_after)
            })
            .map(|(key, a)| (*key, a.last_new))
            .collect();
        stalled.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        stalled.truncate(MAX_FRAGMENT_IDS);
        for (key, _) in &stalled {
            if let Some(a) = self.assemblies.get_mut(key) {
                a.resync_asked = Some(now);
            }
        }
        stalled.into_iter().map(|((_, id), _)| id).collect()
    }
}

pub fn sender_as_fragment_id(sender: [u8; SENDER_ID_SIZE]) -> [u8; 8] {
    sender
}

#[cfg(test)]
#[path = "fragment_tests.rs"]
mod tests;
