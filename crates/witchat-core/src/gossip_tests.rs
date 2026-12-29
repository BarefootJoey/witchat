use super::*;
use witchat_crypto::{verify_packet_with, Identity};
use witchat_protocol::packet::now_millis;

fn message(router: &MeshRouter, text: &str, ts: u64) -> Packet {
    packet_with(router, text.as_bytes().to_vec(), ts)
}

fn packet_with(router: &MeshRouter, payload: Vec<u8>, ts: u64) -> Packet {
    let mut packet = Packet::new(MessageType::Message as u8, router.identity.sender_id(), payload);
    packet.timestamp = ts;
    packet.ttl = 7;
    witchat_crypto::sign_packet(&mut packet, router.identity.signing_key());
    packet
}

fn request_from(asker: &mut MeshRouter, to: &MeshRouter) -> Packet {
    asker.build_request_sync(&to.local_peer_id()).unwrap()
}

/// `holder` has heard `asker`'s announce, as over a live link.
fn knows(holder: &mut MeshRouter, asker: &MeshRouter) {
    holder.ingest_packet(asker.build_announce().unwrap());
}

#[test]
fn answers_only_what_the_requester_lacks() {
    // The asker's filter is a 1% Golomb code, so a false positive can hide
    // the one message this test is looking for. Draw again. Any other count
    // is a real failure and is not retried.
    for _ in 0..20 {
        if answers_only_what_the_requester_lacks_once() {
            return;
        }
    }
    panic!("the missing message was filtered out on every try");
}

fn answers_only_what_the_requester_lacks_once() -> bool {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let alice = MeshRouter::new(Identity::generate("alice"));
    let mut asker = MeshRouter::new(Identity::generate("asker"));
    let now = now_millis();
    let shared = message(&alice, "both have this", now - 2_000);
    let missing = message(&alice, "only the holder has this", now - 1_000);
    for p in [&shared, &missing] {
        holder.remember_public(p);
    }
    asker.remember_public(&shared);
    knows(&mut holder, &asker);
    // Hearing the announce already asked once; this test checks the ask-back.
    holder.gossip.asked.clear();

    let ask = request_from(&mut asker, &holder);
    let mut out = Ingest::default();
    holder.handle_request_sync(&asker.local_peer_id(), &ask, &mut out);
    let replies: Vec<&Packet> = out.outbox.iter().filter(|p| p.type_id == MessageType::Message as u8).collect();
    if replies.is_empty() {
        return false;
    }
    assert_eq!(replies.len(), 1);
    let reply = replies[0];
    assert_eq!(reply.payload, missing.payload);
    assert_eq!((reply.ttl, reply.is_rsr, reply.recipient_id), (0, true, None));
    assert!(verify_packet_with(reply, &alice.identity.signing_public()), "replies stay verifiable");
    assert!(out.outbox.iter().any(|p| p.type_id == MessageType::RequestSync as u8), "asks back once");
    true
}

#[test]
fn keeps_the_newest_messages_and_honours_since() {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let alice = MeshRouter::new(Identity::generate("alice"));
    let now = now_millis();
    for i in 0..(MESSAGE_CAP as u64 + 10) {
        holder.remember_public(&message(&alice, &format!("m{i}"), now - 600_000 + i));
    }
    assert_eq!(holder.sync_stats().held_messages, MESSAGE_CAP);
    assert!(holder.gossip.messages.front().is_some_and(|(_, p)| p.payload == b"m10"), "oldest dropped");

    let req = RequestSync { since: Some(now - 600_000 + 200), ..RequestSync::empty_ask() };
    let sent = holder.gossip.answer(&req, now);
    assert_eq!(sent.len(), MESSAGE_CAP + 10 - 200);
    assert!(sent.iter().all(|p| p.timestamp >= now - 600_000 + 200));
}

#[test]
fn public_messages_stay_syncable_for_six_hours() {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let alice = MeshRouter::new(Identity::generate("alice"));
    let now = now_millis();
    let six_hours = 6 * 60 * 60 * 1000;
    holder.remember_public(&message(&alice, "two hours", now - 2 * 60 * 60 * 1000));
    holder.remember_public(&message(&alice, "too old", now - six_hours - 1));
    // Asking prunes. A two-hour message has to survive that, not only the insert.
    let _ = holder.gossip.ask(now);
    assert_eq!(holder.sync_stats().held_messages, 1);
    assert_eq!(holder.gossip.messages.back().map(|(_, p)| p.payload.as_slice()), Some(b"two hours".as_slice()));

    let mut announce = holder.build_announce().unwrap();
    announce.timestamp = now - MAX_AGE_MS - 1;
    holder.gossip.seen(&announce, now);
    assert_eq!(holder.sync_stats().held_announces, 0, "announces stay on the 15 min window");
}

#[test]
fn public_store_holds_a_thousand_messages() {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let alice = MeshRouter::new(Identity::generate("alice"));
    let now = now_millis();
    for i in 0..1001 {
        holder.remember_public(&message(&alice, &format!("n{i}"), now - 2_000 + i));
    }
    assert_eq!(holder.sync_stats().held_messages, 1000);
    assert_eq!(holder.gossip.messages.front().map(|(_, p)| p.payload.as_slice()), Some(b"n1".as_slice()));
}

#[test]
fn public_store_stays_inside_eight_mebibytes() {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let alice = MeshRouter::new(Identity::generate("alice"));
    let now = now_millis();
    let half = 4 * 1024 * 1024 + 1;
    holder.remember_public(&packet_with(&alice, vec![b'a'; half], now - 2));
    holder.remember_public(&packet_with(&alice, vec![b'b'; half], now - 1));
    assert_eq!(holder.sync_stats().held_messages, 1);
    assert_eq!(holder.gossip.messages.back().map(|(_, p)| p.payload[0]), Some(b'b'));

    holder.remember_public(&packet_with(&alice, vec![b'c'; 8 * 1024 * 1024 + 1], now));
    assert_eq!(holder.sync_stats().held_messages, 1, "one packet bigger than the budget is refused");
    assert_eq!(holder.gossip.messages.back().map(|(_, p)| p.payload[0]), Some(b'b'));
}

#[test]
fn restore_keeps_only_fresh_public_messages() {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let alice = MeshRouter::new(Identity::generate("alice"));
    let now = now_millis();
    let mut announce = holder.build_announce().unwrap();
    announce.timestamp = now - 1_000;
    let packets = vec![
        message(&alice, "too old", now - PUBLIC_MESSAGE_MAX_AGE_MS - 1),
        message(&alice, "two hours", now - 2 * 60 * 60 * 1000),
        announce,
        message(&alice, "future", now + MAX_FUTURE_MS + 1_000),
    ];
    holder.gossip.restore_public(packets, now);
    assert_eq!(holder.sync_stats().held_messages, 1);
    assert_eq!(holder.gossip.messages.back().map(|(_, p)| p.payload.as_slice()), Some(b"two hours".as_slice()));
    assert_eq!(holder.sync_stats().held_announces, 0);
}

#[test]
fn drops_stale_and_future_packets() {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let alice = MeshRouter::new(Identity::generate("alice"));
    let now = now_millis();
    holder.remember_public(&message(&alice, "old", now - PUBLIC_MESSAGE_MAX_AGE_MS - 1));
    holder.remember_public(&message(&alice, "future", now + MAX_FUTURE_MS + 1_000));
    holder.remember_public(&message(&alice, "dup", now));
    holder.remember_public(&message(&alice, "dup", now));
    assert_eq!(holder.sync_stats().held_messages, 1);
}

#[test]
fn rate_limits_answers_per_peer() {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let mut asker = MeshRouter::new(Identity::generate("asker"));
    knows(&mut holder, &asker);
    let ask = request_from(&mut asker, &holder);
    for _ in 0..ANSWERS_PER_WINDOW + 3 {
        holder.handle_request_sync(&asker.local_peer_id(), &ask, &mut Ingest::default());
    }
    let stats = holder.sync_stats();
    assert_eq!(stats.answered, ANSWERS_PER_WINDOW as u64);
    assert_eq!(stats.rate_limited, 3);
}

#[test]
fn requests_for_someone_else_are_ignored() {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let other = MeshRouter::new(Identity::generate("other"));
    let mut asker = MeshRouter::new(Identity::generate("asker"));
    let ask = request_from(&mut asker, &other);
    holder.handle_request_sync(&asker.local_peer_id(), &ask, &mut Ingest::default());
    assert_eq!(holder.sync_stats().answered, 0);
}

#[test]
fn only_a_link_local_request_signed_by_its_sender_is_answered() {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let mut asker = MeshRouter::new(Identity::generate("asker"));
    let thief = MeshRouter::new(Identity::generate("thief"));
    let ask = request_from(&mut asker, &holder);
    holder.handle_request_sync(&asker.local_peer_id(), &ask, &mut Ingest::default());
    assert_eq!(holder.sync_stats().answered, 0, "sender not known yet");
    knows(&mut holder, &asker);

    let mut unsigned = ask.clone();
    unsigned.signature = None;
    let mut relayed = ask.clone();
    relayed.ttl = 1;
    witchat_crypto::sign_packet(&mut relayed, asker.identity.signing_key());
    let mut forged = ask.clone();
    witchat_crypto::sign_packet(&mut forged, thief.identity.signing_key());
    for bad in [unsigned, relayed, forged] {
        holder.handle_request_sync(&asker.local_peer_id(), &bad, &mut Ingest::default());
    }
    assert_eq!(holder.sync_stats().answered, 0);

    holder.handle_request_sync(&asker.local_peer_id(), &ask, &mut Ingest::default());
    assert_eq!(holder.sync_stats().answered, 1);
}

/// Incompressible, so the packet really is cut into several fragments.
fn noise(len: usize) -> String {
    let mut x: u32 = 0x9e37_79b9;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            char::from(b'!' + (x % 90) as u8)
        })
        .collect()
}

fn fragments_of(packet: &Packet) -> Vec<Packet> {
    witchat_protocol::split_packet(packet, Some(64)).unwrap()
}

#[test]
fn holds_broadcast_fragments_within_budget() {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let alice = MeshRouter::new(Identity::generate("alice"));
    let pieces = fragments_of(&message(&alice, &noise(300), now_millis()));
    for piece in &pieces {
        holder.remember_public(piece);
        holder.remember_public(piece);
    }
    let mut directed = pieces[0].clone();
    directed.recipient_id = Some([1; 8]);
    directed.payload[0] ^= 1;
    holder.remember_public(&directed);
    assert_eq!(holder.sync_stats().held_fragments, pieces.len(), "deduped, broadcast only");

    let now = now_millis();
    for i in 0..(FRAGMENT_CAP as u64 + 5) {
        let mut piece = pieces[0].clone();
        piece.timestamp = now - 1_000 + i;
        holder.remember_public(&piece);
    }
    assert_eq!(holder.sync_stats().held_fragments, FRAGMENT_CAP);
    assert!(holder.gossip.fragments.bytes <= FRAGMENT_BYTES);
}

#[test]
fn a_stalled_public_packet_is_completed_by_a_neighbor() {
    // About 1 run in 125 the asker's 1% filter claims the missing piece and
    // the holder rightly withholds it. Those runs start over with fresh keys.
    for _ in 0..16 {
        if stalled_public_packet_completed_once() {
            return;
        }
    }
    panic!("16 filter false positives in a row");
}

fn stalled_public_packet_completed_once() -> bool {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let mut asker = MeshRouter::new(Identity::generate("asker"));
    let alice = MeshRouter::new(Identity::generate("alice"));
    // The finished message is shown only under a known, verifying sender.
    asker.ingest_packet(alice.build_announce().unwrap());
    let pieces = fragments_of(&message(&alice, &noise(301), now_millis()));
    assert!(pieces.len() > 2);
    for piece in &pieces {
        holder.ingest_packet(piece.clone());
    }
    for piece in &pieces[1..] {
        asker.ingest_packet(piece.clone());
    }

    let later = Instant::now() + FRAGMENT_STALL;
    let stalled = asker.assembler.stalled_broadcast(FRAGMENT_STALL, FRAGMENT_RETRY, later);
    assert_eq!(stalled.len(), 1);
    let ask = asker.gossip.ask_fragments(now_millis(), Some(stalled));
    assert_eq!(ask.types, Some(1 << 5));
    let missing = witchat_protocol::gcs::packet_id(&pieces[0]);
    if witchat_protocol::gcs::Membership::new(ask.p, ask.m, &ask.data).might_contain(&missing) {
        return false;
    }
    let ask = asker.sync_packet(&holder.local_peer_id(), ask).unwrap();
    knows(&mut holder, &asker);
    let mut out = Ingest::default();
    holder.handle_request_sync(&asker.local_peer_id(), &ask, &mut out);
    let replies: Vec<Packet> = out.outbox.into_iter().filter(|p| p.type_id == MessageType::Fragment as u8).collect();
    assert_eq!(replies.len(), 1, "only the piece the asker lacks");
    assert!(replies[0].is_rsr);

    let done = asker.ingest_packet(replies[0].clone());
    assert!(done.events.iter().any(|e| matches!(e, crate::events::MeshEvent::PublicMessage(_))));
    true
}

#[test]
fn the_fragment_filter_overrides_since_and_unknown_streams_get_nothing() {
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let alice = MeshRouter::new(Identity::generate("alice"));
    let pieces = fragments_of(&message(&alice, &noise(302), now_millis()));
    for piece in &pieces {
        holder.remember_public(piece);
    }
    let stream: [u8; 8] = pieces[0].payload[..8].try_into().unwrap();
    let future = Some(now_millis() + 60_000);
    let types = Some(1 << 5);
    let by_id = RequestSync { types, since: future, fragment_ids: Some(vec![stream]), ..RequestSync::empty_ask() };
    assert_eq!(holder.gossip.answer(&by_id, now_millis()).len(), pieces.len());
    let by_time = RequestSync { types, since: future, ..RequestSync::empty_ask() };
    assert!(holder.gossip.answer(&by_time, now_millis()).is_empty());
    let other = RequestSync { types, fragment_ids: Some(vec![[0; 8]]), ..RequestSync::empty_ask() };
    assert!(holder.gossip.answer(&other, now_millis()).is_empty());
}

/// A signed public message framed by another client: v1, compressed with a
/// zlib stream we would never produce ourselves (older witchat, Android).
fn foreign_compressed_message(from: &MeshRouter, payload: &[u8], stream: &[u8], ts: u64) -> Vec<u8> {
    let length = u16::try_from(2 + stream.len()).unwrap();
    let mut frame = vec![1, MessageType::Message as u8, 7];
    frame.extend_from_slice(&ts.to_be_bytes());
    frame.push(witchat_protocol::constants::FLAG_IS_COMPRESSED);
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(&from.identity.sender_id());
    frame.extend_from_slice(&u16::try_from(payload.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(stream);
    let mut packet = Packet::decode(&frame).unwrap();
    witchat_crypto::sign_packet(&mut packet, from.identity.signing_key());
    packet.encode(false).unwrap()
}

#[test]
fn a_foreign_compressed_message_keeps_its_wire_bytes_through_the_store() {
    // zlib.compress(b"compress-me" * 150): a stream from another encoder.
    let zlib = witchat_protocol::hexutil::decode("789c4bcecf2d284a2d2ed6cd4d4d1e658e324799a3cc51e62893764c00ddde96d1")
        .unwrap();
    let payload = b"compress-me".repeat(150);
    let mut holder = MeshRouter::new(Identity::generate("holder"));
    let alice = MeshRouter::new(Identity::generate("alice"));
    let frame = foreign_compressed_message(&alice, &payload, &zlib, now_millis());
    let received = Packet::decode(&frame).unwrap();
    assert_eq!(received.payload, payload);
    assert!(verify_packet_with(&received, &alice.identity.signing_public()));

    holder.remember_public(&received);
    assert_eq!(holder.gossip.messages.bytes, payload.len() + zlib.len(), "the store charges the kept stream");

    let answer = holder.gossip.answer(&RequestSync::empty_ask(), now_millis());
    assert_eq!(answer.len(), 1);
    // Replies differ only in TTL and the RSR flag; the stream is the sender's.
    let reply = answer[0].encode(false).unwrap();
    assert!(reply.windows(zlib.len()).any(|w| w == zlib), "sync replies carry the sender's own stream");
    assert!(verify_packet_with(&Packet::decode(&reply).unwrap(), &alice.identity.signing_public()));

    let archive = holder.take_public_archive().unwrap();
    assert_eq!(archive, vec![frame.clone()], "the archive keeps the sender's own bytes");
    let mut restored = MeshRouter::new(Identity::generate("restored"));
    restored.restore_public_messages(vec![Packet::decode(&archive[0]).unwrap()]);
    let restored_packet = &restored.gossip.messages.back().unwrap().1;
    assert_eq!(restored_packet.encode(false).unwrap(), frame);
    assert!(verify_packet_with(restored_packet, &alice.identity.signing_public()));
}
