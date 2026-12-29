use super::*;
use crate::relay_policy::relay_ttl;
use witchat_crypto::{verify_packet_with, Identity};

const HOUR: Duration = Duration::from_secs(3600);

fn router(nick: &str) -> MeshRouter {
    MeshRouter::new(Identity::generate(nick))
}

fn arrivals(events: &[MeshEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::BoardArrival(p) => Some(p.content.clone()),
            _ => None,
        })
        .collect()
}

fn live(events: &[MeshEvent]) -> Option<Vec<String>> {
    events.iter().rev().find_map(|e| match e {
        MeshEvent::BoardPosts(posts) => Some(posts.iter().map(|p| p.content.clone()).collect()),
        _ => None,
    })
}

#[test]
fn a_posted_notice_is_signed_shown_here_and_its_echo_ignored() {
    let mut alice = router("alice");
    let (packet, out) = alice.post_board("  water at the north gate ", "9Q8YY", true, HOUR).unwrap();
    assert_eq!(packet.type_id, MessageType::BoardPost as u8);
    assert!(verify_packet_with(&packet, &alice.identity.signing_public()), "a signed broadcast, as iOS");
    let Some(BoardWire::Post(post)) = BoardWire::decode(&packet.payload) else { panic!("a post") };
    assert_eq!((post.content.as_str(), post.geohash.as_str()), ("water at the north gate", "9q8yy"));
    assert!(post.is_urgent() && alice.is_own_board_post(&post));
    assert_eq!(post.expires_at - post.created_at, 3_600_000);
    assert_eq!(arrivals(&out.events), ["water at the north gate"]);
    assert_eq!(live(&out.events), Some(vec!["water at the north gate".to_string()]));
    let echo = alice.ingest_packet(packet);
    assert!(echo.events.is_empty() && echo.relay.is_none(), "our own echo is dropped");
}

#[test]
fn a_lifetime_is_clamped_and_bad_input_refused() {
    let mut alice = router("alice");
    let (packet, _) = alice.post_board("long", "", false, Duration::from_secs(30 * 24 * 3600)).unwrap();
    let Some(BoardWire::Post(post)) = BoardWire::decode(&packet.payload) else { panic!("a post") };
    assert_eq!(post.expires_at - post.created_at, MAX_LIFETIME_MS);
    assert!(alice.post_board("   ", "", false, HOUR).is_err());
    assert!(alice.post_board(&"x".repeat(CONTENT_MAX_BYTES + 1), "", false, HOUR).is_err());
    assert!(alice.post_board("hi", "9q8ya", false, HOUR).is_err(), "a is not base32");
}

#[test]
fn a_neighbor_stores_and_relays_a_valid_notice_only() {
    let mut alice = router("alice");
    let mut bob = router("bob");
    let (packet, _) = alice.post_board("free soup", "", false, HOUR).unwrap();
    let got = bob.ingest_packet(packet.clone());
    assert_eq!(arrivals(&got.events), ["free soup"]);
    assert_eq!(got.relay.map(|p| p.ttl), Some(DEFAULT_TTL - 1));

    let mut forged = packet.clone();
    let at = forged.payload.windows(4).position(|w| w == b"soup").unwrap();
    forged.payload[at] = b'S';
    forged.timestamp += 1;
    let mut carol = router("carol");
    let dropped = carol.ingest_packet(forged);
    assert!(dropped.events.is_empty() && dropped.relay.is_none(), "a bad signature neither shows nor spreads");
}

#[test]
fn only_the_author_deletes_and_the_delete_reaches_neighbors() {
    let mut alice = router("alice");
    let mut bob = router("bob");
    let (packet, _) = alice.post_board("lost cat", "", false, HOUR).unwrap();
    bob.ingest_packet(packet.clone());
    let id = *BoardWire::decode(&packet.payload).unwrap().post_id();
    assert!(bob.delete_board(&id).is_err(), "not bob's notice");

    let (tombstone, out) = alice.delete_board(&id).unwrap();
    assert_eq!(live(&out.events), Some(Vec::new()));
    let got = bob.ingest_packet(tombstone);
    assert_eq!(live(&got.events), Some(Vec::new()));
    assert!(got.relay.is_some(), "the delete spreads");
    let mut late = packet;
    late.ttl -= 1;
    late.timestamp += 1;
    let stale = bob.ingest_packet(late);
    assert!(stale.events.is_empty() && stale.relay.is_none(), "a deleted post stays gone and does not spread");
}

#[test]
fn a_neighbor_that_missed_a_notice_gets_it_from_the_board_round() {
    let mut alice = router("alice");
    let mut bob = router("bob");
    alice.post_board("market at noon", "", false, HOUR).unwrap();
    alice.ingest_packet(bob.build_announce().unwrap());
    let asks = bob.ingest_packet(alice.build_announce().unwrap()).outbox;
    let board_bit = 1u64 << 8;
    let ask = asks
        .into_iter()
        .find(|p| witchat_protocol::RequestSync::decode(&p.payload).is_some_and(|r| r.types == Some(board_bit)))
        .expect("a board round");
    let replies = alice.ingest_packet(ask).outbox;
    let reply = replies.iter().find(|p| p.type_id == MessageType::BoardPost as u8).expect("the notice");
    assert_eq!((reply.ttl, reply.is_rsr), (0, true));
    let got = bob.ingest_packet(reply.clone());
    assert_eq!(arrivals(&got.events), ["market at noon"]);
    assert!(got.relay.is_none(), "a sync reply stays one hop");
    assert!(bob.maybe_request_board_sync(&alice.local_peer_id()).is_none(), "one round a minute");
}

#[test]
fn urgent_notices_get_announce_headroom() {
    let mut alice = router("alice");
    let (urgent, _) = alice.post_board("flood", "", true, HOUR).unwrap();
    let (calm, _) = alice.post_board("bake sale", "", false, HOUR).unwrap();
    assert_eq!(relay_ttl(&urgent, 4), Some(6));
    assert_eq!(relay_ttl(&calm, 4), Some(5));
}

#[test]
fn every_node_advertises_boards() {
    let alice = router("alice");
    assert!(alice.local_capabilities().contains(witchat_protocol::PeerCapabilities::BOARD));
}
