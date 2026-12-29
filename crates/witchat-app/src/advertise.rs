//! When to try advertising again. Windows sometimes aborts the start
//! (status 3) after dozens of clean ones, and turning Bluetooth off drops a
//! running advertisement. iOS sets its service up again whenever the radio
//! comes back on; witchat does that, and also retries a failed start on a
//! growing delay, so one bad start no longer leaves the whole run
//! central-only.
//!
//! A running advertisement is not polled, as iOS does not. Windows reports it
//! Aborted whenever a phone is connected either way, while the service goes on
//! serving; restarting it then cut every phone (lab, 18 Dec 2026).
//!
//! Windows also keeps the service through Bluetooth going off and on: phones
//! subscribed again within 3 s, and the restart 10 s later cut them (lab,
//! 19 Dec 2026). So after the radio comes back the restart waits
//! [`RADIO_GRACE`], and a phone subscribing meanwhile cancels it. BlueZ cannot
//! tell whether its service survived, so with no phone it still restarts.

use std::time::{Duration, Instant};

/// First retry after a failed start; each later one waits twice as long.
const FIRST_RETRY: Duration = Duration::from_secs(30);
/// The longest wait between retries.
const MOST_RETRY: Duration = Duration::from_secs(600);
/// How long after the radio comes back a phone may show the old service is
/// still serving before it is set up again.
const RADIO_GRACE: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub(crate) struct AdvertiseRetry {
    /// `--no-advertise` turns the whole thing off.
    wanted: bool,
    up: bool,
    failures: u32,
    due: Option<Instant>,
    /// The radio went off or failed since the last start.
    radio_down: bool,
    /// The pending start only follows the radio coming back on a running
    /// advertisement, so a subscribing phone can cancel it.
    reopening: bool,
}

impl AdvertiseRetry {
    pub(crate) fn new(wanted: bool) -> Self {
        Self { wanted, up: false, failures: 0, due: None, radio_down: false, reopening: false }
    }

    pub(crate) fn up(&self) -> bool {
        self.up
    }

    /// A retry is scheduled: the footer says so.
    pub(crate) fn pending(&self) -> bool {
        self.wanted && !self.up && self.due.is_some()
    }

    /// Time to try (again) now.
    pub(crate) fn due(&self, now: Instant) -> bool {
        self.wanted && !self.up && self.due.is_some_and(|due| now >= due)
    }

    pub(crate) fn started(&mut self) {
        self.up = true;
        self.failures = 0;
        self.due = None;
        self.reopening = false;
    }

    /// A start failed. Only a transient failure gets a timed retry; an
    /// adapter that cannot advertise waits for the radio to come back.
    pub(crate) fn failed(&mut self, now: Instant, transient: bool) {
        self.up = false;
        self.reopening = false;
        self.due = if transient {
            self.failures = self.failures.saturating_add(1);
            Some(now + delay(self.failures))
        } else {
            None
        };
    }

    /// Bluetooth turned off or the scan failed.
    pub(crate) fn radio_off(&mut self) {
        self.radio_down = true;
    }

    /// The radio is back after [`Self::radio_off`]: start again after
    /// [`RADIO_GRACE`], even if the old advertisement looks alive, since BlueZ
    /// cannot tell. A start that had failed is tried at once. The first
    /// "radio ready" of a run is not a return and changes nothing.
    pub(crate) fn radio_back(&mut self, now: Instant) {
        if std::mem::take(&mut self.radio_down) && self.wanted {
            self.reopening = self.up;
            self.due = Some(if self.up { now + RADIO_GRACE } else { now });
            self.up = false;
        }
    }

    /// A phone subscribed to our service. While a restart waits after the
    /// radio came back, that proves the old service still serves: keep it,
    /// since a restart would cut the phone. Returns whether it was kept.
    pub(crate) fn phone_subscribed(&mut self) -> bool {
        if !std::mem::take(&mut self.reopening) {
            return false;
        }
        self.up = true;
        self.due = None;
        true
    }
}

/// `FIRST_RETRY` doubled per earlier failure, at most `MOST_RETRY`.
fn delay(failures: u32) -> Duration {
    let doublings = failures.saturating_sub(1).min(16);
    FIRST_RETRY.saturating_mul(1 << doublings).min(MOST_RETRY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_start_retries_later_and_waits_longer_each_time() {
        assert_eq!(delay(1), Duration::from_secs(30));
        assert_eq!(delay(2), Duration::from_secs(60));
        assert_eq!(delay(3), Duration::from_secs(120));
        assert_eq!(delay(6), MOST_RETRY);
        assert_eq!(delay(u32::MAX), MOST_RETRY);
    }

    #[test]
    fn a_transient_failure_is_due_after_its_delay() {
        let now = Instant::now();
        let mut a = AdvertiseRetry::new(true);
        a.failed(now, true);
        assert!(a.pending() && !a.up());
        assert!(!a.due(now + Duration::from_secs(29)));
        assert!(a.due(now + Duration::from_secs(30)));
        a.failed(now, true);
        assert!(!a.due(now + Duration::from_secs(59)));
        assert!(a.due(now + Duration::from_secs(60)));
    }

    #[test]
    fn a_start_clears_the_retry_and_the_count() {
        let now = Instant::now();
        let mut a = AdvertiseRetry::new(true);
        a.failed(now, true);
        a.failed(now, true);
        a.started();
        assert!(a.up() && !a.pending() && !a.due(now + MOST_RETRY));
        a.failed(now, true);
        assert!(a.due(now + FIRST_RETRY), "the count started over");
    }

    #[test]
    fn an_adapter_that_cannot_advertise_waits_for_the_radio() {
        let now = Instant::now();
        let mut a = AdvertiseRetry::new(true);
        a.failed(now, false);
        assert!(!a.pending() && !a.due(now + MOST_RETRY));
        a.radio_back(now);
        assert!(!a.due(now + MOST_RETRY), "ready without an outage first");
        a.radio_off();
        a.radio_back(now);
        assert!(a.due(now));
        a.started();
        a.radio_back(now);
        assert!(a.up(), "one outage, one restart");
    }

    #[test]
    fn the_radio_coming_back_restarts_a_running_advertisement_after_a_grace() {
        let now = Instant::now();
        let mut a = AdvertiseRetry::new(true);
        a.started();
        a.radio_off();
        a.radio_back(now);
        assert!(!a.up() && a.pending());
        assert!(!a.due(now + RADIO_GRACE - Duration::from_millis(1)));
        assert!(a.due(now + RADIO_GRACE));
    }

    #[test]
    fn a_phone_subscribing_after_the_radio_came_back_keeps_the_service() {
        let now = Instant::now();
        let mut a = AdvertiseRetry::new(true);
        a.started();
        a.radio_off();
        a.radio_back(now);
        assert!(a.phone_subscribed());
        assert!(a.up() && !a.pending() && !a.due(now + MOST_RETRY));
        assert!(!a.phone_subscribed(), "only the first phone changes anything");
        assert!(a.up());
    }

    #[test]
    fn a_phone_subscribing_otherwise_changes_nothing() {
        let now = Instant::now();
        let mut a = AdvertiseRetry::new(true);
        a.started();
        assert!(!a.phone_subscribed());
        assert!(a.up());
        a.failed(now, true);
        assert!(!a.phone_subscribed(), "a failed start is still retried");
        assert!(!a.up() && a.due(now + FIRST_RETRY));
        a.radio_off();
        a.radio_back(now);
        assert!(a.due(now), "a failed start is tried at once when the radio returns");
        assert!(!a.phone_subscribed());
        assert!(!a.up());
    }

    #[test]
    fn a_start_after_the_grace_ends_the_reopening() {
        let now = Instant::now();
        let mut a = AdvertiseRetry::new(true);
        a.started();
        a.radio_off();
        a.radio_back(now);
        a.started();
        assert!(!a.phone_subscribed());
        a.radio_off();
        a.radio_back(now);
        a.failed(now, true);
        assert!(!a.phone_subscribed());
        assert!(!a.up());
    }

    #[test]
    fn no_advertise_never_tries() {
        let now = Instant::now();
        let mut a = AdvertiseRetry::new(false);
        a.failed(now, true);
        a.radio_off();
        a.radio_back(now);
        assert!(!a.pending() && !a.due(now + MOST_RETRY));
    }
}
