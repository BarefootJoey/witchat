use super::*;
use crate::router::MeshRouter;
use witchat_crypto::{sign_packet, Identity};
use witchat_protocol::{MessageType, DEFAULT_TTL};

fn router(nick: &str) -> MeshRouter {
    MeshRouter::new(Identity::generate(nick))
}

/// A `#mesh` line claiming `from`, signed by `signer` (or unsigned).
fn line(from: &MeshRouter, signer: Option<&MeshRouter>, payload: &[u8], timestamp: u64) -> Packet {
    let mut packet = Packet::new(MessageType::Message as u8, from.identity.sender_id(), payload.to_vec());
    packet.timestamp = timestamp;
    packet.ttl = DEFAULT_TTL;
    if let Some(signer) = signer {
        assert!(sign_packet(&mut packet, signer.identity.signing_key()));
    }
    packet
}

fn shown(ingest: &Ingest) -> Vec<String> {
    ingest
        .events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::PublicMessage(l) => Some(format!("{}: {}", l.from, l.content)),
            _ => None,
        })
        .collect()
}

/// Neither shown, relayed, nor kept for sync.
fn assert_refused(bob: &mut MeshRouter, packet: Packet, why: &str) {
    let held = bob.sync_stats().held_messages;
    let ingest = bob.ingest_packet(packet);
    assert!(shown(&ingest).is_empty(), "{why}: shown");
    assert!(ingest.relay.is_none(), "{why}: relayed");
    assert_eq!(bob.sync_stats().held_messages, held, "{why}: kept for sync");
}

#[test]
fn a_line_must_be_signed_by_its_known_sender() {
    let (alice, mallory, mut bob) = (router("alice"), router("mallory"), router("bob"));
    bob.ingest_packet(alice.build_announce().unwrap());
    bob.ingest_packet(mallory.build_announce().unwrap());
    let now = now_millis();
    assert_refused(&mut bob, line(&alice, None, b"unsigned", now), "unsigned");
    assert_refused(&mut bob, line(&alice, Some(&mallory), b"impersonated", now + 1), "someone else's key");
    let stranger = router("stranger");
    assert_refused(&mut bob, line(&stranger, Some(&stranger), b"who?", now + 2), "unknown sender");

    let ingest = bob.ingest_packet(line(&alice, Some(&alice), b"hi", now + 3));
    assert_eq!(shown(&ingest), ["alice: hi"]);
    assert!(ingest.relay.is_some());
    assert_eq!(bob.sync_stats().held_messages, 1);
}

#[test]
fn a_line_older_than_six_hours_is_refused() {
    let (alice, mut bob) = (router("alice"), router("bob"));
    bob.ingest_packet(alice.build_announce().unwrap());
    // Only a sync reply can be this old: a live one is dropped past 2 min.
    assert!(bob.build_request_sync(&alice.local_peer_id()).is_some());
    let replayed = |mut packet: Packet| {
        packet.ttl = 0;
        packet.is_rsr = true;
        packet
    };
    let now = now_millis();
    let old = replayed(line(&alice, Some(&alice), b"old", now - PUBLIC_MESSAGE_MAX_AGE_MS - 1_000));
    assert_refused(&mut bob, old, "stale");
    let recent = replayed(line(&alice, Some(&alice), b"recent", now - PUBLIC_MESSAGE_MAX_AGE_MS + 60_000));
    assert_eq!(shown(&bob.ingest_packet(recent)), ["alice: recent"]);
    // iOS `isStale` checks age only, so a clock running ahead is accepted.
    let ahead = bob.ingest_packet(line(&alice, Some(&alice), b"ahead", now + 60_000));
    assert_eq!(shown(&ahead), ["alice: ahead"]);
}

#[test]
fn an_undecodable_signed_line_is_not_relayed() {
    let (alice, mut bob) = (router("alice"), router("bob"));
    bob.ingest_packet(alice.build_announce().unwrap());
    assert_refused(&mut bob, line(&alice, Some(&alice), b"", now_millis()), "empty");
}
