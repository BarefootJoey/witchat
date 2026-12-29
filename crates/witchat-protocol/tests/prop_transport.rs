//! Property tests for the transport layer: packets survive encode/decode and
//! a relay's re-encode byte for byte, fragments reassemble in any arrival
//! order, and the notification stream finds every frame however the radio
//! chunks it.

mod common;

use common::{array64, bytes, config};
use proptest::prelude::*;
use witchat_protocol::fragment::FragmentEnvelope;
use witchat_protocol::{split_packet, Fragment, FragmentAssembler, MessageType, NotificationStreamAssembler, Packet};

/// Payloads that compress (repeated runs) as well as ones that do not.
fn payload() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![bytes(0..=1500), (bytes(1..=8), 1usize..400).prop_map(|(unit, times)| unit.repeat(times)),]
}

fn packet() -> impl Strategy<Value = Packet> {
    let types = proptest::sample::select(vec![
        MessageType::Message,
        MessageType::Announce,
        MessageType::NoiseEncrypted,
        MessageType::FileTransfer,
        MessageType::RequestSync,
    ]);
    let route = proptest::option::of(proptest::collection::vec(any::<[u8; 8]>(), 1..=8));
    (
        (1u8..=2, types, any::<[u8; 8]>(), proptest::option::of(any::<[u8; 8]>())),
        (any::<u64>(), payload(), proptest::option::of(array64()), any::<u8>(), route, any::<bool>()),
    )
        .prop_map(|((version, kind, sender, recipient), (timestamp, payload, signature, ttl, route, is_rsr))| {
            let mut p = Packet::new(kind as u8, sender, payload);
            p.version = version;
            p.recipient_id = recipient;
            p.timestamp = timestamp;
            p.signature = signature;
            p.ttl = ttl;
            // v1 has no route field.
            p.route = route.filter(|_| version == 2);
            p.is_rsr = is_rsr;
            p
        })
}

proptest! {
    #![proptest_config(config())]

    /// Padded or not, a packet decodes to itself, and re-encoding what was
    /// received gives the sender's exact bytes (signatures cover them).
    #[test]
    fn packet_roundtrips_and_relays_byte_for_byte(p in packet(), padded in any::<bool>()) {
        let wire = p.encode(padded).unwrap();
        let received = Packet::decode(&wire).unwrap();
        prop_assert_eq!(&received, &p);
        prop_assert_eq!(received.encode(padded).unwrap(), wire);
    }

    /// Split at any chunk size and delivered in any order, the fragments
    /// rebuild the original packet once, on the last piece.
    #[test]
    fn fragments_reassemble_in_any_order(
        p in packet(),
        pieces_wanted in 2usize..40,
        order in any::<u64>(),
    ) {
        // Every encoded packet is over 16 bytes, so this always splits.
        let chunk = p.encode(false).unwrap().len().div_ceil(pieces_wanted).max(16);
        let mut pieces = split_packet(&p, Some(chunk)).unwrap();
        prop_assert!(pieces.len() > 1);
        // Deterministic shuffle from the generated seed.
        let mut seed = order;
        for i in (1..pieces.len()).rev() {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            pieces.swap(i, (seed >> 33) as usize % (i + 1));
        }
        let mut assembler = FragmentAssembler::new();
        let last = pieces.len() - 1;
        for (n, outer) in pieces.iter().enumerate() {
            let envelope = FragmentEnvelope { sender: outer.sender_id, broadcast: outer.recipient_id.is_none(), rsr: outer.is_rsr };
            let fragment = Fragment::decode(&outer.payload).unwrap();
            let rebuilt = assembler.ingest(envelope, fragment);
            if n < last {
                prop_assert!(rebuilt.is_none(), "rebuilt before the last piece");
            } else {
                prop_assert_eq!(rebuilt.as_ref(), Some(&p));
            }
        }
    }

    /// Back-to-back padded frames, cut into notifications anywhere, come out
    /// as the same frames in order. Padding split across notifications is
    /// discarded a byte at a time (as iOS), so dropped bytes are only ever
    /// padding: never a frame's.
    #[test]
    fn notification_stream_finds_every_frame(
        packets in proptest::collection::vec(packet(), 1..6),
        cuts in proptest::collection::vec(1usize..300, 0..40),
    ) {
        let frames: Vec<Vec<u8>> = packets.iter().map(|p| p.encode(true).unwrap()).collect();
        let stream = frames.concat();
        let mut assembler = NotificationStreamAssembler::new();
        let mut out = Vec::new();
        let mut dropped = 0;
        let mut rest = &stream[..];
        for cut in cuts.into_iter().chain(std::iter::once(usize::MAX)) {
            let (chunk, tail) = rest.split_at(cut.min(rest.len()));
            rest = tail;
            let result = assembler.append(chunk);
            prop_assert!(!result.reset, "reset on a clean stream");
            dropped += result.dropped_prefixes.len();
            out.extend(result.frames);
        }
        prop_assert_eq!(out.len(), packets.len());
        let decoded: Vec<Packet> = out.iter().filter_map(|f| Packet::decode(f)).collect();
        prop_assert_eq!(decoded, packets);
        // A padding tail may still sit in the buffer, awaiting more bytes.
        prop_assert!(out.iter().map(Vec::len).sum::<usize>() + dropped <= stream.len());
    }
}
