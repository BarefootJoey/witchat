//! Packets stamped too far from our clock are dropped (iOS
//! `validatePayload`, `bleMaxTimestampSkewMs`).

use super::*;
use crate::events::MeshEvent;
use crate::router::Ingest;
use witchat_crypto::{sign_packet, Identity};
use witchat_protocol::split_packet;

const NOW: u64 = 1_765_000_000_000;

fn router(nick: &str) -> MeshRouter {
    MeshRouter::new(Identity::generate(nick))
}

/// Bob knows Alice by a relayed announce, so he has not asked her for sync.
fn bob_knows(alice: &MeshRouter) -> MeshRouter {
    let mut bob = router("bob");
    let mut relayed = alice.build_announce().unwrap();
    relayed.ttl -= 1;
    bob.ingest_packet(relayed);
    bob
}

/// One of Alice's `#mesh` lines, signed as if sent `offset_ms` from now.
fn line_at(alice: &MeshRouter, text: &str, offset_ms: i64) -> Packet {
    let mut packet = alice.build_public_message(text).unwrap();
    packet.timestamp = now_millis().saturating_add_signed(offset_ms);
    assert!(sign_packet(&mut packet, alice.identity.signing_key()));
    packet
}

fn lines(ingest: Ingest) -> Vec<String> {
    ingest
        .events
        .into_iter()
        .filter_map(|e| match e {
            MeshEvent::PublicMessage(line) => Some(line.content),
            _ => None,
        })
        .collect()
}

#[test]
fn the_window_is_two_minutes_either_way_for_a_live_packet() {
    assert_eq!(MAX_SKEW_MS, 120_000, "iOS bleMaxTimestampSkewMs");
    for at in [NOW, NOW - 120_000, NOW + 120_000] {
        assert_eq!(skew(at, false, NOW), None, "{at}");
    }
    assert_eq!(skew(NOW - 120_001, false, NOW), Some(120_001), "too old");
    assert_eq!(skew(NOW + 120_001, false, NOW), Some(120_001), "too far ahead");
}

#[test]
fn a_sync_reply_may_be_old_but_not_from_the_future() {
    assert_eq!(skew(NOW - 6 * 3_600_000, true, NOW), None, "archived six hours ago");
    assert_eq!(skew(NOW + 120_000, true, NOW), None);
    assert_eq!(skew(NOW + 120_001, true, NOW), Some(120_001));
}

#[test]
fn a_live_line_stamped_too_far_from_our_clock_is_dropped() {
    let alice = router("alice");
    let mut bob = bob_knows(&alice);
    for (text, offset) in [("three minutes old", -180_000), ("three minutes ahead", 180_000)] {
        assert!(lines(bob.ingest_packet(line_at(&alice, text, offset))).is_empty(), "{text}");
    }
    assert_eq!(bob.stats.drops.get("timestamp skewed"), Some(&2));
    let shown = lines(bob.ingest_packet(line_at(&alice, "a minute old", -60_000)));
    assert_eq!(shown, ["a minute old"]);
}

#[test]
fn an_asked_sync_reply_may_be_old_but_not_from_the_future() {
    let alice = router("alice");
    let mut bob = bob_knows(&alice);
    assert!(bob.build_request_sync(&alice.local_peer_id()).is_some());
    let replayed = |mut packet: Packet| {
        packet.ttl = 0;
        packet.is_rsr = true;
        packet
    };
    let archived = replayed(line_at(&alice, "an hour old", -3_600_000));
    assert_eq!(lines(bob.ingest_packet(archived)), ["an hour old"]);
    let ahead = replayed(line_at(&alice, "from the future", 180_000));
    assert!(lines(bob.ingest_packet(ahead)).is_empty());
    assert_eq!(bob.stats.drops.get("timestamp skewed"), Some(&1));
}

#[test]
fn fresh_pieces_of_a_stale_packet_are_dropped_once_rebuilt() {
    let alice = router("alice");
    let mut bob = bob_knows(&alice);
    let stale = line_at(&alice, &"a long line from long ago ".repeat(6), -600_000);
    let pieces = split_packet(&stale, Some(48)).unwrap();
    assert!(pieces.len() > 1);
    let shown: Vec<String> = pieces
        .into_iter()
        .flat_map(|mut piece| {
            piece.timestamp = now_millis();
            lines(bob.ingest_packet(piece))
        })
        .collect();
    assert!(shown.is_empty());
    assert_eq!(bob.stats.drops.get("timestamp skewed"), Some(&1), "the rebuilt packet, not its pieces");
}
