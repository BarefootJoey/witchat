//! Sweeping depositors' deposit times only past the tracking cap.

use super::*;

#[test]
fn stale_depositors_are_swept_only_past_the_cap() {
    let mut engine = RelayEngine::new(super::super::LIMITS);
    let cap = engine.config.max_tracked_event_ids;
    for i in 0..cap - 1 {
        assert!(engine.allow_uplink_deposit(&format!("old{i}"), 0));
    }
    let later = WINDOW_MS + 1;
    assert!(engine.allow_uplink_deposit("new1", later));
    assert_eq!(engine.uplink_deposit_times.len(), cap, "at the cap: nothing swept");
    assert!(engine.allow_uplink_deposit("new2", later));
    let mut left: Vec<&String> = engine.uplink_deposit_times.keys().collect();
    left.sort();
    assert_eq!(left, ["new1", "new2"], "past the cap: the stale ones go, the fresh stay");
}
