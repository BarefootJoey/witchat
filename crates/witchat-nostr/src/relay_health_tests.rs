//! Edges of the bench: failures during a bench, an outage after a
//! recovery, the one-hour cap, and the global registry's wrappers (each
//! test uses its own relay names, as other tests share the registry).

use super::*;

const URL: &str = "wss://relay.example";

fn state(r: &Registry) -> (RelayState, u32, Option<Instant>) {
    let s = &r.snapshot()[0];
    (s.state.clone(), s.streak, s.benched_until)
}

/// Three failures 10 s apart: benched at `t0 + 20 s` for a minute.
fn benched(r: &mut Registry, t0: Instant) -> Instant {
    for i in 0..3 {
        r.failed(URL, "timeout", t0 + Duration::from_secs(10 * i));
    }
    t0 + Duration::from_secs(20)
}

#[test]
fn failures_while_benched_change_nothing() {
    let mut r = Registry::default();
    let t = benched(&mut r, Instant::now());
    let before = state(&r);
    r.failed(URL, "timeout", t + Duration::from_secs(30));
    assert_eq!(state(&r), before);
    assert_eq!(r.snapshot()[0].failures, 4, "still counted in the totals");
}

#[test]
fn an_outage_right_after_a_recovery_counts() {
    let mut r = Registry::default();
    let t = Instant::now();
    r.failed(URL, "timeout", t);
    r.ok(URL, t + Duration::from_secs(1));
    r.failed(URL, "timeout", t + Duration::from_secs(2));
    assert_eq!(state(&r).0, RelayState::Failing, "a new streak, even within one outage window");
    assert_eq!(state(&r).1, 1);
}

#[test]
fn the_bench_doubles_up_to_an_hour() {
    let mut r = Registry::default();
    let mut t = benched(&mut r, Instant::now());
    for _ in 0..8 {
        t = state(&r).2.unwrap();
        assert!(r.usable(URL, t));
        r.failed(URL, "timeout", t);
    }
    assert_eq!(state(&r).2, Some(t + Duration::from_secs(3600)), "capped at an hour");
}

#[test]
fn a_bench_that_ran_out_is_failing_again() {
    let mut r = Registry::default();
    let t = benched(&mut r, Instant::now());
    let until = state(&r).2.unwrap();
    assert!(!r.usable(URL, until - Duration::from_millis(1)));
    assert_eq!(state(&r).0, RelayState::Benched);
    assert!(r.usable(URL, until));
    assert_eq!(state(&r).0, RelayState::Failing);
    r.failed(URL, "timeout", t + Duration::from_secs(90));
    assert_eq!(state(&r).0, RelayState::Benched, "one more failure benches it again");
}

#[test]
fn clear_forgets_every_relay() {
    let mut r = Registry::default();
    r.failed(URL, "blocked: no", Instant::now());
    r.clear();
    assert!(r.snapshot().is_empty());
    assert!(r.usable(URL, Instant::now()));
}

#[test]
fn labels() {
    let all = [RelayState::Healthy, RelayState::Failing, RelayState::Benched, RelayState::Refused];
    assert_eq!(all.map(|s| s.label()), ["ok", "failing", "benched", "refused"]);
}

#[test]
fn global_registry_records_and_answers() {
    let good = "wss://good.relay-health.test";
    let bad = "wss://bad.relay-health.test";
    record_ok(good);
    record_failure(bad, "restricted: members only");
    assert!(is_usable(good) && !refuses_us(good));
    assert!(!is_usable(bad) && refuses_us(bad));
    assert!(!refuses_us("wss://unknown.relay-health.test"));
    let all = snapshot();
    let find = |url: &str| all.iter().find(|h| h.url == url).cloned().unwrap();
    assert_eq!(find(good).ok, 1);
    assert_eq!((find(bad).failures, find(bad).state), (1, RelayState::Refused));
}
