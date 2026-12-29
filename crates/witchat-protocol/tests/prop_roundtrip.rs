//! Property tests: every payload type round-trips through its own wire form
//! for any value inside the limits its encoder accepts.

mod common;

use common::{array64, bytes, config, nonempty_text, text};
use proptest::prelude::*;
use witchat_protocol::board::{BoardPost, BoardTombstone, BoardWire, MAX_LIFETIME_MS};
use witchat_protocol::constants::MAX_ANNOUNCE_NEIGHBORS;
use witchat_protocol::group::{
    self, GroupInner, GroupKeySyncRequest, GroupMember, GroupMessageEnvelope, NostrBinding, MAX_NICKNAME_BYTES,
};
use witchat_protocol::nostr_carrier::{MAX_EVENT_JSON_BYTES, MAX_GEOHASH_LEN};
use witchat_protocol::request_sync::MAX_FRAGMENT_IDS;
use witchat_protocol::voice_burst::{CODEC_AAC_LC_16K_MONO, MAX_FRAMES_PER_PACKET};
use witchat_protocol::{
    courier, gcs, vouch, Announcement, AuthenticatedPeerState, BurstKind, CarrierDirection, ChatMessage,
    CourierEnvelope, FilePacket, Fragment, NostrCarrier, PeerCapabilities, Prekey, PrekeyBundle, PrivateMessage,
    RequestSync, VoiceBurst, VouchAttestation,
};

fn caps() -> impl Strategy<Value = PeerCapabilities> {
    any::<u64>().prop_map(|raw| PeerCapabilities { raw })
}

fn announcement() -> impl Strategy<Value = Announcement> {
    let neighbors = proptest::option::of(proptest::collection::vec(any::<[u8; 8]>(), 1..=MAX_ANNOUNCE_NEIGHBORS));
    (
        text(255),
        bytes(0..=255),
        bytes(0..=255),
        neighbors,
        proptest::option::of(caps()),
        proptest::option::of(nonempty_text(12)),
    )
        .prop_map(|(nickname, noise, signing, direct_neighbors, capabilities, bridge_geohash)| Announcement {
            nickname,
            noise_public_key: noise,
            signing_public_key: signing,
            direct_neighbors,
            capabilities,
            bridge_geohash,
        })
}

fn chat_message() -> impl Strategy<Value = ChatMessage> {
    let opt = || proptest::option::of(text(255));
    let mentions = proptest::option::of(proptest::collection::vec(text(255), 1..8));
    (
        (text(255), text(255), text(2000), any::<u64>()),
        (any::<bool>(), any::<bool>(), any::<bool>()),
        (opt(), opt(), opt(), mentions),
    )
        .prop_map(
            |(
                (id, sender, content, timestamp_ms),
                (is_relay, is_private, is_bridged),
                (orig, recip, peer, mentions),
            )| {
                ChatMessage {
                    id,
                    sender,
                    content,
                    timestamp_ms,
                    is_relay,
                    original_sender: orig,
                    is_private,
                    recipient_nickname: recip,
                    sender_peer_id: peer,
                    mentions,
                    is_bridged,
                }
            },
        )
}

fn courier_envelope() -> impl Strategy<Value = CourierEnvelope> {
    (any::<[u8; 16]>(), any::<u64>(), bytes(1..=600), any::<u8>(), proptest::option::of(any::<u32>())).prop_map(
        |(tag, expiry, ciphertext, copies, prekey_id)| CourierEnvelope {
            prekey_id,
            ..CourierEnvelope::new(tag, expiry, ciphertext, copies)
        },
    )
}

fn request_sync() -> impl Strategy<Value = RequestSync> {
    let ids = proptest::option::of(proptest::collection::vec(any::<[u8; 8]>(), 1..=MAX_FRAGMENT_IDS));
    let types = proptest::option::of(1..=u64::MAX);
    (1..=gcs::MAX_P, 1..=u32::MAX, bytes(0..=1024), types, proptest::option::of(any::<u64>()), ids)
        .prop_map(|(p, m, data, types, since, fragment_ids)| RequestSync { p, m, data, types, since, fragment_ids })
}

fn vouch_attestation() -> impl Strategy<Value = VouchAttestation> {
    (any::<[u8; 32]>(), any::<[u8; 32]>(), any::<u64>(), array64()).prop_map(|(fp, key, timestamp_ms, signature)| {
        VouchAttestation { vouchee_fingerprint: fp, vouchee_signing_key: key, timestamp_ms, signature }
    })
}

fn voice_burst() -> impl Strategy<Value = VoiceBurst> {
    let frames = proptest::collection::vec(bytes(1..=200), 1..=MAX_FRAMES_PER_PACKET).prop_map(BurstKind::Frames);
    let kind = prop_oneof![
        Just(BurstKind::Start { codec: CODEC_AAC_LC_16K_MONO }),
        frames,
        (any::<u16>(), any::<u32>())
            .prop_map(|(total_data_packets, duration_ms)| BurstKind::End { total_data_packets, duration_ms }),
        Just(BurstKind::Canceled),
    ];
    (any::<[u8; 8]>(), any::<u16>(), kind).prop_map(|(burst_id, seq, kind)| VoiceBurst { burst_id, seq, kind })
}

fn board_wire() -> impl Strategy<Value = BoardWire> {
    const ALPHABET: &[u8] = b"0123456789bcdefghjkmnpqrstuvwxyz";
    let geohash = proptest::collection::vec(proptest::sample::select(ALPHABET), 0..=12)
        .prop_map(|cells| String::from_utf8(cells).unwrap_or_default());
    let post = (
        (any::<[u8; 16]>(), geohash, nonempty_text(512), any::<[u8; 32]>(), text(64)),
        (0..u64::MAX - MAX_LIFETIME_MS, 1..=MAX_LIFETIME_MS, any::<u8>(), array64()),
    )
        .prop_map(|((post_id, geohash, content, author_key, nickname), (created_at, life, flags, signature))| {
            BoardWire::Post(BoardPost {
                post_id,
                geohash,
                content,
                author_key,
                nickname,
                created_at,
                expires_at: created_at + life,
                flags,
                signature,
            })
        });
    let tombstone = (any::<[u8; 16]>(), any::<[u8; 32]>(), any::<u64>(), array64()).prop_map(
        |(post_id, author_key, deleted_at, signature)| {
            BoardWire::Tombstone(BoardTombstone { post_id, author_key, deleted_at, signature })
        },
    );
    prop_oneof![post, tombstone]
}

fn prekey_bundle() -> impl Strategy<Value = PrekeyBundle> {
    let prekey = (any::<u32>(), any::<[u8; 32]>()).prop_map(|(id, public)| Prekey { id, public });
    (any::<[u8; 32]>(), proptest::collection::vec(prekey, 1..=8), any::<u64>(), array64()).prop_map(
        |(noise_static, prekeys, generated_at, signature)| PrekeyBundle {
            noise_static,
            prekeys,
            generated_at,
            signature,
        },
    )
}

fn group_inner() -> impl Strategy<Value = GroupInner> {
    let binding =
        (any::<[u8; 32]>(), array64(), array64()).prop_map(|(pubkey, ed25519_signature, schnorr_signature)| {
            NostrBinding { pubkey, ed25519_signature, schnorr_signature }
        });
    let crew = proptest::option::of((
        proptest::option::of(any::<[u8; group::CREW_LOCATION_LEN]>()),
        proptest::option::of(any::<[u8; group::CREW_CHECK_IN_LEN]>()),
        array64(),
    ));
    (
        (nonempty_text(255), any::<[u8; 32]>(), text(255), any::<u64>(), text(1000)),
        (array64(), proptest::option::of(array64()), proptest::option::of(binding), crew),
    )
        .prop_map(
            |((message_id, key, nickname, timestamp_ms, content), (signature, signature_v2, binding, crew))| {
                let (crew_location, crew_check_in, crew_signature) = match crew {
                    Some((loc, check, sig)) => (loc, check, Some(sig)),
                    None => (None, None, None),
                };
                GroupInner {
                    message_id,
                    sender_signing_key: key,
                    sender_nickname: nickname,
                    timestamp_ms,
                    content,
                    signature,
                    signature_v2,
                    nostr_binding: binding,
                    crew_location,
                    crew_check_in,
                    crew_signature,
                }
            },
        )
}

fn group_member() -> impl Strategy<Value = GroupMember> {
    (any::<[u8; 32]>(), any::<[u8; 32]>(), text(MAX_NICKNAME_BYTES), proptest::option::of(any::<[u8; 32]>())).prop_map(
        |(fingerprint, signing_key, nickname, nostr_pubkey)| GroupMember {
            fingerprint,
            signing_key,
            nickname,
            nostr_pubkey,
        },
    )
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn announcement_roundtrips(a in announcement()) {
        prop_assert_eq!(Announcement::decode(&a.encode().unwrap()), Some(a));
    }

    #[test]
    fn chat_message_roundtrips(m in chat_message()) {
        prop_assert_eq!(ChatMessage::decode(&m.encode()), Some(m));
    }

    #[test]
    fn private_message_roundtrips(message_id in text(255), content in text(255)) {
        let m = PrivateMessage { message_id, content };
        prop_assert_eq!(PrivateMessage::decode(&m.encode().unwrap()), Some(m));
    }

    #[test]
    fn courier_envelope_roundtrips(e in courier_envelope()) {
        prop_assert!(e.copies <= courier::MAX_COPIES);
        prop_assert_eq!(CourierEnvelope::decode(&e.encode().unwrap()), Some(e));
    }

    #[test]
    fn file_packet_roundtrips(
        name in proptest::option::of(text(300)),
        mime in proptest::option::of(text(100)),
        content in bytes(1..=4096),
    ) {
        let f = FilePacket { name, mime, content };
        prop_assert_eq!(FilePacket::decode(&f.encode().unwrap()), Some(f));
    }

    #[test]
    fn request_sync_roundtrips(r in request_sync()) {
        prop_assert_eq!(RequestSync::decode(&r.encode()), Some(r));
    }

    #[test]
    fn fragment_roundtrips(id in any::<[u8; 8]>(), index in any::<u16>(), total in any::<u16>(), original_type in any::<u8>(), data in bytes(0..=600)) {
        let f = Fragment { id, index, total, original_type, data };
        prop_assert_eq!(Fragment::decode(&f.encode()), Some(f));
    }

    #[test]
    fn vouch_roundtrips_alone_and_in_batches(batch in proptest::collection::vec(vouch_attestation(), 1..=vouch::MAX_BATCH)) {
        prop_assert_eq!(VouchAttestation::decode(&batch[0].encode()), Some(batch[0].clone()));
        prop_assert_eq!(vouch::decode_batch(&vouch::encode_batch(&batch).unwrap()), batch);
    }

    #[test]
    fn nostr_carrier_roundtrips(
        direction in proptest::sample::select(vec![
            CarrierDirection::ToGateway, CarrierDirection::FromGateway,
            CarrierDirection::ToBridge, CarrierDirection::FromBridge,
        ]),
        geohash in nonempty_text(MAX_GEOHASH_LEN),
        json in bytes(1..=MAX_EVENT_JSON_BYTES),
    ) {
        let c = NostrCarrier::new(direction, &geohash, json).unwrap();
        prop_assert_eq!(NostrCarrier::decode(&c.encode()), Some(c));
    }

    #[test]
    fn peer_state_roundtrips(capabilities in caps(), signing_public_key in any::<[u8; 32]>()) {
        let s = AuthenticatedPeerState { capabilities, signing_public_key };
        prop_assert_eq!(AuthenticatedPeerState::decode(&s.encode()), Some(s));
    }

    #[test]
    fn capabilities_roundtrip(c in caps()) {
        prop_assert_eq!(PeerCapabilities::decode(&c.encode()), c);
    }

    #[test]
    fn voice_burst_roundtrips(b in voice_burst()) {
        prop_assert_eq!(VoiceBurst::decode(&b.encode()), Some(b));
    }

    #[test]
    fn board_wire_roundtrips(w in board_wire()) {
        prop_assert_eq!(BoardWire::decode(&w.encode()), Some(w));
    }

    #[test]
    fn prekey_bundle_roundtrips(b in prekey_bundle()) {
        prop_assert_eq!(PrekeyBundle::decode(&b.encode().unwrap()), Some(b));
    }

    #[test]
    fn group_envelope_roundtrips(
        group_id in any::<[u8; 16]>(), epoch in any::<u32>(), nonce in any::<[u8; 12]>(),
        ciphertext in bytes(1..=1000), silent_telemetry in any::<bool>(),
    ) {
        let e = GroupMessageEnvelope { group_id, epoch, nonce, ciphertext, silent_telemetry };
        prop_assert_eq!(GroupMessageEnvelope::decode(&e.encode().unwrap()), Some(e));
    }

    #[test]
    fn group_inner_roundtrips(i in group_inner()) {
        prop_assert_eq!(GroupInner::decode(&i.encode().unwrap()), Some(i));
    }

    #[test]
    fn group_keysync_roundtrips(
        group_id in any::<[u8; 16]>(), current_epoch in any::<u32>(), observed_epoch in any::<u32>(),
        requester in any::<[u8; 32]>(), timestamp_ms in any::<u64>(), signature in array64(),
    ) {
        let r = GroupKeySyncRequest { group_id, current_epoch, observed_epoch, requester, timestamp_ms, signature };
        let wire = r.encode();
        prop_assert!(GroupKeySyncRequest::is_request(&wire));
        prop_assert_eq!(GroupKeySyncRequest::decode(&wire), Some(r));
    }

    /// The roster carries no Nostr keys; the state decoder fills them in.
    #[test]
    fn group_roster_roundtrips(members in proptest::collection::vec(group_member(), 1..=group::MAX_MEMBERS)) {
        let members: Vec<GroupMember> = members.into_iter().map(|m| GroupMember { nostr_pubkey: None, ..m }).collect();
        prop_assert_eq!(group::decode_roster(&group::encode_roster(&members).unwrap()), Some(members));
    }
}
