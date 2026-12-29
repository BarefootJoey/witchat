//! A phone the last exit left connected, going silent soon after the next
//! start. Windows often reports such a phone disconnected by then, so the
//! start-up check stays quiet, yet the phone keeps answering the dead link:
//! the new run hears its broadcasts and then nothing (lab, 28 Dec 2026). Only
//! a radio reset clears it, so that silence offers one.

use std::time::{Duration, Instant};

/// How long after start a silent leftover still points at the last run.
/// Silence takes [`crate::central`]'s 75 s to show, plus an attach.
const WINDOW: Duration = Duration::from_secs(3 * 60);

/// Shown with the "reset Bluetooth" offer, as the start-up check's hint is.
pub(crate) const HINT: &str = "A phone stopped answering right after witchat restarted: Bluetooth on this PC \
                               kept its connection from the last witchat. Press \"reset Bluetooth\" to turn it \
                               off and on and restart witchat.";

#[derive(Default)]
pub(crate) struct LeftoverWatch {
    phones: Vec<String>,
    until: Option<Instant>,
}

impl LeftoverWatch {
    /// Watch these phones (`in:` or not) until [`WINDOW`] after `now`.
    pub(crate) fn arm(&mut self, phones: &[String], now: Instant) {
        self.phones = phones.iter().map(|p| address(p).to_string()).collect();
        self.until = (!self.phones.is_empty()).then(|| now + WINDOW);
    }

    /// True once, when a watched phone's link goes silent inside the window.
    pub(crate) fn went_silent(&mut self, id: &str, now: Instant) -> bool {
        let Some(until) = self.until else { return false };
        if now > until {
            self.until = None;
            return false;
        }
        if !self.phones.iter().any(|p| p == address(id)) {
            return false;
        }
        self.until = None;
        true
    }
}

fn address(id: &str) -> &str {
    id.trim_start_matches("in:")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn armed(now: Instant) -> LeftoverWatch {
        let mut w = LeftoverWatch::default();
        w.arm(&["in:AA:00:00:00:00:01".into()], now);
        w
    }

    #[test]
    fn a_leftover_going_silent_soon_after_start_offers_a_reset_once() {
        let t = Instant::now();
        let mut w = armed(t);
        assert!(w.went_silent("AA:00:00:00:00:01", t + Duration::from_secs(90)), "outbound link to it");
        assert!(!w.went_silent("AA:00:00:00:00:01", t + Duration::from_secs(91)), "once");
        let mut w = armed(t);
        assert!(w.went_silent("in:AA:00:00:00:00:01", t + WINDOW), "its inbound link, at the window's end");
    }

    #[test]
    fn other_phones_late_silence_and_no_leftovers_offer_nothing() {
        let t = Instant::now();
        let mut w = armed(t);
        assert!(!w.went_silent("BB:00:00:00:00:02", t), "another phone");
        assert!(w.went_silent("AA:00:00:00:00:01", t), "still armed after another phone");
        let mut w = armed(t);
        assert!(!w.went_silent("AA:00:00:00:00:01", t + WINDOW + Duration::from_secs(1)), "too late");
        assert!(!w.went_silent("AA:00:00:00:00:01", t), "disarmed once past the window");
        let mut w = LeftoverWatch::default();
        w.arm(&[], t);
        assert!(!w.went_silent("AA:00:00:00:00:01", t), "nothing left held");
    }
}
