//! Exact limits and the save/restore surface of the board on a router.

use super::*;
use witchat_crypto::Identity;

const HOUR: Duration = Duration::from_secs(3600);

fn router(nick: &str) -> MeshRouter {
    MeshRouter::new(Identity::generate(nick))
}

fn post_of(packet: &Packet) -> BoardPost {
    match BoardWire::decode(&packet.payload) {
        Some(BoardWire::Post(post)) => post,
        _ => panic!("a post"),
    }
}

#[test]
fn content_and_geohash_limits_are_inclusive() {
    let mut alice = router("alice");
    assert!(alice.post_board(&"x".repeat(CONTENT_MAX_BYTES), "", false, HOUR).is_ok());
    let longest = "9".repeat(GEOHASH_MAX_LEN);
    assert!(alice.post_board("hi", &longest, false, HOUR).is_ok());
    assert!(alice.post_board("hi", &format!("{longest}9"), false, HOUR).is_err());
}

#[test]
fn a_long_nickname_is_cut_on_a_character_boundary() {
    let nick = "é".repeat(NICKNAME_MAX_BYTES);
    let mut alice = router(&nick);
    let (packet, _) = alice.post_board("hi", "", false, HOUR).unwrap();
    assert_eq!(post_of(&packet).nickname, "é".repeat(NICKNAME_MAX_BYTES / 2));
    let mut bob = router("bob");
    let (packet, _) = bob.post_board("hi", "", false, HOUR).unwrap();
    assert_eq!(post_of(&packet).nickname, "bob");
}

#[test]
fn each_post_gets_its_own_random_id() {
    let mut alice = router("alice");
    let (first, _) = alice.post_board("one", "", false, HOUR).unwrap();
    let (second, _) = alice.post_board("two", "", false, HOUR).unwrap();
    let ids = [post_of(&first).post_id, post_of(&second).post_id];
    assert_ne!(ids[0], ids[1]);
    assert!(ids.iter().all(|id| *id != [0; POST_ID_LEN] && *id != [1; POST_ID_LEN]));
    assert_eq!(alice.board_posts().len(), 2);
}

#[test]
fn only_our_own_posts_are_ours() {
    let mut alice = router("alice");
    let mut bob = router("bob");
    let (packet, _) = bob.post_board("bob's", "", false, HOUR).unwrap();
    alice.ingest_packet(packet.clone());
    assert!(!alice.is_own_board_post(&post_of(&packet)));
    assert_eq!(alice.board_posts().iter().map(|p| p.content.as_str()).collect::<Vec<_>>(), ["bob's"]);
}

#[test]
fn the_tick_reports_an_expiry_once() {
    let mut bob = router("bob");
    let author = Identity::generate("alice");
    let then = now_millis() - 2 * 3_600_000;
    let mut post = BoardPost {
        post_id: [5; POST_ID_LEN],
        geohash: String::new(),
        content: "gone soon".into(),
        author_key: [0; 32],
        nickname: "alice".into(),
        created_at: then,
        expires_at: then + 3_600_000,
        flags: 0,
        signature: [0; 64],
    };
    sign_post(&mut post, author.signing_key());
    let wire = BoardWire::Post(post);
    let packet = Packet::new(MessageType::BoardPost as u8, author.sender_id(), wire.encode());
    assert_eq!(bob.board.ingest(wire, &packet, then), Ingested::Accepted);
    assert!(bob.tick_board().is_some_and(|e| matches!(e, MeshEvent::BoardPosts(p) if p.is_empty())));
    assert!(bob.tick_board().is_none(), "nothing left to expire");
}

#[test]
fn the_archive_is_taken_once_restored_and_marked_on_demand() {
    let mut alice = router("alice");
    assert!(alice.take_board_archive().is_none(), "nothing yet");
    alice.post_board("keep me", "", false, HOUR).unwrap();
    let saved = alice.take_board_archive().expect("a new post to save");
    assert_eq!(saved.len(), 1);
    assert!(alice.take_board_archive().is_none());
    alice.mark_board_dirty();
    assert_eq!(alice.take_board_archive(), Some(saved.clone()));

    let mut later = router("alice");
    assert!(!later.restore_board(saved.clone()), "nothing dropped");
    assert_eq!(later.board_posts().len(), 1);
    let mut broken = saved;
    broken.push(BoardEntry { packet: vec![1, 2, 3], retain_until: None });
    assert!(router("carol").restore_board(broken), "an unreadable entry asks for a rewrite");
}
