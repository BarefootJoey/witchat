use super::*;

const NOW_MS: u64 = 1_700_000_000_000;
const CELL: &str = "dqcjqcpe";

fn post(id: &str, content: &str, created_at: u64) -> Notice {
    Notice {
        id: id.into(),
        geohash: CELL.into(),
        content: content.into(),
        nickname: "ana".into(),
        created_at,
        expires_at: created_at + 3_600_000,
        urgent: false,
        own: false,
    }
}

fn note(id: &str, content: &str, created_secs: u64) -> LocationNote {
    LocationNote {
        id: id.into(),
        pubkey: format!("{:064x}", 0xabcd),
        content: content.into(),
        created_at: created_secs,
        nickname: Some("ana".into()),
        geohash: CELL.into(),
        expires_at: None,
        teleported: false,
    }
}

fn row(note: LocationNote) -> NoteRow {
    NoteRow { note, own: false }
}

fn ids(items: &[GeoItem]) -> Vec<&str> {
    items.iter().map(|i| i.id.as_str()).collect()
}

#[test]
fn a_bridged_copy_yields_to_its_board_post() {
    let board = post("p1", "free soup", NOW_MS - 60_000);
    let copy = note("n1", "free soup", NOW_MS / 1000 - 50);
    let other = note("n2", "lost cat", NOW_MS / 1000 - 10);
    let items = merge(CELL, &[board], &[row(copy), row(other)], NOW_MS);
    assert_eq!(ids(&items), ["n2", "p1"], "newest first, copy dropped");
    assert_eq!(items[0].author, "ana#abcd");
    assert!(items[0].from_nostr && !items[1].from_nostr);
}

#[test]
fn a_note_is_only_a_copy_with_the_same_cell_text_name_and_time() {
    let board = post("p1", "free soup", NOW_MS - 60_000);
    let at = NOW_MS / 1000 - 60;
    let neighbor = LocationNote { geohash: "dqcjqcph".into(), ..note("a", "free soup", at) };
    let renamed = LocationNote { nickname: Some("bo".into()), ..note("b", "free soup", at) };
    let late = note("c", "free soup", at + BRIDGE_WINDOW_SECS + 1);
    let edited = note("d", "free soup!", at);
    let notes: Vec<NoteRow> = [neighbor, renamed, late, edited].into_iter().map(row).collect();
    let items = merge(CELL, &[board], &notes, NOW_MS);
    assert_eq!(items.len(), 5, "none of these is the copy");
}

#[test]
fn anon_matches_an_empty_nickname_on_either_side() {
    let board = Notice { nickname: "  ".into(), ..post("p1", "hi", NOW_MS) };
    let copy = LocationNote { nickname: None, ..note("n1", "hi", NOW_MS / 1000) };
    assert!(is_bridged_copy(&board, &copy));
}

#[test]
fn expired_items_and_other_cells_posts_are_left_out() {
    let gone = Notice { expires_at: NOW_MS, ..post("p1", "old", NOW_MS - 10) };
    let mesh = Notice { geohash: String::new(), ..post("p2", "mesh", NOW_MS) };
    let live = post("p3", "live", NOW_MS - 5);
    let faded = LocationNote { expires_at: Some(NOW_MS / 1000), ..note("n1", "x", NOW_MS / 1000 - 9) };
    let items = merge(CELL, &[gone, mesh, live], &[row(faded)], NOW_MS);
    assert_eq!(ids(&items), ["p3"]);
}

#[test]
fn urgent_posts_lead() {
    let urgent = Notice { urgent: true, ..post("p1", "flood", NOW_MS - 600_000) };
    let items = merge(CELL, &[urgent], &[row(note("n1", "newer", NOW_MS / 1000))], NOW_MS);
    assert_eq!(ids(&items), ["p1", "n1"]);
}

#[test]
fn the_bridged_copy_is_found_by_its_expiry_second() {
    let board = Notice { expires_at: NOW_MS + 3_600_999, ..post("p1", "soup", NOW_MS) };
    let wrong = LocationNote { expires_at: Some(NOW_MS / 1000 + 3599), ..note("a", "soup", NOW_MS / 1000) };
    let right = LocationNote { expires_at: Some(NOW_MS / 1000 + 3600), ..note("b", "soup", NOW_MS / 1000) };
    let own = [wrong, right];
    assert_eq!(bridged_copy(&board, &own).map(|n| n.id.as_str()), Some("b"));
    assert!(bridged_copy(&board, &own[..1]).is_none());
}
