//! The "reset Bluetooth" offer. It shows beside its hint on the error line,
//! and is withdrawn once a phone connects, which shows the radio works after
//! all (lab, 28 Dec 2026: Windows still held two links at start, the offer
//! came up, and both phones were back 11 s later on their own).

#[derive(Debug, Default)]
pub(super) struct ResetOffer {
    hint: Option<String>,
}

impl ResetOffer {
    pub(super) fn offer(&mut self, hint: &str) {
        self.hint = Some(hint.to_string());
    }

    /// The user pressed reset.
    pub(super) fn taken(&mut self) {
        self.hint = None;
    }

    /// Shown while its hint is still the error on screen.
    pub(super) fn shown(&self, error: Option<&str>) -> bool {
        self.hint.is_some() && self.hint.as_deref() == error
    }

    /// A phone connected: withdraw the offer. True when the error line still
    /// shows the hint, so it should clear too; another error stays.
    pub(super) fn phone_connected(&mut self, error: Option<&str>) -> bool {
        let showing = self.shown(error);
        self.hint = None;
        showing
    }
}

#[cfg(test)]
mod tests {
    use super::ResetOffer;

    const HINT: &str = "Windows still holds phones from the last run";

    #[test]
    fn the_offer_shows_only_beside_its_own_hint() {
        let mut offer = ResetOffer::default();
        assert!(!offer.shown(Some(HINT)), "nothing offered");
        offer.offer(HINT);
        assert!(offer.shown(Some(HINT)));
        assert!(!offer.shown(Some("could not save favorites")), "another error took the line");
        assert!(!offer.shown(None));
        offer.taken();
        assert!(!offer.shown(Some(HINT)));
    }

    #[test]
    fn a_phone_connecting_withdraws_the_offer_and_clears_only_its_hint() {
        let mut offer = ResetOffer::default();
        offer.offer(HINT);
        assert!(offer.phone_connected(Some(HINT)));
        assert!(!offer.shown(Some(HINT)));
        assert!(!offer.phone_connected(Some(HINT)), "already withdrawn");
        offer.offer(HINT);
        assert!(!offer.phone_connected(Some("could not save favorites")), "another error stays");
        assert!(!offer.shown(Some(HINT)));
    }
}
