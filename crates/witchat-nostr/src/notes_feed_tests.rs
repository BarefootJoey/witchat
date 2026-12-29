use super::*;

fn note(id: u8, author: &str, created_at: u64) -> LocationNote {
    LocationNote {
        id: format!("{id:064x}"),
        pubkey: author.to_string(),
        content: format!("note {id}"),
        created_at,
        nickname: None,
        geohash: "dqcjq".into(),
        expires_at: None,
        teleported: false,
    }
}

fn ids(feed: &NotesFeed) -> Vec<String> {
    feed.notes().iter().map(|n| n.content.clone()).collect()
}

fn deletion(author: &str, target: u8) -> NoteEvent {
    NoteEvent::Deletion { pubkey: author.into(), targets: vec![format!("{target:064x}")] }
}

#[test]
fn notes_list_newest_first_and_a_replay_is_ignored() {
    let mut feed = NotesFeed::default();
    assert!(feed.ingest(NoteEvent::Note(note(1, "a", 10))));
    assert!(feed.ingest(NoteEvent::Note(note(2, "a", 30))));
    assert!(feed.ingest(NoteEvent::Note(note(3, "a", 20))));
    assert!(!feed.ingest(NoteEvent::Note(note(2, "a", 30))));
    assert_eq!(ids(&feed), ["note 2", "note 3", "note 1"]);
}

#[test]
fn only_the_author_deletes_a_note() {
    let mut feed = NotesFeed::default();
    feed.ingest(NoteEvent::Note(note(1, "a", 10)));
    assert!(!feed.ingest(deletion("b", 1)), "someone else");
    assert_eq!(feed.notes().len(), 1);
    assert!(feed.ingest(deletion("a", 1)));
    assert!(feed.notes().is_empty());
    assert!(!feed.ingest(NoteEvent::Note(note(1, "a", 10))), "a replay stays deleted");
}

#[test]
fn a_delete_before_its_note_suppresses_it_only_for_the_author() {
    let mut feed = NotesFeed::default();
    feed.ingest(deletion("a", 1));
    feed.ingest(deletion("b", 2));
    assert!(!feed.ingest(NoteEvent::Note(note(1, "a", 10))));
    assert!(feed.ingest(NoteEvent::Note(note(2, "c", 10))), "b did not write note 2");
    assert_eq!(ids(&feed), ["note 2"]);
}

#[test]
fn a_retracted_note_goes_and_stays_gone() {
    let mut feed = NotesFeed::default();
    feed.echo(note(1, "me", 10));
    assert!(feed.retract(&format!("{:064X}", 1)));
    assert!(!feed.ingest(NoteEvent::Note(note(1, "me", 10))));
    assert!(!feed.retract(&format!("{:064x}", 9)), "nothing to drop");
}

#[test]
fn expired_notes_are_pruned() {
    let mut feed = NotesFeed::default();
    feed.ingest(NoteEvent::Note(LocationNote { expires_at: Some(100), ..note(1, "a", 10) }));
    feed.ingest(NoteEvent::Note(LocationNote { expires_at: Some(200), ..note(2, "a", 11) }));
    feed.ingest(NoteEvent::Note(note(3, "a", 12)));
    assert!(!feed.prune_expired(99));
    assert!(feed.prune_expired(100));
    assert_eq!(ids(&feed), ["note 3", "note 2"]);
}

#[test]
fn the_list_keeps_the_newest_notes_up_to_the_cap() {
    let mut feed = NotesFeed::default();
    for i in 0..=MAX_NOTES as u64 {
        let mut n = note(0, "a", i);
        n.id = format!("{i:064x}");
        feed.ingest(NoteEvent::Note(n));
    }
    assert_eq!(feed.notes().len(), MAX_NOTES);
    assert_eq!(feed.notes().last().map(|n| n.created_at), Some(1), "the oldest went");
}

#[test]
fn a_reply_is_remembered_but_not_listed() {
    let mut feed = NotesFeed::default();
    assert!(!feed.ingest(NoteEvent::Reply { id: format!("{:064x}", 1) }));
    assert!(feed.notes().is_empty());
    feed.ingest(deletion("a", 1));
    assert!(feed.pending.is_empty(), "a delete of a seen reply waits for nothing");
}

#[test]
fn early_deletes_are_bounded() {
    let mut feed = NotesFeed::default();
    for i in 0..MAX_TRACKED_DELETIONS + 10 {
        feed.ingest(NoteEvent::Deletion { pubkey: "a".into(), targets: vec![format!("{i:064x}")] });
    }
    assert_eq!(feed.pending.len(), MAX_TRACKED_DELETIONS);
    let target = format!("{:064x}", MAX_TRACKED_DELETIONS + 1);
    for d in 0..MAX_PENDING_DELETERS + 3 {
        feed.ingest(NoteEvent::Deletion { pubkey: format!("d{d}"), targets: vec![target.clone()] });
    }
    assert_eq!(feed.pending[&target].len(), MAX_PENDING_DELETERS, "a's own delete plus seven more");
}

#[test]
fn a_note_retracted_before_it_arrives_never_shows() {
    // Deleting a board post retracts its Nostr copy, which a relay may
    // deliver only afterwards.
    let mut feed = NotesFeed::default();
    feed.retract(&format!("{:064x}", 4));
    assert!(!feed.ingest(NoteEvent::Note(note(4, "me", 10))));
    assert!(feed.notes().is_empty());
}

#[test]
fn seen_ids_are_forgotten_past_four_times_the_note_cap() {
    let mut feed = NotesFeed::default();
    assert!(feed.ingest(NoteEvent::Note(note(1, "me", 10))));
    for i in 0..MAX_NOTES * 4 - 1 {
        feed.remember(format!("r{i}"));
    }
    assert_eq!(feed.seen.len(), MAX_NOTES * 4, "at the cap: all kept");
    feed.remember("one more".into());
    assert_eq!(feed.seen, HashSet::from([format!("{:064x}", 1)]), "only the visible note's id is kept");
}
