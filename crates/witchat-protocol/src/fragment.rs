//! Fragment payload: 8-byte id + u16 index + u16 total + original type + chunk.

use crate::constants::{DEFAULT_FRAGMENT_SIZE, RECIPIENT_ID_SIZE, SENDER_ID_SIZE, V1_HEADER_SIZE};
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

const FRAGMENT_METADATA_BYTES: usize = 13;
const BROADCAST_FRAGMENT_OVERHEAD: usize = V1_HEADER_SIZE + SENDER_ID_SIZE + FRAGMENT_METADATA_BYTES;
/// Android rejects fragment sets larger than this; iOS treats it as the
/// private-media contract (`privateMediaV1MaxFragments`).
pub const MAX_FRAGMENTS: usize = 256;
const MIN_CHUNK: usize = 64;
/// Open fragment streams at once; past this the quietest is dropped, so a
/// neighbor minting fresh ids cannot grow the table without bound.
const MAX_ASSEMBLIES: usize = 128;
// Preserve the full desktop wire range for one stream while bounding
// aggregate map entries across all simultaneously open streams.
const MAX_BUFFERED_CHUNKS: usize = u16::MAX as usize;
// Bound the retained data separately from map entries. This leaves room
// for several maximum-size desktop assemblies even under sustained traffic.
const MAX_BUFFERED_BYTES: usize = 8 * 1024 * 1024;

/// Smallest packet capacity that fits a broadcast within the fragment ceiling.
pub fn packet_capacity_for_fragments(wire_len: usize) -> usize {
    BROADCAST_FRAGMENT_OVERHEAD + wire_len.div_ceil(MAX_FRAGMENTS)
}

/// One fragment's payload budget: the fragment packet's wire cap minus the
/// 13 fragment bytes (`id`, `index`, `total`, `original_type`).
fn max_fragment_payload() -> usize {
    payload_limits::max_payload_bytes(MessageType::Fragment as u8) - FRAGMENT_METADATA_BYTES
}

/// Largest encoded packet that still splits into `MAX_FRAGMENTS` wire
/// fragments (one piece each of the full payload budget). Producers refuse
/// a packet above this: no receiver represents it.
pub fn max_split_wire_bytes() -> usize {
    MAX_FRAGMENTS * max_fragment_payload()
}

/// Whether `full_len` encoded bytes split into at most `MAX_FRAGMENTS`
/// pieces of `chunk_size` (`None` is [`DEFAULT_FRAGMENT_SIZE`]). The chunk
/// is clamped to one fragment's payload budget exactly as `split_packet`
/// clamps it, so this is the splitter's refusal rule stated up front.
pub fn fits_fragment_budget(full_len: usize, chunk_size: Option<usize>) -> bool {
    let chunk = chunk_size.unwrap_or(DEFAULT_FRAGMENT_SIZE).max(1).min(max_fragment_payload());
    full_len.div_ceil(chunk) <= MAX_FRAGMENTS
}

/// Preferred broadcast chunk size with the legacy minimum chunk size.
pub fn chunk_for_link(link_limit: Option<usize>, packet_len: usize) -> usize {
    chunk_for_link_with_recipient(link_limit, packet_len, false).max(MIN_CHUNK)
}

/// Prefer fragments that fit one write of `link_limit` bytes, as iOS
/// `fragmentChunkSize(forLinkLimit:)`, but never more than `MAX_FRAGMENTS`
/// pieces. The chunk is a fragment payload budget per piece: it never
/// exceeds one fragment's wire cap minus the fragment metadata, and where
/// fitting all fragments is impossible, it grows to keep the piece count at
/// `MAX_FRAGMENTS`. Stream writers can use long writes; packet writers
/// refuse a frame that exceeds their capacity.
pub fn chunk_for_link_with_recipient(link_limit: Option<usize>, packet_len: usize, directed: bool) -> usize {
    let overhead = BROADCAST_FRAGMENT_OVERHEAD + usize::from(directed) * RECIPIENT_ID_SIZE;
    let fit = link_limit.map_or(DEFAULT_FRAGMENT_SIZE, |l| l.saturating_sub(overhead));
    let floor = packet_len.div_ceil(MAX_FRAGMENTS);
    let preferred = if fit == 0 { MIN_CHUNK } else { fit.min(DEFAULT_FRAGMENT_SIZE) };
    preferred.max(floor)
}

pub fn split_packet(packet: &Packet, chunk_size: Option<usize>) -> Option<Vec<Packet>> {
    let full = packet.encode(false)?;
    let chunk = chunk_size.unwrap_or(DEFAULT_FRAGMENT_SIZE).max(1);
    if full.len() <= chunk {
        return Some(vec![packet.clone()]);
    }
    if !fits_fragment_budget(full.len(), chunk_size) {
        return None;
    }
    let chunk = chunk.min(max_fragment_payload());
    let chunks: Vec<&[u8]> = full.chunks(chunk).collect();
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

pub struct FragmentAssembler {
    assemblies: HashMap<AssemblyKey, Assembly>,
    max_fragments: usize,
    buffered_chunks: usize,
    buffered_bytes: usize,
}

impl Default for FragmentAssembler {
    fn default() -> Self {
        // Desktop peers historically accept the full wire index range.
        Self { assemblies: HashMap::new(), max_fragments: u16::MAX as usize, buffered_chunks: 0, buffered_bytes: 0 }
    }
}

type AssemblyKey = ([u8; 8], [u8; 8]);

struct Assembly {
    original_type: u8,
    total: u16,
    chunks: HashMap<u16, Vec<u8>>,
    bytes: usize,
    seen: Instant,
    /// Addressed to everyone, so any neighbor may hold the missing pieces.
    broadcast: bool,
    resync_asked: Option<Instant>,
    has_replay: bool,
}

impl FragmentAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stricter assembly budget for the public-only headless profile.
    pub fn public_only() -> Self {
        Self { max_fragments: MAX_FRAGMENTS, ..Self::default() }
    }

    pub fn ingest(&mut self, fragment: Fragment) -> Option<Packet> {
        self.ingest_from(fragment, false)
    }

    /// `broadcast`: the fragment packet had no recipient (or the broadcast
    /// address), so its stream can be recovered through gossip sync.
    pub fn ingest_from(&mut self, fragment: Fragment, broadcast: bool) -> Option<Packet> {
        self.ingest_observed(fragment, broadcast, false).map(|(packet, _)| packet)
    }

    /// A replayed piece makes the completed stream historical even if its
    /// last piece was live. Only pieces used in the assembly count.
    pub fn ingest_observed(&mut self, fragment: Fragment, broadcast: bool, replay: bool) -> Option<(Packet, bool)> {
        self.ingest_observed_from([0; 8], fragment, broadcast, replay)
    }

    /// Keep distinct envelope senders in separate assembly namespaces.
    pub fn ingest_observed_from(
        &mut self,
        sender: [u8; 8],
        fragment: Fragment,
        broadcast: bool,
        replay: bool,
    ) -> Option<(Packet, bool)> {
        let key = (sender, fragment.id);
        if fragment.data.is_empty()
            || fragment.total == 0
            || fragment.total as usize > self.max_fragments
            || fragment.index >= fragment.total
        {
            return None;
        }
        let max_frame = payload_limits::max_frame_bytes(fragment.original_type);
        if fragment.data.len() > max_frame {
            return None;
        }
        let current = self.assemblies.get(&key);
        if fragment.total == 1 && current.is_none() {
            return Packet::decode(&fragment.data).map(|packet| (packet, replay));
        }
        if current.is_some_and(|entry| {
            entry.total != fragment.total
                || entry.original_type != fragment.original_type
                || entry.chunks.contains_key(&fragment.index)
        }) {
            return None;
        }
        if current.is_some_and(|entry| fragment.data.len() > max_frame.saturating_sub(entry.bytes)) {
            self.remove_assembly(&key);
            return None;
        }
        let finishing = current.map_or(0, |entry| entry.chunks.len()) + 1 == usize::from(fragment.total);
        let piece_bytes = fragment.data.len();
        let retained = current.is_some();
        if !finishing {
            while self.buffered_chunks >= MAX_BUFFERED_CHUNKS || piece_bytes > MAX_BUFFERED_BYTES - self.buffered_bytes
            {
                // Prefer progress on a retained stream over admitting a new one.
                if !retained {
                    return None;
                }
                self.evict_quietest(Some(key))?;
            }
        }
        if !retained && self.assemblies.len() >= MAX_ASSEMBLIES {
            self.evict_quietest(None)?;
        }
        let entry = self.assemblies.entry(key).or_insert_with(|| Assembly {
            original_type: fragment.original_type,
            total: fragment.total,
            chunks: HashMap::new(),
            bytes: 0,
            seen: Instant::now(),
            broadcast,
            resync_asked: None,
            has_replay: false,
        });
        if !finishing {
            entry.bytes += piece_bytes;
            entry.has_replay |= replay;
            entry.chunks.insert(fragment.index, fragment.data);
            self.buffered_chunks += 1;
            self.buffered_bytes += piece_bytes;
            entry.seen = Instant::now();
            return None;
        }
        // Assemble the final piece directly, leaving the buffered budget unchanged.
        let mut full = Vec::with_capacity(entry.bytes + fragment.data.len());
        for i in 0..entry.total {
            full.extend_from_slice(if i == fragment.index { &fragment.data } else { entry.chunks.get(&i)? });
        }
        let has_replay = entry.has_replay || replay;
        self.remove_assembly(&key);
        Packet::decode(&full).map(|packet| (packet, has_replay))
    }

    fn evict_quietest(&mut self, except: Option<AssemblyKey>) -> Option<()> {
        let quietest = self
            .assemblies
            .iter()
            .filter(|(id, _)| Some(**id) != except)
            .min_by_key(|(id, entry)| (entry.seen, **id))
            .map(|(id, _)| *id)?;
        self.remove_assembly(&quietest);
        Some(())
    }

    fn remove_assembly(&mut self, id: &AssemblyKey) {
        if let Some(assembly) = self.assemblies.remove(id) {
            self.buffered_chunks -= assembly.chunks.len();
            self.buffered_bytes -= assembly.bytes;
        }
    }

    /// Whether the live assembly can reuse this cached piece.
    pub fn holds(&self, fragment: &Fragment) -> bool {
        self.holds_from([0; 8], fragment)
    }

    pub fn holds_from(&self, sender: [u8; 8], fragment: &Fragment) -> bool {
        self.assemblies.get(&(sender, fragment.id)).is_some_and(|entry| {
            entry.total == fragment.total
                && entry.original_type == fragment.original_type
                && entry.chunks.get(&fragment.index) == Some(&fragment.data)
        })
    }

    pub fn gc(&mut self, max_age: Duration) {
        let mut expired_chunks = 0;
        let mut expired_bytes = 0;
        self.assemblies.retain(|_, assembly| {
            let keep = assembly.seen.elapsed() < max_age;
            if !keep {
                expired_chunks += assembly.chunks.len();
                expired_bytes += assembly.bytes;
            }
            keep
        });
        self.buffered_chunks -= expired_chunks;
        self.buffered_bytes -= expired_bytes;
    }

    /// iOS `stalledBroadcastFragmentIDs`: broadcast streams still missing
    /// pieces and quiet for `stalled_after`, not asked about within
    /// `retry_after`, longest-quiet first, at most [`MAX_FRAGMENT_IDS`].
    /// The returned streams count as asked about.
    pub fn stalled_broadcast(&mut self, stalled_after: Duration, retry_after: Duration, now: Instant) -> Vec<[u8; 8]> {
        let mut stalled: Vec<(AssemblyKey, Instant)> = self
            .assemblies
            .iter()
            .filter(|(_, a)| {
                a.broadcast
                    && (a.chunks.len() as u16) < a.total
                    && now.saturating_duration_since(a.seen) >= stalled_after
                    && a.resync_asked.is_none_or(|t| now.saturating_duration_since(t) >= retry_after)
            })
            .map(|(id, a)| (*id, a.seen))
            .collect();
        stalled.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let mut selected = std::collections::HashSet::new();
        let ids: Vec<_> =
            stalled.iter().map(|(id, _)| id.1).filter(|id| selected.insert(*id)).take(MAX_FRAGMENT_IDS).collect();
        for (id, _) in stalled {
            if selected.contains(&id.1) {
                if let Some(assembly) = self.assemblies.get_mut(&id) {
                    assembly.resync_asked = Some(now);
                }
            }
        }
        ids
    }
}

pub fn sender_as_fragment_id(sender: [u8; SENDER_ID_SIZE]) -> [u8; 8] {
    sender
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(id: u8, index: u16, total: u16) -> Fragment {
        Fragment { id: [id; 8], index, total, original_type: MessageType::Message as u8, data: vec![index as u8; 8] }
    }

    #[test]
    fn desktop_fragment_budget_ignores_empty_and_duplicate_pieces() {
        let mut assembler = FragmentAssembler::new();
        let total = u16::MAX;
        let mut empty = piece(1, 0, total);
        empty.data.clear();
        assert!(assembler.ingest(empty).is_none());
        assert!(assembler.assemblies.is_empty());

        for index in 0..total - 1 {
            let mut fragment = piece(1, index, total);
            fragment.original_type = MessageType::FileTransfer as u8;
            assert!(assembler.ingest(fragment).is_none());
        }
        let mut duplicate = piece(1, 0, total);
        duplicate.original_type = MessageType::FileTransfer as u8;
        assert!(assembler.ingest(duplicate).is_none());
        assert_eq!(assembler.buffered_chunks, usize::from(total - 1));
        assert_eq!(assembler.assemblies[&([0; 8], [1; 8])].bytes, usize::from(total - 1) * 8);

        assert!(assembler.ingest(piece(2, 0, 2)).is_none());
        assert!(assembler.ingest(piece(3, 0, 2)).is_none());
        assert_eq!(assembler.buffered_chunks, MAX_BUFFERED_CHUNKS);
        assert!(!assembler.assemblies.contains_key(&([0; 8], [3; 8])));
        let mut last = piece(1, total - 1, total);
        last.original_type = MessageType::FileTransfer as u8;
        // The synthetic bytes cannot decode as a packet, but completion releases its slots.
        assert!(assembler.ingest(last).is_none());
        assert_eq!(assembler.buffered_chunks, 1);
        assert_eq!(assembler.buffered_bytes, 8);
        assert!(!assembler.assemblies.contains_key(&([0; 8], [1; 8])));
        assembler.gc(Duration::ZERO);
        assert_eq!(assembler.buffered_chunks, 0);
        assert_eq!(assembler.buffered_bytes, 0);
        assert!(assembler.assemblies.is_empty());
    }

    #[test]
    fn retained_stream_progress_evicts_another_stream_at_capacity() {
        let mut assembler = FragmentAssembler::new();
        let total = 40_000;
        for (id, count) in [(1, 32_768), (2, 32_767)] {
            for index in 0..count {
                let mut fragment = piece(id, index, total);
                fragment.original_type = MessageType::FileTransfer as u8;
                assert!(assembler.ingest(fragment).is_none());
            }
        }
        assert_eq!(assembler.buffered_chunks, MAX_BUFFERED_CHUNKS);
        let mut next = piece(1, 32_768, total);
        next.original_type = MessageType::FileTransfer as u8;
        assert!(assembler.ingest(next).is_none());
        assert_eq!(assembler.buffered_chunks, 32_769);
        assert!(!assembler.assemblies.contains_key(&([0; 8], [2; 8])));
    }

    #[test]
    fn retained_bytes_bound_fragment_assemblies_across_streams() {
        let mut assembler = FragmentAssembler::new();
        let fragment = |id, index| Fragment {
            id: [id; 8],
            index,
            total: 1024,
            original_type: MessageType::FileTransfer as u8,
            data: vec![1; 1024],
        };
        for id in 0..16 {
            for index in 0..512 {
                assert!(assembler.ingest(fragment(id, index)).is_none());
            }
        }
        assert_eq!(assembler.buffered_bytes, MAX_BUFFERED_BYTES);
        assert!(assembler.buffered_chunks < MAX_BUFFERED_CHUNKS);
        let new_stream = fragment(16, 0);
        assert!(assembler.ingest(new_stream.clone()).is_none());
        assert!(!assembler.holds(&new_stream));

        let continuation = fragment(0, 512);
        assert!(assembler.ingest(continuation.clone()).is_none());
        assert!(assembler.holds(&continuation));
        assert!(!assembler.holds(&fragment(1, 0)));
        assert_eq!(assembler.buffered_bytes, MAX_BUFFERED_BYTES - 511 * 1024);
        assert!(assembler.ingest(new_stream.clone()).is_none());
        assert!(assembler.holds(&new_stream));

        assembler.gc(Duration::ZERO);
        assert_eq!(assembler.buffered_bytes, 0);
        assert_eq!(assembler.buffered_chunks, 0);
    }

    #[test]
    fn public_assembly_limit_does_not_change_desktop_ingress() {
        let oversized = piece(1, 0, MAX_FRAGMENTS as u16 + 1);
        let mut public = FragmentAssembler::public_only();
        assert!(public.ingest(oversized.clone()).is_none());
        assert!(public.assemblies.is_empty());
        let mut desktop = FragmentAssembler::new();
        assert!(desktop.ingest(oversized).is_none());
        assert_eq!(desktop.assemblies.len(), 1);
        assert!(public.ingest(piece(2, 0, MAX_FRAGMENTS as u16)).is_none());
        assert_eq!(public.assemblies.len(), 1);
    }

    #[test]
    fn splitter_never_returns_a_set_above_the_compatible_limit() {
        let mut packet = Packet::new(MessageType::Message as u8, [1; 8], Vec::new());
        packet.version = 2;
        packet.route = Some(vec![[2; 8]; 32]);
        let size = packet.encode(false).unwrap().len();
        assert!(size > MAX_FRAGMENTS);
        assert!(split_packet(&packet, Some(1)).is_none());
        let pieces = split_packet(&packet, Some(size.div_ceil(MAX_FRAGMENTS))).unwrap();
        assert!(pieces.len() <= MAX_FRAGMENTS);
    }

    #[test]
    fn split_boundary_is_the_fragment_ceiling_times_one_fragment_payload() {
        // Pseudo-random body, so the encoder keeps it uncompressed and the
        // wire length is the payload plus the bare v2 envelope.
        let body = |len: usize| -> Packet {
            let mut packet = Packet::new(
                MessageType::Message as u8,
                [1; 8],
                (0..len).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect(),
            );
            packet.version = 2;
            packet
        };
        let envelope = body(0).encode(false).unwrap().len();
        let largest = max_split_wire_bytes();
        assert_eq!(largest, MAX_FRAGMENTS * (payload_limits::max_payload_bytes(MessageType::Fragment as u8) - 13));
        let biggest = body(largest - envelope);
        assert_eq!(biggest.encode(false).unwrap().len(), largest);
        let chunk = max_fragment_payload();
        assert_eq!(split_packet(&biggest, Some(chunk)).unwrap().len(), MAX_FRAGMENTS);
        let over = body(largest - envelope + 1);
        assert_eq!(over.encode(false).unwrap().len(), largest + 1);
        assert!(split_packet(&over, Some(chunk)).is_none());
    }

    #[test]
    fn fragment_namespaces_are_scoped_to_the_envelope_sender() {
        let mut assembler = FragmentAssembler::new();
        let first = piece(1, 0, 2);
        let mut second = first.clone();
        second.data.push(7);
        assert!(assembler.ingest_observed_from([1; 8], first.clone(), true, false).is_none());
        assert!(assembler.ingest_observed_from([2; 8], second.clone(), true, true).is_none());
        assert!(assembler.holds_from([1; 8], &first));
        assert!(assembler.holds_from([2; 8], &second));
        assert!(!assembler.holds_from([1; 8], &second));
        assert_eq!(assembler.assemblies.len(), 2);
    }

    #[test]
    fn stalled_broadcast_streams_are_asked_about_once_per_retry() {
        let mut assembler = FragmentAssembler::new();
        assembler.ingest_from(piece(1, 0, 3), true);
        assembler.ingest_from(piece(2, 0, 3), false);
        let quiet = Duration::from_secs(5);
        let retry = Duration::from_secs(10);
        let now = Instant::now();
        assert!(assembler.stalled_broadcast(quiet, retry, now).is_empty(), "not quiet long enough");
        let later = now + Duration::from_secs(6);
        assert_eq!(assembler.stalled_broadcast(quiet, retry, later), [[1; 8]], "only the broadcast stream");
        assert!(assembler.stalled_broadcast(quiet, retry, later + Duration::from_secs(5)).is_empty());
        assert_eq!(assembler.stalled_broadcast(quiet, retry, later + retry).len(), 1);
    }

    #[test]
    fn one_piece_does_not_displace_an_unfinished_stream_at_capacity() {
        let mut assembler = FragmentAssembler::new();
        for id in 0..MAX_ASSEMBLIES {
            assembler.ingest(piece(id as u8, 0, 2));
        }
        let packet = Packet::new(MessageType::Message as u8, [1; 8], b"one piece".to_vec());
        let fragment = Fragment { data: packet.encode(false).unwrap(), ..piece(200, 0, 1) };

        assert_eq!(assembler.ingest(fragment), Some(packet));
        assert_eq!(assembler.assemblies.len(), MAX_ASSEMBLIES);
        assert!(assembler.holds(&piece(0, 0, 2)));
    }

    #[test]
    fn repair_selection_counts_distinct_streams_and_marks_each_eligible_sender() {
        let mut assembler = FragmentAssembler::new();
        assembler.ingest_observed_from([1; 8], piece(1, 0, 2), true, false);
        assembler.ingest_observed_from([2; 8], piece(1, 0, 2), true, false);
        for id in 2..=MAX_FRAGMENT_IDS {
            assembler.ingest_from(piece(id as u8, 0, 2), true);
        }
        let now = Instant::now();
        let retry = Duration::from_secs(10);
        let ids = assembler.stalled_broadcast(Duration::ZERO, retry, now);
        assert_eq!(ids.len(), MAX_FRAGMENT_IDS);
        assert!(ids.contains(&[MAX_FRAGMENT_IDS as u8; 8]));
        assert!(assembler.stalled_broadcast(Duration::ZERO, retry, now).is_empty());
    }

    #[test]
    fn open_streams_are_capped_dropping_the_quietest() {
        let mut assembler = FragmentAssembler::new();
        let first = Fragment { id: [0xff; 8], ..piece(0, 0, 2) };
        assembler.ingest(first);
        std::thread::sleep(Duration::from_millis(5));
        for n in 0..MAX_ASSEMBLIES as u32 {
            let mut id = [0u8; 8];
            id[..4].copy_from_slice(&n.to_be_bytes());
            assembler.ingest(Fragment { id, ..piece(0, 0, 2) });
        }
        assert_eq!(assembler.assemblies.len(), MAX_ASSEMBLIES);
        assert!(!assembler.assemblies.contains_key(&([0; 8], [0xff; 8])), "the oldest stream goes first");
    }
}
