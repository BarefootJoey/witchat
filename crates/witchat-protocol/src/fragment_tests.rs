use super::*;

const ALICE: [u8; 8] = [0xA1; 8];
const BOB: [u8; 8] = [0xB0; 8];

fn live(sender: [u8; 8]) -> FragmentEnvelope {
    FragmentEnvelope { sender, broadcast: true, rsr: false }
}

fn replayed(sender: [u8; 8]) -> FragmentEnvelope {
    FragmentEnvelope { rsr: true, ..live(sender) }
}

fn piece(id: u8, index: u16, total: u16) -> Fragment {
    Fragment { id: [id; 8], index, total, original_type: MessageType::Message as u8, data: vec![index as u8; 8] }
}

/// A real packet cut into `Fragment`s of 32 bytes.
fn pieces_of(packet: &Packet) -> Vec<Fragment> {
    split_packet(packet, Some(32)).unwrap().iter().map(|p| Fragment::decode(&p.payload).unwrap()).collect()
}

fn message(text: &str) -> Packet {
    let mut packet = Packet::new(MessageType::Message as u8, ALICE, text.as_bytes().to_vec());
    packet.timestamp = 1_764_460_800_000;
    packet
}

#[test]
fn stalled_broadcast_streams_are_asked_about_once_per_retry() {
    let mut assembler = FragmentAssembler::new();
    assembler.ingest(live(ALICE), piece(1, 0, 3));
    assembler.ingest(FragmentEnvelope { broadcast: false, ..live(ALICE) }, piece(2, 0, 3));
    let request_sync = Fragment { original_type: MessageType::RequestSync as u8, ..piece(3, 0, 3) };
    assembler.ingest(live(ALICE), request_sync);
    let quiet = Duration::from_secs(5);
    let retry = Duration::from_secs(10);
    let now = Instant::now();
    assert!(assembler.stalled_broadcast(quiet, retry, now).is_empty(), "not quiet long enough");
    let later = now + Duration::from_secs(6);
    assert_eq!(assembler.stalled_broadcast(quiet, retry, later), [[1; 8]], "only the broadcast message stream");
    assert!(assembler.stalled_broadcast(quiet, retry, later + Duration::from_secs(5)).is_empty());
    assert_eq!(assembler.stalled_broadcast(quiet, retry, later + retry).len(), 1);
}

#[test]
fn open_streams_are_capped_dropping_the_oldest() {
    let mut assembler = FragmentAssembler::new();
    assembler.ingest(live(ALICE), Fragment { id: [0xff; 8], ..piece(0, 0, 2) });
    std::thread::sleep(Duration::from_millis(5));
    for n in 0..MAX_ASSEMBLIES as u32 {
        let mut id = [0u8; 8];
        id[..4].copy_from_slice(&n.to_be_bytes());
        assembler.ingest(live(ALICE), Fragment { id, ..piece(0, 0, 2) });
    }
    assert_eq!(assembler.assemblies.len(), MAX_ASSEMBLIES);
    assert!(!assembler.assemblies.contains_key(&(ALICE, [0xff; 8])), "the oldest stream goes first");
}

#[test]
fn streams_are_keyed_by_sender_and_id() {
    let from_alice = message("from alice, long enough to need three or more fragments");
    let from_bob = Packet { sender_id: BOB, ..message("from bob, also long enough to need three fragments") };
    let mut alice_pieces = pieces_of(&from_alice);
    let mut bob_pieces = pieces_of(&from_bob);
    // Same fragment id from two senders (iOS `BLEFragmentKey`).
    for p in alice_pieces.iter_mut().chain(bob_pieces.iter_mut()) {
        p.id = [7; 8];
    }
    let mut assembler = FragmentAssembler::new();
    let mut done = Vec::new();
    for (a, b) in alice_pieces.into_iter().zip(bob_pieces) {
        done.extend(assembler.ingest(live(ALICE), a));
        done.extend(assembler.ingest(live(BOB), b));
    }
    assert_eq!(done, vec![from_alice, from_bob]);
    assert_eq!(assembler.buffered_bytes, 0);
}

#[test]
fn the_first_copy_wins_and_a_repeat_does_not_extend_the_stream() {
    let mut assembler = FragmentAssembler::new();
    assembler.ingest(live(ALICE), piece(1, 0, 2));
    let key = (ALICE, [1; 8]);
    let first_seen = assembler.assemblies[&key].last_new;
    std::thread::sleep(Duration::from_millis(5));
    let forged = Fragment { data: vec![0xEE; 8], ..piece(1, 0, 2) };
    assert!(assembler.ingest(live(ALICE), forged).is_none());
    let open = &assembler.assemblies[&key];
    assert_eq!(open.chunks[&0].data, vec![0; 8], "first copy kept");
    assert_eq!(open.last_new, first_seen, "expiry follows the last new piece (upstream #2270)");
    assert_eq!(assembler.buffered_bytes, 8);
}

#[test]
fn an_oversized_first_piece_evicts_nothing() {
    let mut assembler = FragmentAssembler::new();
    for n in 0..MAX_ASSEMBLIES as u8 {
        assembler.ingest(live(ALICE), piece(n, 0, 2));
    }
    let too_big = payload_limits::max_frame_bytes(MessageType::Message as u8) + 1;
    let oversized = Fragment { data: vec![1; too_big], ..piece(0xEE, 0, 2) };
    assert!(assembler.ingest(live(ALICE), oversized).is_none());
    assert_eq!(assembler.assemblies.len(), MAX_ASSEMBLIES, "upstream #2044");
    assert!(assembler.assemblies.contains_key(&(ALICE, [0; 8])), "the oldest honest stream stays");
}

#[test]
fn an_oversized_or_mismatched_piece_leaves_the_open_stream() {
    let mut assembler = FragmentAssembler::new();
    assembler.ingest(live(ALICE), piece(1, 0, 3));
    let limit = payload_limits::max_frame_bytes(MessageType::Message as u8);
    let oversized = Fragment { data: vec![1; limit], ..piece(1, 1, 3) };
    assert!(assembler.ingest(live(ALICE), oversized).is_none());
    assert!(assembler.ingest(live(ALICE), piece(1, 1, 4)).is_none(), "other total");
    let other_type = Fragment { original_type: MessageType::Announce as u8, ..piece(1, 1, 3) };
    assert!(assembler.ingest(live(ALICE), other_type).is_none());
    let directed = FragmentEnvelope { broadcast: false, ..live(ALICE) };
    assert!(assembler.ingest(directed, piece(1, 1, 3)).is_none(), "other addressing");
    let open = &assembler.assemblies[&(ALICE, [1; 8])];
    assert_eq!((open.chunks.len(), open.bytes), (1, 8));
    assert_eq!(assembler.buffered_bytes, 8);
}

#[test]
fn malformed_pieces_are_not_stored() {
    let mut assembler = FragmentAssembler::new();
    let empty = Fragment { data: Vec::new(), ..piece(1, 0, 2) };
    let nested = Fragment { original_type: MessageType::Fragment as u8, ..piece(2, 0, 2) };
    let huge = piece(3, 0, MAX_RECEIVED_FRAGMENTS as u16 + 1);
    let past_end = piece(4, 2, 2);
    for bad in [empty, nested, huge, past_end] {
        assert!(assembler.ingest(live(ALICE), bad).is_none());
    }
    assert!(assembler.assemblies.is_empty());
}

#[test]
fn open_streams_share_one_byte_budget() {
    let mut assembler = FragmentAssembler::new();
    let mib = 1024 * 1024;
    let file_piece =
        |id: u8| Fragment { original_type: MessageType::FileTransfer as u8, data: vec![id; mib], ..piece(id, 0, 2) };
    for id in 0..17 {
        assembler.ingest(live(ALICE), file_piece(id));
    }
    assert_eq!(assembler.buffered_bytes, 16 * mib);
    assert!(!assembler.assemblies.contains_key(&(ALICE, [0; 8])), "the oldest stream made room");
    assembler.gc(Duration::ZERO);
    assert_eq!((assembler.assemblies.len(), assembler.buffered_bytes), (0, 0));
}

#[test]
fn a_single_piece_never_evicts_an_open_stream() {
    let mut assembler = FragmentAssembler::new();
    for n in 0..MAX_ASSEMBLIES as u8 {
        assembler.ingest(live(ALICE), piece(n, 0, 2));
    }
    let whole = message("short");
    let single = Fragment { data: whole.encode(false).unwrap(), ..piece(0xEE, 0, 1) };
    assert_eq!(assembler.ingest(live(BOB), single), Some(whole));
    assert_eq!(assembler.assemblies.len(), MAX_ASSEMBLIES);
}

#[test]
fn a_stream_is_a_replay_only_when_every_piece_was() {
    let packet = message("replayed through gossip sync, long enough to need several fragments");
    let mut assembler = FragmentAssembler::new();
    let all = pieces_of(&packet).into_iter().filter_map(|p| assembler.ingest(replayed(ALICE), p)).next();
    assert!(all.unwrap().is_rsr);

    let mut mixed = pieces_of(&packet);
    let last = mixed.pop().unwrap();
    for p in mixed {
        assembler.ingest(replayed(ALICE), p);
    }
    assert!(!assembler.ingest(live(ALICE), last).unwrap().is_rsr, "one live piece makes it live");
}

#[test]
fn a_replayed_repeat_of_the_same_bytes_marks_the_piece_replayed() {
    let packet = message("first piece arrives live, then again through gossip sync");
    let mut pieces = pieces_of(&packet);
    let mut assembler = FragmentAssembler::new();
    assembler.ingest(live(ALICE), pieces[0].clone());
    assembler.ingest(replayed(ALICE), pieces[0].clone());
    let last = pieces.pop().unwrap();
    for p in pieces.into_iter().skip(1) {
        assembler.ingest(replayed(ALICE), p);
    }
    assert!(assembler.ingest(replayed(ALICE), last).unwrap().is_rsr);
}

/// iOS `BLEFragmentHandler`: the flag is not signed, so a stream not
/// replayed piece by piece may not carry an inner packet that claims it.
#[test]
fn an_inner_sync_flag_without_every_piece_replayed_drops_the_packet() {
    let mut inner = message("an inner packet that claims to be a sync reply");
    inner.is_rsr = true;
    for replayed_pieces in [0, 1] {
        let mut assembler = FragmentAssembler::new();
        let pieces = pieces_of(&inner);
        let count = pieces.len();
        let done: Vec<Packet> = pieces
            .into_iter()
            .enumerate()
            .filter_map(|(i, p)| assembler.ingest(if i < replayed_pieces { replayed(ALICE) } else { live(ALICE) }, p))
            .collect();
        assert!(done.is_empty(), "{replayed_pieces} of {count} pieces replayed");
    }
    let mut assembler = FragmentAssembler::new();
    let whole: Vec<Packet> =
        pieces_of(&inner).into_iter().filter_map(|p| assembler.ingest(replayed(ALICE), p)).collect();
    assert!(whole.len() == 1 && whole[0].is_rsr, "every piece replayed");
}

#[test]
fn a_reassembled_packet_of_another_type_than_its_pieces_claimed_is_dropped() {
    let inner = message("a message whose pieces say they carry something else");
    let relabel = |claimed: u8| -> Vec<Packet> {
        let mut assembler = FragmentAssembler::new();
        pieces_of(&inner)
            .into_iter()
            .filter_map(|p| assembler.ingest(live(ALICE), Fragment { original_type: claimed, ..p }))
            .collect()
    };
    assert!(relabel(MessageType::NoiseEncrypted as u8).is_empty(), "claimed a private message");
    assert_eq!(relabel(MessageType::Message as u8).len(), 1, "claimed what it is");
}

#[test]
fn split_refuses_more_pieces_than_a_receiver_accepts_and_keeps_rsr() {
    // Too varied to compress, so the frame stays over 10,000 bytes.
    let varied = (0..=MAX_RECEIVED_FRAGMENTS).map(|i| (i % 251) as u8).collect();
    let big = Packet::new(MessageType::FileTransfer as u8, ALICE, varied);
    assert!(split_packet(&big, Some(1)).is_none());
    let mut replay = message("a replay that needs to be cut into pieces for the link");
    replay.is_rsr = true;
    assert!(split_packet(&replay, Some(32)).unwrap().iter().all(|p| p.is_rsr));
}

#[test]
fn a_fragment_is_at_least_its_13_byte_prefix() {
    let bare = Fragment { data: Vec::new(), ..piece(1, 2, 3) };
    let bytes = bare.encode();
    assert_eq!(bytes.len(), 13);
    assert_eq!(Fragment::decode(&bytes), Some(bare));
    assert!(Fragment::decode(&bytes[..12]).is_none());
}

#[test]
fn link_chunks_leave_room_for_the_frame_overhead() {
    // 14 header + 8 sender + 8 recipient + 13 fragment prefix.
    assert_eq!(chunk_for_link(Some(43 + 200), 1_000, MAX_FRAGMENTS), 200);
}

#[test]
fn split_allows_exactly_the_most_pieces_a_receiver_accepts() {
    // 22 bytes of v1 header and sender, the rest too varied to compress.
    let varied = (0..MAX_RECEIVED_FRAGMENTS - 22).map(|i| (i % 251) as u8).collect();
    let packet = Packet::new(MessageType::FileTransfer as u8, ALICE, varied);
    assert_eq!(packet.encode(false).unwrap().len(), MAX_RECEIVED_FRAGMENTS);
    assert_eq!(split_packet(&packet, Some(1)).unwrap().len(), MAX_RECEIVED_FRAGMENTS);
}

#[test]
fn a_stream_of_the_most_pieces_is_held() {
    let mut assembler = FragmentAssembler::new();
    assembler.ingest(live(ALICE), piece(1, 0, MAX_RECEIVED_FRAGMENTS as u16));
    assert_eq!(assembler.assemblies.len(), 1);
}

#[test]
fn a_piece_exactly_at_the_type_limit_is_held() {
    let ping = MessageType::Ping as u8;
    let limit = payload_limits::max_frame_bytes(ping);
    let mut assembler = FragmentAssembler::new();
    assembler.ingest(live(ALICE), Fragment { original_type: ping, data: vec![0; limit], ..piece(1, 0, 2) });
    assert_eq!(assembler.buffered_bytes, limit);
}

#[test]
fn buffered_bytes_are_what_open_streams_hold() {
    let mut assembler = FragmentAssembler::new();
    assembler.ingest(live(ALICE), piece(1, 0, 3));
    assembler.ingest(live(ALICE), Fragment { data: vec![1; 5], ..piece(1, 1, 3) });
    assert_eq!(assembler.buffered_bytes, 8 + 5);
}

#[test]
fn only_a_replay_of_the_same_bytes_marks_a_held_piece_replayed() {
    let pieces = pieces_of(&message("first piece live, then a live repeat and a replay of other bytes"));
    let mut assembler = FragmentAssembler::new();
    assembler.ingest(live(ALICE), pieces[0].clone());
    assembler.ingest(live(ALICE), pieces[0].clone());
    assembler.ingest(replayed(ALICE), Fragment { data: vec![0xEE; 4], ..pieces[0].clone() });
    let done = pieces[1..].iter().filter_map(|p| assembler.ingest(replayed(ALICE), p.clone())).next();
    assert!(!done.unwrap().is_rsr);
}

#[test]
fn gc_keeps_streams_younger_than_max_age() {
    let mut assembler = FragmentAssembler::new();
    assembler.ingest(live(ALICE), piece(1, 0, 2));
    assembler.gc(Duration::from_secs(3_600));
    assert_eq!(assembler.assemblies.len(), 1);
    assembler.gc(Duration::ZERO);
    assert!(assembler.assemblies.is_empty());
    assert_eq!(assembler.buffered_bytes, 0);
}

#[test]
fn a_sender_id_is_its_own_fragment_id() {
    assert_eq!(sender_as_fragment_id(ALICE), ALICE);
}

/// Issue #12: six 1,000-byte pieces against the Ping limit (6,492),
/// then the first again. Counting the repeat before seeing it is one would
/// read 7,000 bytes and drop the stream; it must stay up for repair.
#[test]
fn a_repeated_piece_near_the_type_limit_keeps_its_stream_in_repair() {
    let ping = MessageType::Ping as u8;
    let limit = payload_limits::max_frame_bytes(ping);
    assert!((6_000..7_000).contains(&limit), "the case needs six pieces to fit and seven not to");
    let stream = |repeat: bool| {
        let mut assembler = FragmentAssembler::new();
        let at = |index: u16| Fragment { id: [4; 8], index, total: 7, original_type: ping, data: vec![1; 1_000] };
        for index in 0..6 {
            assert!(assembler.ingest(live(ALICE), at(index)).is_none());
        }
        let before = assembler.assemblies[&(ALICE, [4; 8])].last_new;
        if repeat {
            assert!(assembler.ingest(live(ALICE), at(0)).is_none());
        }
        let open = &assembler.assemblies[&(ALICE, [4; 8])];
        assert_eq!((open.bytes, open.chunks.len(), open.last_new), (6_000, 6, before));
        assert_eq!(assembler.buffered_bytes, 6_000);
        let second = Duration::from_secs(1);
        assembler.stalled_broadcast(second, second, before + 2 * second)
    };
    assert_eq!(stream(false), [[4; 8]]);
    assert_eq!(stream(true), [[4; 8]], "a repeat leaves the stream as it was");
}
