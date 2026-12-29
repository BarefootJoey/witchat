use super::*;
use witchat_crypto::board::{sign_post, sign_tombstone};
use witchat_crypto::Identity;

const NOW: u64 = 1_700_000_000_000;
const DAY: u64 = 24 * 60 * 60 * 1000;

struct Entry {
    wire: BoardWire,
    packet: Packet,
}

fn wrap(wire: BoardWire, author: &Identity) -> Entry {
    let mut packet = Packet::new(MessageType::BoardPost as u8, author.sender_id(), wire.encode());
    packet.timestamp = NOW;
    Entry { wire, packet }
}

fn post_by(author: &Identity, id: u8, created_at: u64, lifetime: u64) -> Entry {
    let mut post = BoardPost {
        post_id: [id; 16],
        geohash: "9q8yy".into(),
        content: format!("notice {id}"),
        author_key: [0; 32],
        nickname: "ranger".into(),
        created_at,
        expires_at: created_at + lifetime,
        flags: 0,
        signature: [0; 64],
    };
    sign_post(&mut post, author.signing_key());
    wrap(BoardWire::Post(post), author)
}

fn tombstone_by(author: &Identity, id: u8, deleted_at: u64) -> Entry {
    let mut t = BoardTombstone { post_id: [id; 16], author_key: [0; 32], deleted_at, signature: [0; 64] };
    sign_tombstone(&mut t, author.signing_key());
    wrap(BoardWire::Tombstone(t), author)
}

fn feed(store: &mut BoardStore, e: &Entry, now: u64) -> Ingested {
    store.ingest(e.wire.clone(), &e.packet, now)
}

fn ids(store: &BoardStore) -> Vec<u8> {
    store.posts().iter().map(|p| p.post_id[0]).collect()
}

#[test]
fn stores_once_and_offers_it_for_sync() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    let e = post_by(&a, 1, NOW, DAY);
    assert_eq!(feed(&mut store, &e, NOW), Ingested::Accepted);
    assert_eq!(feed(&mut store, &e, NOW), Ingested::Duplicate);
    assert_eq!(ids(&store), [1]);
    assert_eq!(store.sync_count(), 1);
}

#[test]
fn time_bounds_on_receipt() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    assert_eq!(feed(&mut store, &post_by(&a, 1, NOW - 2 * DAY, DAY), NOW), Ingested::Rejected, "expired");
    let ahead = post_by(&a, 2, NOW + CLOCK_SKEW_MS + 1, DAY);
    assert_eq!(feed(&mut store, &ahead, NOW), Ingested::Rejected, "created beyond skew");
    let within = post_by(&a, 3, NOW + CLOCK_SKEW_MS - 1_000, DAY);
    assert_eq!(feed(&mut store, &within, NOW), Ingested::Accepted);
    // The store sees the wire before any decoder bound, so it checks the
    // expiry against its own clock too.
    let far = post_by(&a, 4, NOW, DAY);
    let mut far_wire = far.wire.clone();
    if let BoardWire::Post(p) = &mut far_wire {
        p.expires_at = NOW + MAX_LIFETIME_MS + CLOCK_SKEW_MS + 1;
    }
    assert_eq!(store.ingest(far_wire, &far.packet, NOW), Ingested::Rejected, "expires too far ahead");
}

#[test]
fn caps_evict_the_oldest_post() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    for i in 0..=MAX_POSTS_PER_AUTHOR as u8 {
        assert_eq!(feed(&mut store, &post_by(&a, i, NOW - 10_000 + u64::from(i), DAY), NOW), Ingested::Accepted);
    }
    assert_eq!(store.posts().len(), MAX_POSTS_PER_AUTHOR);
    assert!(!ids(&store).contains(&0), "oldest of that author went");

    let mut store = BoardStore::default();
    let authors: Vec<Identity> = (0..=MAX_POSTS / 4).map(|_| Identity::generate("x")).collect();
    let mut n = 0u64;
    'fill: for author in &authors {
        for k in 0..4u8 {
            let id = (n % 251) as u8;
            let mut e = post_by(author, id, NOW - 100_000 + n, DAY);
            if let BoardWire::Post(p) = &mut e.wire {
                p.post_id[1] = (n / 251) as u8;
                p.post_id[2] = k;
                sign_post(p, author.signing_key());
            }
            assert_eq!(feed(&mut store, &e, NOW), Ingested::Accepted);
            n += 1;
            if n as usize > MAX_POSTS {
                break 'fill;
            }
        }
    }
    assert_eq!(store.posts().len(), MAX_POSTS);
    assert!(!store.posts().iter().any(|p| p.created_at == NOW - 100_000), "globally oldest went");
}

#[test]
fn expired_posts_are_swept() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    feed(&mut store, &post_by(&a, 1, NOW, 60_000), NOW);
    feed(&mut store, &post_by(&a, 2, NOW, DAY), NOW);
    assert!(store.prune(NOW + 120_000));
    assert_eq!(ids(&store), [2]);
    assert_eq!(store.sync_count(), 1);
}

#[test]
fn a_tombstone_deletes_and_outlives_its_post_until_the_original_expiry() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    let e = post_by(&a, 1, NOW, DAY);
    feed(&mut store, &e, NOW);
    assert_eq!(feed(&mut store, &tombstone_by(&a, 1, NOW + 1_000), NOW + 1_000), Ingested::Accepted);
    assert!(store.posts().is_empty());
    assert_eq!(store.sync_count(), 1, "the tombstone still syncs");
    assert_eq!(feed(&mut store, &e, NOW + 2_000), Ingested::Rejected, "a stale copy stays deleted");
    store.prune(NOW + DAY);
    assert_eq!(store.sync_count(), 0);
}

#[test]
fn only_the_author_key_deletes() {
    let (a, thief) = (Identity::generate("a"), Identity::generate("t"));
    let mut store = BoardStore::default();
    feed(&mut store, &post_by(&a, 1, NOW, DAY), NOW);
    assert_eq!(feed(&mut store, &tombstone_by(&thief, 1, NOW), NOW), Ingested::Rejected);
    assert_eq!(ids(&store), [1]);
}

#[test]
fn a_tombstone_that_arrives_first_suppresses_the_post() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    assert_eq!(feed(&mut store, &tombstone_by(&a, 1, NOW), NOW), Ingested::Accepted);
    assert_eq!(feed(&mut store, &post_by(&a, 1, NOW, DAY), NOW), Ingested::Rejected);
}

#[test]
fn an_orphan_tombstone_is_kept_no_longer_than_any_post_could_live() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    assert_eq!(feed(&mut store, &tombstone_by(&a, 1, u64::MAX), NOW), Ingested::Accepted, "no overflow");
    store.prune(NOW + MAX_LIFETIME_MS + CLOCK_SKEW_MS - 1);
    assert_eq!(store.sync_count(), 1);
    store.prune(NOW + MAX_LIFETIME_MS + CLOCK_SKEW_MS);
    assert_eq!(store.sync_count(), 0);
}

#[test]
fn orphan_tombstones_are_capped_per_author_and_overall() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    for i in 0..=MAX_ORPHAN_TOMBSTONES_PER_AUTHOR as u8 {
        assert_eq!(feed(&mut store, &tombstone_by(&a, i, NOW), NOW), Ingested::Accepted);
    }
    assert_eq!(store.sync_count(), MAX_ORPHAN_TOMBSTONES_PER_AUTHOR);
    assert_eq!(feed(&mut store, &post_by(&a, 0, NOW, DAY), NOW), Ingested::Accepted, "oldest orphan went");
    assert_eq!(feed(&mut store, &post_by(&a, 1, NOW, DAY), NOW), Ingested::Rejected);

    let mut store = BoardStore::default();
    for i in 0..=(MAX_ORPHAN_TOMBSTONES / MAX_ORPHAN_TOMBSTONES_PER_AUTHOR) as u8 {
        let author = Identity::generate("x");
        for k in 0..MAX_ORPHAN_TOMBSTONES_PER_AUTHOR as u8 {
            feed(&mut store, &tombstone_by(&author, i * 10 + k, NOW), NOW);
        }
    }
    assert_eq!(store.sync_count(), MAX_ORPHAN_TOMBSTONES);
}

#[test]
fn matched_tombstones_are_not_orphans() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    let cycles = MAX_ORPHAN_TOMBSTONES_PER_AUTHOR as u8 + 3;
    for i in 0..cycles {
        assert_eq!(feed(&mut store, &post_by(&a, i, NOW, DAY), NOW), Ingested::Accepted);
        assert_eq!(feed(&mut store, &tombstone_by(&a, i, NOW), NOW), Ingested::Accepted);
    }
    assert!(store.posts().is_empty());
    assert_eq!(store.sync_count(), usize::from(cycles));
}

#[test]
fn another_keys_orphan_cannot_block_or_evict_the_real_delete() {
    let (a, thief) = (Identity::generate("a"), Identity::generate("t"));
    let mut store = BoardStore::default();
    assert_eq!(feed(&mut store, &tombstone_by(&thief, 1, NOW), NOW), Ingested::Accepted);
    assert_eq!(feed(&mut store, &post_by(&a, 1, NOW, DAY), NOW), Ingested::Accepted);
    assert_eq!(feed(&mut store, &tombstone_by(&a, 1, NOW), NOW), Ingested::Accepted);
    assert!(store.posts().is_empty());
    // The thief's orphans for the same id cannot push the real delete out.
    for i in 0..=MAX_ORPHAN_TOMBSTONES_PER_AUTHOR as u8 {
        feed(&mut store, &tombstone_by(&thief, 100 + i, NOW), NOW);
    }
    assert_eq!(feed(&mut store, &post_by(&a, 1, NOW, DAY), NOW), Ingested::Rejected);
}

#[test]
fn the_archive_restores_posts_and_deletes_after_a_restart() {
    let a = Identity::generate("a");
    let mut first = BoardStore::default();
    feed(&mut first, &post_by(&a, 1, NOW, DAY), NOW);
    feed(&mut first, &post_by(&a, 2, NOW, DAY), NOW);
    feed(&mut first, &tombstone_by(&a, 2, NOW), NOW);
    let saved = first.take_archive().expect("dirty after ingest");
    assert!(first.take_archive().is_none(), "nothing new to save");

    let mut second = BoardStore::default();
    assert!(!second.restore(saved.clone(), NOW + 1_000));
    assert_eq!(ids(&second), [1]);
    assert_eq!(second.sync_count(), 2);
    assert_eq!(feed(&mut second, &post_by(&a, 2, NOW, DAY), NOW + 1_000), Ingested::Rejected);

    let mut third = BoardStore::default();
    assert!(third.restore(saved, NOW + DAY), "everything expired, so the file is rewritten");
    assert_eq!(third.sync_count(), 0);
}

#[test]
fn a_tampered_saved_packet_is_dropped() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    feed(&mut store, &post_by(&a, 1, NOW, DAY), NOW);
    let mut saved = store.take_archive().unwrap();
    let at = saved[0].packet.windows(6).position(|w| w == b"notice").unwrap();
    saved[0].packet[at] = b'N';
    let mut restored = BoardStore::default();
    assert!(restored.restore(saved, NOW));
    assert!(restored.posts().is_empty());
}

#[test]
fn skew_allowance_is_an_hour() {
    assert_eq!(CLOCK_SKEW_MS, 3_600_000);
}

#[test]
fn a_post_is_gone_at_its_expiry_instant() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    assert_eq!(feed(&mut store, &post_by(&a, 1, NOW - DAY, DAY), NOW), Ingested::Rejected, "expires now");
    feed(&mut store, &post_by(&a, 2, NOW, 60_000), NOW);
    let before = store.revision();
    assert!(store.prune(NOW + 60_000), "swept at its expiry, not after");
    assert!(store.revision() > before);
    assert!(!store.has_post(&[2; 16]));
}

#[test]
fn prune_marks_for_saving_only_when_something_left() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    feed(&mut store, &post_by(&a, 1, NOW, DAY), NOW);
    store.take_archive();
    assert!(!store.prune(NOW + 1_000));
    assert!(store.take_archive().is_none(), "nothing changed");
}

#[test]
fn an_expired_tombstone_alone_is_saved_away() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    feed(&mut store, &post_by(&a, 1, NOW, DAY), NOW);
    feed(&mut store, &tombstone_by(&a, 9, NOW - MAX_LIFETIME_MS + 1_000), NOW);
    store.take_archive();
    assert!(!store.prune(NOW + 2_000), "no post changed");
    assert!(store.take_archive().is_some(), "but the tombstone left, so the file is rewritten");
}

#[test]
fn a_delete_bumps_the_revision_and_clears_other_keys_tombstones_for_that_post() {
    let (a, thief) = (Identity::generate("a"), Identity::generate("t"));
    let mut store = BoardStore::default();
    feed(&mut store, &tombstone_by(&thief, 1, NOW), NOW);
    feed(&mut store, &tombstone_by(&thief, 9, NOW), NOW);
    feed(&mut store, &post_by(&a, 1, NOW, DAY), NOW);
    let before = store.revision();
    assert_eq!(feed(&mut store, &tombstone_by(&a, 1, NOW), NOW), Ingested::Accepted);
    assert!(store.revision() > before);
    let mut kept: Vec<(u8, [u8; 32])> = store
        .sync_packets()
        .filter_map(|p| match BoardWire::decode(&p.payload) {
            Some(BoardWire::Tombstone(t)) => Some((t.post_id[0], t.author_key)),
            _ => None,
        })
        .collect();
    kept.sort();
    let mut expected = vec![(1, a.signing_public()), (9, thief.signing_public())];
    expected.sort();
    assert_eq!(kept, expected, "the real delete and the thief's tombstone for another post");
}

#[test]
fn has_post_knows_only_live_posts() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    assert!(!store.has_post(&[1; 16]));
    feed(&mut store, &post_by(&a, 1, NOW, DAY), NOW);
    assert!(store.has_post(&[1; 16]) && !store.has_post(&[2; 16]));
}

#[test]
fn mark_dirty_offers_the_archive_again() {
    let a = Identity::generate("a");
    let mut store = BoardStore::default();
    feed(&mut store, &post_by(&a, 1, NOW, DAY), NOW);
    store.take_archive();
    store.mark_dirty();
    assert!(store.take_archive().is_some());
}
