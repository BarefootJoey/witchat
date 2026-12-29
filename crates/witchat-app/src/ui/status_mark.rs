//! The mark after our own line: upload progress, a file's outcome (#11), or
//! a private line's delivery. Kept apart from the view so it can be tested.

use crate::inbox::Sending;
use crate::mesh_worker::Delivery;
use crate::outbound::{queued_label, Queued};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Gray,
    Alert,
    GreenDim,
    Green,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Mark {
    pub(super) text: String,
    pub(super) tone: Tone,
    /// Delivery marks use the symbol font for ✓.
    pub(super) symbol: bool,
}

fn mark(text: impl Into<String>, tone: Tone, symbol: bool) -> Option<Mark> {
    Some(Mark { text: text.into(), tone, symbol })
}

/// `sending` and `delivery` are the inbox's state for this line; `sending`
/// is ignored for someone else's line.
pub(super) fn status_mark(
    is_self: bool,
    is_private: bool,
    sending: Option<Sending>,
    delivery: Option<Delivery>,
) -> Option<Mark> {
    if !is_self {
        return None;
    }
    match sending {
        Some(Sending::Percent(percent)) => return mark(format!(" sending {percent}%"), Tone::Gray, false),
        Some(Sending::Done(queued @ (Queued::Partly | Queued::None))) => {
            return mark(format!(" ! {}", queued_label(queued)), Tone::Alert, false);
        }
        Some(Sending::Done(Queued::All)) if !is_private => return mark(" sent", Tone::GreenDim, false),
        _ => {}
    }
    if !is_private {
        return None;
    }
    let (text, tone) = match delivery {
        Some(Delivery::Read) => (" ✓✓", Tone::Green),
        Some(Delivery::Delivered) => (" ✓", Tone::GreenDim),
        Some(Delivery::Failed) => (" ! not delivered", Tone::Alert),
        Some(Delivery::Queued) => (" · queued until they're back", Tone::Gray),
        Some(Delivery::Couriered { forward_secret: true }) => (" · with couriers, forward secret", Tone::Gray),
        Some(Delivery::Couriered { forward_secret: false }) => (" · with couriers", Tone::Gray),
        None => (" ·", Tone::Gray),
    };
    mark(text, tone, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn public(sending: Option<Sending>) -> Option<Mark> {
        status_mark(true, false, sending, None)
    }

    #[test]
    fn a_public_file_line_ends_sent_partly_sent_or_not_sent() {
        let sent = public(Some(Sending::Done(Queued::All))).unwrap();
        assert_eq!((sent.text.as_str(), sent.tone), (" sent", Tone::GreenDim));
        let partly = public(Some(Sending::Done(Queued::Partly))).unwrap();
        assert!(partly.text.starts_with(" ! partly sent"), "{}", partly.text);
        assert_eq!(partly.tone, Tone::Alert);
        let none = public(Some(Sending::Done(Queued::None))).unwrap();
        assert!(none.text.starts_with(" ! not sent"), "{}", none.text);
        assert_eq!(none.tone, Tone::Alert);
        let going = public(Some(Sending::Percent(40))).unwrap();
        assert_eq!((going.text.as_str(), going.tone), (" sending 40%", Tone::Gray));
        assert!(!sent.symbol && !partly.symbol && !none.symbol && !going.symbol);
        assert_eq!(public(None), None, "a plain public line has no mark");
    }

    #[test]
    fn someone_elses_line_has_no_mark() {
        assert_eq!(status_mark(false, false, Some(Sending::Done(Queued::None)), None), None);
        assert_eq!(status_mark(false, true, None, Some(Delivery::Read)), None);
    }

    #[test]
    fn a_private_line_shows_delivery_and_a_failed_file_still_says_so() {
        let private = |sending, delivery| status_mark(true, true, sending, delivery).unwrap();
        let read = private(None, Some(Delivery::Read));
        assert_eq!((read.text.as_str(), read.tone, read.symbol), (" ✓✓", Tone::Green, true));
        assert_eq!(private(None, Some(Delivery::Delivered)).tone, Tone::GreenDim);
        assert_eq!(private(None, Some(Delivery::Failed)).tone, Tone::Alert);
        assert_eq!(private(None, None).text, " ·");
        let fs = private(None, Some(Delivery::Couriered { forward_secret: true }));
        assert_eq!(fs.text, " · with couriers, forward secret");
        assert_eq!(private(None, Some(Delivery::Couriered { forward_secret: false })).text, " · with couriers");
        assert_eq!(private(None, Some(Delivery::Queued)).text, " · queued until they're back");
        let done = private(Some(Sending::Done(Queued::All)), Some(Delivery::Delivered));
        assert_eq!(done.text, " ✓", "a whole private file shows its delivery, not \"sent\"");
        let partly = private(Some(Sending::Done(Queued::Partly)), Some(Delivery::Delivered));
        assert!(partly.text.starts_with(" ! partly sent"));
    }
}
