//! The freshness window, forgetting stale names, and sweeping signers.

use super::*;

const PK: &str = "ab12";

#[test]
fn someone_counts_for_ten_minutes() {
    assert_eq!(FRESH_MS, 600_000);
    let mut people = People::default();
    people.record(PK, None, 0);
    assert_eq!(people.list(FRESH_MS).len(), 1);
    assert!(people.list(FRESH_MS + 1).is_empty());
}

#[test]
fn a_name_from_before_the_window_is_forgotten() {
    let mut people = People::default();
    people.record(PK, Some("ana".into()), 0);
    people.record(PK, None, FRESH_MS / 2);
    assert_eq!(people.list(FRESH_MS / 2)[0].nickname.as_deref(), Some("ana"), "presence keeps a known name");
    people.record(PK, None, FRESH_MS / 2 + FRESH_MS + 1);
    assert_eq!(people.list(2 * FRESH_MS)[0].nickname, None);
}

#[test]
fn stale_signers_are_swept_only_past_the_cap() {
    let mut limit = InboundLimit::default();
    for i in 0..MAX_TRACKED_SIGNERS - 1 {
        assert!(limit.allow(&format!("old{i}"), 0));
    }
    let later = WINDOW_MS + 1;
    assert!(limit.allow("new1", later));
    assert_eq!(limit.by_signer.len(), MAX_TRACKED_SIGNERS, "at the cap: nothing swept");
    assert!(limit.allow("new2", later));
    let mut left: Vec<&String> = limit.by_signer.keys().collect();
    left.sort();
    assert_eq!(left, ["new1", "new2"], "past the cap: the stale ones go, the fresh stay");
}
