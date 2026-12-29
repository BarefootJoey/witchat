use super::*;

const NOW: u64 = 1_700_000_000;

fn cells(of: &str) -> HashSet<String> {
    feed_cells(of).into_iter().collect()
}

fn note_with(keys: &Keys, tags: Vec<Tag>, content: &str, created_at: u64) -> Event {
    EventBuilder::new(Kind::Custom(NOTE_KIND), content)
        .tags(tags)
        .custom_created_at(Timestamp::from_secs(created_at))
        .finalize(keys)
        .unwrap()
}

fn g(cell: &str) -> Tag {
    Tag::custom("g", [cell])
}

#[test]
fn feed_cells_are_the_center_then_its_neighbors_clockwise_from_north() {
    // ngeohash's documented neighbors of dqcjq: n, ne, e, se, s, sw, w, nw.
    assert_eq!(feed_cells("DQCJQ"), ["dqcjq", "dqcjw", "dqcjx", "dqcjr", "dqcjp", "dqcjn", "dqcjj", "dqcjm", "dqcjt"]);
}

#[test]
fn feed_cells_wrap_in_longitude_and_stop_at_a_pole() {
    // `b` is the top-left cell of the one-character grid: no row above it,
    // and its west neighbor is `z` on the far side of the date line.
    assert_eq!(feed_cells("b"), ["b", "c", "9", "8", "x", "z"]);
    let near_pole = crate::geo_level::encode_geohash(89.9999, 0.0, 8);
    let count = feed_cells(&near_pole).len() - 1;
    assert!((1..8).contains(&count), "{count}");
}

#[test]
fn feed_cells_refuse_what_is_not_a_geohash() {
    assert!(feed_cells("").is_empty());
    assert!(feed_cells("abc").is_empty(), "a is not base32");
    assert!(feed_cells("0123456789bcd").is_empty(), "13 characters");
}

#[test]
fn a_note_matches_a_neighbor_cell_and_reads_its_tags() {
    let keys = Keys::generate();
    let neighbor = &feed_cells("dqcjq")[3];
    let tags = vec![
        g("zzzz"),
        g(neighbor),
        Tag::custom("n", ["  ana  "]),
        Tag::custom("expiration", [(NOW + 60).to_string()]),
        Tag::custom("t", ["teleport"]),
        Tag::custom("t", ["urgent"]),
    ];
    let event = note_with(&keys, tags, "meet at the well", NOW - 5);
    let Some(NoteEvent::Note(note)) = parse_feed_event(&event, &cells("dqcjq"), NOW) else {
        panic!("not read");
    };
    assert_eq!(note.geohash, *neighbor);
    assert_eq!(note.nickname.as_deref(), Some("ana"));
    assert_eq!(note.expires_at, Some(NOW + 60));
    assert!(note.teleported);
    assert_eq!(note.created_at, NOW - 5);
    assert_eq!(note.id, event.id.to_hex());
    assert!(note.display_name().starts_with("ana#") && note.display_name().len() == 8);
}

#[test]
fn notes_outside_the_cells_expired_or_oversized_are_not_read() {
    let keys = Keys::generate();
    let here = cells("dqcjq");
    let elsewhere = note_with(&keys, vec![g("u4pru")], "hi", NOW);
    assert!(parse_feed_event(&elsewhere, &here, NOW).is_none());
    let expired = note_with(&keys, vec![g("dqcjq"), Tag::custom("expiration", [NOW.to_string()])], "hi", NOW - 9);
    assert!(parse_feed_event(&expired, &here, NOW).is_none());
    let huge = note_with(&keys, vec![g("dqcjq")], &"x".repeat(MAX_CONTENT_CHARS + 1), NOW);
    assert!(parse_feed_event(&huge, &here, NOW).is_none());
    let chat = EventBuilder::new(Kind::Custom(20000), "hi").tags([g("dqcjq")]).finalize(&keys).unwrap();
    assert!(parse_feed_event(&chat, &here, NOW).is_none(), "kind 20000 is location chat");
}

#[test]
fn a_future_note_is_held_to_the_clock_skew_and_bad_expiry_is_ignored() {
    let keys = Keys::generate();
    let tags = vec![g("dqcjq"), Tag::custom("expiration", ["soon"])];
    let event = note_with(&keys, tags, "from the future", NOW + 10 * CLOCK_SKEW_SECS);
    let Some(NoteEvent::Note(note)) = parse_feed_event(&event, &cells("dqcjq"), NOW) else {
        panic!("not read");
    };
    assert_eq!(note.created_at, NOW + CLOCK_SKEW_SECS);
    assert_eq!(note.expires_at, None);
}

#[test]
fn replies_are_recognized_and_not_shown_as_notes() {
    let keys = Keys::generate();
    let root = "a".repeat(64);
    for tag in [
        Tag::custom("e", [root.as_str(), "", "root"]),
        Tag::custom("e", [root.as_str()]),
        Tag::custom("e", [root.as_str(), "", "reply"]),
    ] {
        let event = note_with(&keys, vec![g("dqcjq"), tag], "me too", NOW);
        assert_eq!(parse_feed_event(&event, &cells("dqcjq"), NOW), Some(NoteEvent::Reply { id: event.id.to_hex() }));
    }
    let mention = note_with(&keys, vec![g("dqcjq"), Tag::custom("e", [root.as_str(), "", "mention"])], "see", NOW);
    assert!(matches!(parse_feed_event(&mention, &cells("dqcjq"), NOW), Some(NoteEvent::Note(_))));
}

#[test]
fn deletions_name_their_valid_targets_up_to_the_cap() {
    let keys = Keys::generate();
    let mut tags: Vec<Tag> = (0..MAX_DELETE_TARGETS + 5).map(|i| Tag::custom("e", [format!("{i:064x}")])).collect();
    tags.insert(0, Tag::custom("e", ["not-an-id"]));
    let event = EventBuilder::new(Kind::Custom(DELETION_KIND), "").tags(tags).finalize(&keys).unwrap();
    let Some(NoteEvent::Deletion { pubkey, targets }) = parse_feed_event(&event, &HashSet::new(), NOW) else {
        panic!("not a deletion");
    };
    assert_eq!(pubkey, keys.public_key().to_hex());
    assert_eq!(targets.len(), MAX_DELETE_TARGETS);
    assert_eq!(targets[0], format!("{:064x}", 0));
}

#[test]
fn our_notes_carry_the_ios_tags_and_read_back() {
    let keys = Keys::generate();
    let event = note_event(&keys, "DQCJQ", "free soup", " ana ", Some(NOW + 3600), true, false).unwrap();
    event.verify().unwrap();
    assert_eq!(event.kind, Kind::Custom(NOTE_KIND));
    let tags: Vec<Vec<String>> = event.tags.iter().map(|t| t.as_slice().to_vec()).collect();
    assert_eq!(
        tags,
        [vec!["g", "dqcjq"], vec!["n", "ana"], vec!["expiration", "1700003600"], vec!["t", "urgent"]]
            .map(|t| t.into_iter().map(String::from).collect::<Vec<_>>())
    );
    assert!(!tags.iter().any(|t| t[0] == "nonce"), "notes are not mined");
    let plain = note_event(&keys, "dqcjq", "x", "", None, false, true).unwrap();
    let kinds: Vec<String> = plain.tags.iter().map(|t| t.as_slice().join("=")).collect();
    assert_eq!(kinds, ["g=dqcjq", "t=teleport"]);
}

#[test]
fn a_delete_names_the_note_and_its_cell() {
    let keys = Keys::generate();
    let id = "B".repeat(64);
    let event = delete_event(&keys, &id, "DQCJQ").unwrap();
    event.verify().unwrap();
    assert_eq!(event.kind, Kind::Custom(DELETION_KIND));
    let tags: Vec<String> = event.tags.iter().map(|t| t.as_slice().join("=")).collect();
    assert_eq!(tags, [format!("e={}", "b".repeat(64)), "g=dqcjq".to_string()]);
}

#[test]
fn the_feed_filter_asks_for_notes_and_deletes_in_every_cell() {
    let cells = feed_cells("dqcjq");
    let json = feed_filter(&cells).as_json();
    assert!(json.contains("\"kinds\":[1,5]") || json.contains("\"kinds\":[5,1]"), "{json}");
    for cell in &cells {
        assert!(json.contains(cell.as_str()), "{cell} missing from {json}");
    }
    assert!(json.contains("\"limit\":200"), "{json}");
}

fn read(tags: Vec<Tag>, content: &str) -> Option<LocationNote> {
    let event = note_with(&Keys::generate(), tags, content, NOW);
    match parse_feed_event(&event, &cells("dqcjq"), NOW) {
        Some(NoteEvent::Note(note)) => Some(note),
        _ => None,
    }
}

#[test]
fn limits_match_ios() {
    assert_eq!(CLOCK_SKEW_SECS, 3600);
    assert!(read(vec![g("dqcjq")], &"é".repeat(MAX_CONTENT_CHARS)).is_some(), "the limit counts characters");
    assert_eq!(feed_cells("dqcjqdqcjqdq").len(), 9, "12 characters is a geohash");
}

#[test]
fn the_first_of_each_tag_wins() {
    let tags = vec![
        g("dqcjq"),
        g("dqcjw"),
        Tag::custom("n", ["ana"]),
        Tag::custom("n", ["bo"]),
        Tag::custom("expiration", [(NOW + 60).to_string()]),
        Tag::custom("expiration", [(NOW + 90).to_string()]),
        Tag::custom("t", ["urgent"]),
    ];
    let note = read(tags, "hi").unwrap();
    assert_eq!(
        (note.geohash.as_str(), note.nickname.as_deref(), note.expires_at),
        ("dqcjq", Some("ana"), Some(NOW + 60))
    );
    assert!(!note.teleported, "only t=teleport marks a teleport");
}

#[test]
fn an_expiry_that_is_negative_or_infinite_is_no_expiry() {
    for value in ["-5", "inf", "NaN"] {
        let note = read(vec![g("dqcjq"), Tag::custom("expiration", [value])], "hi").expect(value);
        assert_eq!(note.expires_at, None, "{value}");
    }
    let note = read(vec![g("dqcjq"), Tag::custom("expiration", [" 1700000060.9 "])], "hi").unwrap();
    assert_eq!(note.expires_at, Some(NOW + 60));
}

#[test]
fn long_nicknames_are_cut_on_a_character_boundary() {
    let name = |n: &str| read(vec![g("dqcjq"), Tag::custom("n", [n])], "hi").unwrap().nickname.unwrap();
    let exact = "a".repeat(MAX_NICKNAME_BYTES);
    assert_eq!(name(&exact), exact);
    assert_eq!(name(&"a".repeat(300)), exact);
    let split = format!("{}é", "a".repeat(MAX_NICKNAME_BYTES - 1));
    assert_eq!(name(&split), "a".repeat(MAX_NICKNAME_BYTES - 1), "é would end past the limit");
}

#[test]
fn deletions_read_only_e_tags_with_full_hex_ids() {
    let keys = Keys::generate();
    let good = "c".repeat(64);
    let tags = [
        Tag::custom("p", ["d".repeat(64)]),
        Tag::custom("e", ["abcd"]),
        Tag::custom("e", ["x".repeat(64)]),
        Tag::custom("E", [good.as_str()]),
    ];
    let event = EventBuilder::new(Kind::Custom(DELETION_KIND), "").tags(tags).finalize(&keys).unwrap();
    let Some(NoteEvent::Deletion { targets, .. }) = parse_feed_event(&event, &HashSet::new(), NOW) else {
        panic!("not a deletion");
    };
    assert_eq!(targets, [good]);
}
