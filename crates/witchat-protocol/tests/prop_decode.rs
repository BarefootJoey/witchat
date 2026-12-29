//! Property tests over untrusted bytes: every decoder returns instead of
//! panicking, and whatever it accepts re-encodes to bytes that decode to the
//! same value (so a relay or re-sign never changes what a peer reads).

mod common;

use proptest::prelude::*;
use std::fmt::Debug;
use witchat_protocol::group::{self, GroupInner, GroupKeySyncRequest, GroupMessageEnvelope, GroupStatePayload};
use witchat_protocol::{
    capabilities::PeerCapabilities, compression, gcs, padding, verify, vouch, Announcement, AuthenticatedPeerState,
    BoardWire, ChatMessage, CourierEnvelope, FilePacket, Fragment, NostrCarrier, NotificationStreamAssembler, Packet,
    PrekeyBundle, PrivateMessage, RequestSync, VerificationQr, VoiceBurst, VouchAttestation,
};

/// Random bytes, biased short: most decoders refuse within the first fields.
fn bytes() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        4 => proptest::collection::vec(any::<u8>(), 0..64),
        1 => proptest::collection::vec(any::<u8>(), 0..2048),
    ]
}

/// TLV-shaped bytes: `[tag][len][value]` runs with small tags, so the TLV
/// decoders get past their framing and into the field checks.
fn tlv_bytes(len_width: usize) -> impl Strategy<Value = Vec<u8>> {
    let entry = (0u8..16, proptest::collection::vec(any::<u8>(), 0..80), any::<bool>());
    proptest::collection::vec(entry, 0..10).prop_map(move |entries| {
        let mut out = Vec::new();
        for (tag, value, honest_len) in entries {
            out.push(tag);
            let len = if honest_len { value.len() } else { value.len().wrapping_mul(7) };
            out.extend_from_slice(&len.to_be_bytes()[std::mem::size_of::<usize>() - len_width..]);
            out.extend_from_slice(&value);
        }
        out
    })
}

/// Decode, and if accepted, encode and decode again: the value must not move.
fn assert_fixpoint<T: PartialEq + Debug>(
    data: &[u8],
    decode: impl Fn(&[u8]) -> Option<T>,
    encode: impl Fn(&T) -> Option<Vec<u8>>,
) -> Result<(), TestCaseError> {
    let Some(value) = decode(data) else { return Ok(()) };
    let Some(wire) = encode(&value) else { return Ok(()) };
    prop_assert_eq!(decode(&wire), Some(value));
    Ok(())
}

/// For a lossy decoder (invalid UTF-8 read as U+FFFD, which can push a field
/// past its length prefix): one re-encode settles, and from there the wire
/// bytes no longer change.
fn assert_settles<T: PartialEq + Debug>(
    data: &[u8],
    decode: impl Fn(&[u8]) -> Option<T>,
    encode: impl Fn(&T) -> Vec<u8>,
) -> Result<(), TestCaseError> {
    let Some(value) = decode(data) else { return Ok(()) };
    let first = encode(&value);
    let settled = decode(&first);
    prop_assert!(settled.is_some(), "own encoding refused");
    prop_assert_eq!(settled.as_ref().map(&encode), Some(first));
    Ok(())
}

fn all_fixpoints(data: &[u8]) -> Result<(), TestCaseError> {
    assert_fixpoint(data, Packet::decode, |p| p.encode(false))?;
    assert_fixpoint(data, Announcement::decode, Announcement::encode)?;
    assert_settles(data, ChatMessage::decode, ChatMessage::encode)?;
    assert_fixpoint(data, PrivateMessage::decode, PrivateMessage::encode)?;
    assert_fixpoint(data, CourierEnvelope::decode, CourierEnvelope::encode)?;
    assert_fixpoint(data, FilePacket::decode, FilePacket::encode)?;
    assert_fixpoint(data, RequestSync::decode, |r| Some(r.encode()))?;
    assert_fixpoint(data, Fragment::decode, |f| Some(f.encode()))?;
    assert_fixpoint(data, VouchAttestation::decode, |v| Some(v.encode()))?;
    assert_fixpoint(data, |d| Some(vouch::decode_batch(d)).filter(|b| !b.is_empty()), |b| vouch::encode_batch(b))?;
    assert_fixpoint(data, NostrCarrier::decode, |c| Some(c.encode()))?;
    assert_fixpoint(data, AuthenticatedPeerState::decode, |s| Some(s.encode()))?;
    assert_fixpoint(data, VoiceBurst::decode, |b| Some(b.encode()))?;
    assert_fixpoint(data, BoardWire::decode, |w| Some(w.encode()))?;
    assert_fixpoint(data, PrekeyBundle::decode, PrekeyBundle::encode)?;
    assert_fixpoint(data, |d| Some(PeerCapabilities::decode(d)), |c| Some(c.encode()))?;
    assert_fixpoint(data, GroupMessageEnvelope::decode, GroupMessageEnvelope::encode)?;
    assert_fixpoint(data, GroupInner::decode, GroupInner::encode)?;
    assert_fixpoint(data, GroupStatePayload::decode, GroupStatePayload::encode)?;
    assert_fixpoint(data, GroupKeySyncRequest::decode, |r| Some(r.encode()))?;
    assert_fixpoint(data, group::decode_roster, |m| group::encode_roster(m))?;
    Ok(())
}

/// Decoders with no encoder here: they only have to return.
fn other_decoders(data: &[u8]) {
    let _ = verify::parse_challenge(data);
    let _ = verify::parse_response(data);
    let _ = compression::decompress(data, data.len().saturating_mul(4), 0x02);
    let _ = compression::decompress(data, data.len().saturating_mul(4), 0x22);
    let _ = padding::unpad(data);
    let _ = witchat_protocol::board::urgent_flag(data);
    let _ = GroupKeySyncRequest::is_request(data);
    if let Some((&p, rest)) = data.split_first() {
        let _ = gcs::decode_sorted(p, u32::from(p).wrapping_mul(97), rest);
    }
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = VerificationQr::from_url(text);
        let _ = witchat_protocol::hexutil::decode(text);
    }
}

proptest! {
    #![proptest_config(common::config())]

    #[test]
    fn random_bytes_decode_without_panic_and_reencode_stably(data in bytes()) {
        other_decoders(&data);
        all_fixpoints(&data)?;
    }

    #[test]
    fn tlv_shaped_bytes_decode_without_panic_and_reencode_stably(
        one in tlv_bytes(1),
        two in tlv_bytes(2),
        four in tlv_bytes(4),
    ) {
        for data in [one, two, four] {
            other_decoders(&data);
            all_fixpoints(&data)?;
        }
    }

    /// Chunked any way, the notification assembler only ever hands out
    /// frames it found in the stream, and never more bytes than it was given.
    #[test]
    fn notification_stream_never_invents_bytes(
        stream in bytes(),
        cuts in proptest::collection::vec(1usize..64, 0..16),
    ) {
        let mut assembler = NotificationStreamAssembler::new();
        let mut rest = &stream[..];
        let mut emitted = 0;
        for cut in cuts.into_iter().chain(std::iter::once(usize::MAX)) {
            let (chunk, tail) = rest.split_at(cut.min(rest.len()));
            rest = tail;
            let result = assembler.append(chunk);
            emitted += result.frames.iter().map(Vec::len).sum::<usize>() + result.dropped_prefixes.len();
        }
        prop_assert!(emitted <= stream.len());
    }

    /// A QR timestamp is attacker-chosen: freshness must answer, not overflow.
    #[test]
    fn verification_qr_freshness_never_overflows(ts in any::<i64>(), now in any::<i64>()) {
        let qr = VerificationQr {
            v: 1,
            noise_key_hex: String::new(),
            sign_key_hex: String::new(),
            npub: None,
            nickname: String::new(),
            ts,
            nonce_b64: String::new(),
            sig_hex: String::new(),
        };
        let fresh = qr.is_fresh(now);
        prop_assert_eq!(fresh, (i128::from(now) - i128::from(ts)).abs() <= i128::from(verify::QR_MAX_AGE_SECS));
    }
}
