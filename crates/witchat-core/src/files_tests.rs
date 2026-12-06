use super::*;
use witchat_crypto::Identity;

fn gif() -> FilePacket {
    FilePacket {
        name: Some("cat.gif".into()),
        mime: Some("image/gif".into()),
        content: b"GIF89a-not-really-a-cat".to_vec(),
    }
}

fn jpeg(name: &str) -> FilePacket {
    let mut content = vec![0xFF, 0xD8, 0xFF];
    content.extend((0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8));
    FilePacket { name: Some(name.into()), mime: Some("image/jpeg".into()), content }
}

fn file_events(ingest: &Ingest) -> Vec<IncomingFile> {
    ingest
        .events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::FileReceived(f) => Some(f.clone()),
            _ => None,
        })
        .collect()
}

/// High-entropy content, so the packet encoder keeps it uncompressed and
/// wire lengths are exact.
fn noisy(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect()
}

fn noisy_jpeg(len: usize) -> FilePacket {
    let mut content = vec![0xFF, 0xD8, 0xFF];
    content.extend(noisy(len));
    FilePacket { name: Some("big.jpg".into()), mime: Some("image/jpeg".into()), content }
}

/// Content size whose produced packet lands exactly at `target` wire bytes:
/// the envelope and the payload TLVs stay fixed, so the offset measured on a
/// one-byte probe holds for every size.
fn content_for_wire(target: usize, mut probe: impl FnMut(&FilePacket) -> Option<Packet>) -> usize {
    let small = noisy_jpeg(1);
    let packet = probe(&small).expect("probe encodes");
    let envelope = packet.encode(false).unwrap().len() - small.encode().unwrap().len();
    let payload_tlvs = small.encode().unwrap().len() - 1;
    target - envelope - payload_tlvs
}

/// Two routers with a secured Noise session and exchanged peer state.
fn secured() -> (MeshRouter, MeshRouter) {
    let mut a = MeshRouter::new(Identity::generate("alice"));
    let mut b = MeshRouter::new(Identity::generate("bob"));
    a.ingest_packet(b.build_announce().unwrap());
    b.ingest_packet(a.build_announce().unwrap());
    let mut wire = vec![a.begin_handshake(b.local_peer_id()).unwrap()];
    let mut to_b = true;
    for _ in 0..8 {
        let next: Vec<Packet> = wire
            .drain(..)
            .flat_map(|p| {
                let ingest = if to_b { b.ingest_packet(p) } else { a.ingest_packet(p) };
                ingest.outbox
            })
            .collect();
        if next.is_empty() {
            break;
        }
        wire = next;
        to_b = !to_b;
    }
    assert!(a.sessions.is_ready(&b.local_peer_id()) && b.sessions.is_ready(&a.local_peer_id()));
    (a, b)
}

#[test]
fn signed_broadcast_file_arrives_and_relays() {
    let a = MeshRouter::new(Identity::generate("alice"));
    let mut b = MeshRouter::new(Identity::generate("bob"));
    b.ingest_packet(a.build_announce().unwrap());
    let ingest = b.ingest_packet(a.build_public_file(&gif()).unwrap());
    let file = file_events(&ingest).pop().expect("file event");
    assert_eq!((file.from.as_str(), file.ext, file.is_private), ("alice", "gif", false));
    assert!(ingest.relay.is_some());
}

#[test]
fn forged_or_unknown_sender_file_is_dropped_and_not_relayed() {
    let a = MeshRouter::new(Identity::generate("alice"));
    let mut b = MeshRouter::new(Identity::generate("bob"));
    let unknown = b.ingest_packet(a.build_public_file(&gif()).unwrap());
    assert!(unknown.events.is_empty() && unknown.relay.is_none(), "no announce = no key to check");

    b.ingest_packet(a.build_announce().unwrap());
    let mut forged = a.build_public_file(&gif()).unwrap();
    *forged.payload.last_mut().unwrap() ^= 1;
    let ingest = b.ingest_packet(forged);
    assert!(ingest.events.is_empty() && ingest.relay.is_none());
}

#[test]
fn large_file_fragments_and_reassembles() {
    let a = MeshRouter::new(Identity::generate("alice"));
    let mut b = MeshRouter::new(Identity::generate("bob"));
    b.ingest_packet(a.build_announce().unwrap());
    let file = jpeg("photo.jpg");
    let packet = a.build_public_file(&file).unwrap();
    let frames = a.outbound_frames(&packet);
    assert!(frames.len() > 10);
    let got = frames
        .iter()
        .flat_map(|f| b.ingest(f).events)
        .any(|e| matches!(e, MeshEvent::FileReceived(f) if f.content.len() == file.content.len()));
    assert!(got);
}

#[test]
fn encrypted_private_file_over_64k_is_delivered_and_acked_once() {
    let (mut a, mut b) = secured();
    let bob = b.local_peer_id();
    assert!(a.supports_private_media(&bob), "peer state carries bit 8");
    let file = jpeg("img_20000101_000000_AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE.jpg");
    let sent = a.build_private_file(&bob, &file, false).unwrap();
    assert!(sent.encrypted && sent.packet.payload.len() > 65_535);
    let id = sent.message_id.clone().expect("img_ + UUID name is eligible");

    let mut got = Vec::new();
    let mut acks = Vec::new();
    for frame in a.outbound_frames(&sent.packet) {
        let ingest = b.ingest(&frame);
        got.extend(file_events(&ingest));
        acks.extend(ingest.outbox);
    }
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].message_id.as_deref(), Some(id.as_str()));
    assert!(got[0].is_private);
    let delivered = acks
        .into_iter()
        .flat_map(|p| a.ingest_packet(p).events)
        .any(|e| matches!(e, MeshEvent::Delivered(_, ref m) if *m == id));
    assert!(delivered, "sender sees the stable id acknowledged");
}

#[test]
fn unacked_private_media_is_resent_when_the_peer_reconnects() {
    let (mut a, mut b) = secured();
    let (alice, bob) = (a.local_peer_id(), b.local_peer_id());
    assert!(a.dm.receipts_capable.contains(&bob.hex), "peer state carries bit 9");
    let file = jpeg("img_20000101_000000_AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE.jpg");
    let id = a.build_private_file(&bob, &file, false).unwrap().message_id.unwrap();
    // The first copy is lost on the air. A repeated proof on the same
    // session does not resend: that copy may still be arriving.
    assert!(a.ingest_packet(b.build_peer_state(&alice).unwrap()).outbox.is_empty());

    a.dm.session_of.insert(bob.hex.clone(), 99);
    let resend = a.ingest_packet(b.build_peer_state(&alice).unwrap()).outbox;
    assert_eq!(resend.len(), 1, "new session: resend");
    let mut acks = Vec::new();
    for frame in a.outbound_frames(&resend[0]) {
        let ingest = b.ingest(&frame);
        assert!(file_events(&ingest).iter().all(|f| f.message_id.as_deref() == Some(id.as_str())));
        acks.extend(ingest.outbox);
    }
    acks.into_iter().for_each(|p| drop(a.ingest_packet(p)));
    assert!(!a.dm.media_retry.acked(&id), "the ack cleared the retry record");

    let mut restarted = MeshRouter::new(Identity::generate("bob"));
    restarted.restore_media_receipts([id.clone()]);
    assert!(!restarted.dm.first_receipt_of(&id), "ledger survives a restart");
}

#[test]
fn peer_state_is_repeated_once_per_session() {
    let (mut a, mut b) = secured();
    let (alice, bob) = (a.local_peer_id(), b.local_peer_id());
    assert!(a.dm.state_echoed.contains(&bob.hex), "handshake already repeated it");
    let again = a.ingest_packet(b.build_peer_state(&alice).unwrap());
    assert!(again.outbox.is_empty(), "only once per session");

    a.dm.state_echoed.clear();
    let fresh = a.ingest_packet(b.build_peer_state(&alice).unwrap());
    assert_eq!(fresh.outbox.len(), 1, "our state goes out again");
    assert!(a.supports_private_media(&bob));
}

#[test]
fn push_to_talk_reports_start_and_end_once() {
    let (mut a, mut b) = secured();
    let bob = b.local_peer_id();
    let burst = |seq, kind| VoiceBurst { burst_id: [7; 8], seq, kind }.encode();
    let packets = [
        burst(0, BurstKind::Start { codec: witchat_protocol::voice_burst::CODEC_AAC_LC_16K_MONO }),
        burst(1, BurstKind::Frames(vec![vec![1; 130]])),
        burst(2, BurstKind::Frames(vec![vec![2; 130]])),
        burst(3, BurstKind::End { total_data_packets: 2, duration_ms: 128 }),
    ];
    let live: Vec<bool> = packets
        .iter()
        .map(|p| a.encrypt_typed(&bob, NoisePayloadType::VoiceFrame, p).unwrap())
        .flat_map(|p| b.ingest_packet(p).events)
        .filter_map(|e| match e {
            MeshEvent::VoiceLive { burst, live, .. } => Some((burst, live)),
            _ => None,
        })
        .map(|(burst, live)| {
            assert_eq!(burst, "0707070707070707");
            live
        })
        .collect();
    assert_eq!(live, [true, false]);
}

#[test]
fn public_push_to_talk_needs_a_fresh_signature_and_relays() {
    let a = MeshRouter::new(Identity::generate("alice"));
    let mut b = MeshRouter::new(Identity::generate("bob"));
    b.ingest_packet(a.build_announce().unwrap());
    let frame = |seq, kind, age_ms: u64| {
        let body = VoiceBurst { burst_id: [9; 8], seq, kind }.encode();
        let mut p = Packet::new(MessageType::VoiceFrame as u8, a.identity.sender_id(), body);
        p.ttl = DEFAULT_TTL;
        p.timestamp -= age_ms;
        assert!(witchat_crypto::sign_packet(&mut p, a.identity.signing_key()));
        p
    };
    let start = BurstKind::Start { codec: witchat_protocol::voice_burst::CODEC_AAC_LC_16K_MONO };

    let live = frame(0, start.clone(), 0);
    let mut forged = live.clone();
    forged.signature = None;
    let forged = b.ingest_packet(forged);
    assert!(forged.events.is_empty() && forged.relay.is_none(), "unsigned: dropped, not relayed");
    let stale = b.ingest_packet(frame(0, start.clone(), 60_000));
    assert!(stale.events.is_empty() && stale.relay.is_none(), "stale: dropped");

    let accepted = b.ingest_packet(live.clone());
    assert!(accepted.relay.is_some(), "valid frames flood like fragments");
    assert!(matches!(&accepted.events[..], [MeshEvent::VoiceLive { live: true, public: true, .. }]));
    let repeat = b.ingest_packet(live);
    assert!(repeat.duplicate.is_some() && repeat.relay.is_none() && repeat.events.is_empty());
    let end = b.ingest_packet(frame(1, BurstKind::End { total_data_packets: 0, duration_ms: 0 }, 0));
    assert!(matches!(&end.events[..], [MeshEvent::VoiceLive { live: false, public: true, .. }]));
}

#[test]
fn stale_or_repeated_public_voice_frames_do_not_refresh_liveness() {
    let a = MeshRouter::new(Identity::generate("alice"));
    let mut b = MeshRouter::new(Identity::generate("bob"));
    // Known through a gossip-sync replay: identity learned, not live.
    let announce = a.build_announce().unwrap();
    let ann = witchat_protocol::Announcement::decode(&announce.payload).unwrap();
    let alice = a.local_peer_id();
    assert!(b.peers.learn_announce(alice.clone(), ann, true));
    assert!(!b.peers.get(&alice).unwrap().connected, "a replayed announce is not liveness");

    let frame = |seq, age_ms: u64| {
        let body = VoiceBurst {
            burst_id: [9; 8],
            seq,
            kind: BurstKind::Start { codec: witchat_protocol::voice_burst::CODEC_AAC_LC_16K_MONO },
        }
        .encode();
        let mut p = Packet::new(MessageType::VoiceFrame as u8, a.identity.sender_id(), body);
        p.ttl = DEFAULT_TTL;
        p.timestamp -= age_ms;
        assert!(witchat_crypto::sign_packet(&mut p, a.identity.signing_key()));
        p
    };

    let packet = frame(0, 60_000);
    let stale = b.ingest_packet(packet.clone());
    assert!(stale.events.is_empty() && stale.relay.is_none());
    assert!(stale.duplicate.is_none(), "a stale frame is rejected before dedup evidence");
    assert!(!b.peers.get(&alice).unwrap().connected, "a stale frame is not liveness evidence");
    let repeat = b.ingest_packet(packet);
    assert!(repeat.events.is_empty() && repeat.relay.is_none() && repeat.duplicate.is_none());
    assert!(!b.peers.get(&alice).unwrap().connected, "replayed stale traffic cannot hold a peer online");

    let packet = frame(1, 0);
    let mut repaired = packet.clone();
    repaired.is_rsr = true;
    let replay = b.ingest_packet(repaired);
    assert!(replay.events.is_empty() && replay.relay.is_none() && replay.duplicate.is_none());
    assert!(!b.peers.get(&alice).unwrap().connected);
    let live = b.ingest_packet(packet.clone());
    assert!(live.relay.is_some(), "an admitted frame still relays");
    assert!(b.peers.get(&alice).unwrap().connected, "an admitted frame is liveness evidence");

    // The link drops; the same still-fresh frame arrives again.
    b.peers.mark_disconnected(&alice);
    let repeat = b.ingest_packet(packet);
    assert!(repeat.duplicate.is_some(), "the repeat is duplicate evidence");
    assert!(repeat.events.is_empty() && repeat.relay.is_none());
    assert!(!b.peers.get(&alice).unwrap().connected, "a duplicate frame is not liveness evidence");
}

#[test]
fn a_malformed_public_voice_body_is_not_liveness_or_relay_evidence() {
    let a = MeshRouter::new(Identity::generate("alice"));
    let mut b = MeshRouter::new(Identity::generate("bob"));
    let alice = a.local_peer_id();
    // Known through a gossip-sync replay: identity learned, not live.
    let announce = a.build_announce().unwrap();
    let ann = witchat_protocol::Announcement::decode(&announce.payload).unwrap();
    assert!(b.peers.learn_announce(alice.clone(), ann, true));
    assert!(!b.peers.get(&alice).unwrap().connected, "a replayed announce is not liveness");
    let frame = |body: Vec<u8>| {
        let mut p = Packet::new(MessageType::VoiceFrame as u8, a.identity.sender_id(), body);
        p.ttl = DEFAULT_TTL;
        assert!(witchat_crypto::sign_packet(&mut p, a.identity.signing_key()));
        p
    };
    // A fresh, signed, broadcast frame whose body is not a VoiceBurst.
    let bad_packet = frame(vec![0xFF; 12]);
    let malformed = b.ingest_packet(bad_packet.clone());
    let repeated = b.ingest_packet(bad_packet);
    assert!(repeated.duplicate.is_none(), "a malformed body does not claim a dedup entry");
    assert!(malformed.events.is_empty(), "no VoiceLive event for a malformed body");
    assert!(malformed.relay.is_none(), "a malformed body is not a relay candidate");
    assert!(!b.peers.get(&alice).unwrap().connected, "a malformed body is not liveness evidence");
    assert_eq!(b.dm.live_bursts.len(), 0);
    // A well-formed body on the same path still relays and reports liveness.
    let good = VoiceBurst {
        burst_id: [3; 8],
        seq: 0,
        kind: BurstKind::Start { codec: witchat_protocol::voice_burst::CODEC_AAC_LC_16K_MONO },
    }
    .encode();
    let admitted = b.ingest_packet(frame(good));
    assert!(admitted.relay.is_some());
    assert!(b.peers.get(&alice).unwrap().connected, "an admitted frame is liveness evidence");
}

#[test]
fn visible_fallback_needs_consent() {
    let mut a = MeshRouter::new(Identity::generate("alice"));
    let b = MeshRouter::new(Identity::generate("bob"));
    let bob = b.local_peer_id();
    assert!(a.build_private_file(&bob, &gif(), false).is_err());
    let sent = a.build_private_file(&bob, &gif(), true).unwrap();
    assert!(!sent.encrypted && sent.packet.recipient_id.is_some() && sent.packet.signature.is_some());
}

#[test]
fn a_public_file_above_the_fragment_budget_is_refused_at_the_boundary() {
    let a = MeshRouter::new(Identity::generate("alice"));
    let largest = witchat_protocol::fragment::max_split_wire_bytes();
    let content = content_for_wire(largest, |f| a.build_public_file(f));
    let at = a.build_public_file(&noisy_jpeg(content)).expect("largest representable file is accepted");
    assert_eq!(at.encode(false).unwrap().len(), largest);
    assert!(a.build_public_file(&noisy_jpeg(content + 1)).is_none(), "one byte more cannot be split");
}

#[test]
fn a_visible_file_above_the_fragment_budget_is_refused_at_the_boundary() {
    let mut a = MeshRouter::new(Identity::generate("alice"));
    let b = MeshRouter::new(Identity::generate("bob"));
    let bob = b.local_peer_id();
    let probe = |file: &FilePacket| a.build_private_file(&bob, file, true).ok().map(|sent| sent.packet);
    let largest = witchat_protocol::fragment::max_split_wire_bytes();
    let content = content_for_wire(largest, probe);
    let sent = a.build_private_file(&bob, &noisy_jpeg(content), true).expect("largest representable file");
    assert_eq!(sent.packet.encode(false).unwrap().len(), largest);
    let over = a.build_private_file(&bob, &noisy_jpeg(content + 1), true);
    assert_eq!(over.unwrap_err(), "file exceeds the compatible mesh fragment budget");
}

#[test]
fn an_encrypted_file_above_the_fragment_budget_is_refused_at_the_boundary() {
    let (mut a, b) = secured();
    let bob = b.local_peer_id();
    let probe = |file: &FilePacket| a.build_private_file(&bob, file, false).ok().map(|sent| sent.packet);
    let largest = witchat_protocol::fragment::max_split_wire_bytes();
    let content = content_for_wire(largest, probe);
    let sent = a.build_private_file(&bob, &noisy_jpeg(content), false).expect("largest representable file");
    assert!(sent.encrypted && sent.packet.encode(false).unwrap().len() == largest);
    let over = a.build_private_file(&bob, &noisy_jpeg(content + 1), false);
    assert_eq!(over.unwrap_err(), "file exceeds the compatible mesh fragment budget");
}

/// The carried send nonce of the first private file after an optional
/// oversized refusal, and whether that file decrypts on the peer.
fn next_nonce_after(oversized: bool) -> ([u8; 4], bool) {
    let (mut a, mut b) = secured();
    let bob = b.local_peer_id();
    assert!(a.supports_private_media(&bob));
    let probe = |file: &FilePacket| a.build_private_file(&bob, file, false).ok().map(|sent| sent.packet);
    let content = content_for_wire(witchat_protocol::fragment::max_split_wire_bytes(), probe);
    if oversized {
        let refused = a.build_private_file(&bob, &noisy_jpeg(content + 1), false);
        assert_eq!(refused.unwrap_err(), "file exceeds the compatible mesh fragment budget");
    }
    let next = a.build_private_file(&bob, &noisy_jpeg(3_000), false).expect("the next file goes out");
    let delivered = a
        .outbound_frames(&next.packet)
        .iter()
        .flat_map(|frame| b.ingest(frame).events)
        .any(|e| matches!(e, MeshEvent::FileReceived(_)));
    (next.packet.payload[..4].try_into().expect("nonce prefix"), delivered)
}

#[test]
fn a_refused_private_file_spends_no_session_nonce() {
    let (after_refusal, delivered) = next_nonce_after(true);
    assert!(delivered, "the next private file still decrypts on the peer");
    let (without_refusal, _) = next_nonce_after(false);
    assert_eq!(after_refusal, without_refusal, "the refusal leaves the session counter untouched");
}

#[test]
fn stable_ids_follow_ios_eligibility() {
    let a = PeerId::from_hex("0011223344556677");
    let b = PeerId::from_hex("aabbccddeeff0011");
    let name = "img_20000101_000000_AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE.jpg";
    let id = stable_media_id(&a, &b, Some(name)).unwrap();
    assert!(id.starts_with("media-") && id.len() == 38);
    assert_ne!(Some(id), stable_media_id(&b, &a, Some(name)), "direction matters");
    assert!(stable_media_id(&a, &b, Some("voice_0123456789abcdef.m4a")).is_some());
    assert!(stable_media_id(&a, &b, Some("img_20000101_000000.jpg")).is_none(), "no entropy");
    assert!(stable_media_id(&a, &b, Some("cat.gif")).is_none());
    assert!(stable_media_id(&a, &b, Some("x/img_1_AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE.jpg")).is_none());
}

#[test]
fn the_pre_encryption_envelope_matches_the_encrypted_frame() {
    let (mut a, b) = secured();
    let bob = b.local_peer_id();
    let file = noisy_jpeg(64);
    let body = file.encode().unwrap().len();
    let sent = a.build_private_file(&bob, &file, false).expect("an encrypted private file");
    assert!(sent.encrypted);
    assert_eq!(
        sent.packet.encode(false).unwrap().len() - body,
        ENCRYPTED_PRIVATE_FILE_ENVELOPE,
        "the pre-encryption budget must match the frame the session produces"
    );
}
