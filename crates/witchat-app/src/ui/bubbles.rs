//! The Bubbles transcript (Android `ChatUiMode.Bubbles`): the messenger
//! layout and nothing else. Our lines sit on the right, everyone else's on
//! the left, each bubble washed with its author's color; the sender's name
//! heads the first bubble of a run and never shows on ours. Colors, fonts
//! and every other surface stay as the theme draws them.

use super::matrix::LineParts;
use super::thread::{attachment, payment_chips, rich};
use super::Message;
use crate::inbox::Entry;
use crate::theme;
use iced::widget::{column, container, row, text, Space};
use iced::{Alignment, Element, Length};

/// A bubble never grows past this share of the pane, so long lines wrap.
const MAX_WIDTH_SHARE: f32 = 0.80;
/// Narrowest cap, so a tiny window still shows words, not letters.
const MIN_WIDTH: f32 = 160.0;

/// The widest a bubble may be in a transcript `width` wide.
pub(super) fn max_width(width: f32) -> f32 {
    (width * MAX_WIDTH_SHARE).max(MIN_WIDTH)
}

/// Who wrote a line, for runs: None for system lines, which break a run.
fn author(entry: &Entry) -> Option<(bool, &str)> {
    if entry.system {
        return None;
    }
    let line = &entry.line;
    Some((line.is_self, line.peer_id.as_ref().map_or(line.from.as_str(), |p| p.hex.as_str())))
}

/// Whether `entry` heads a run of one author's bubbles: the first line, the
/// first after a day break or a system line, or a new author.
pub(super) fn starts_run(previous: Option<&Entry>, entry: &Entry, day_break: bool) -> bool {
    day_break || previous.and_then(author) != author(entry)
}

/// One chat line as a bubble, pushed to its side.
pub(super) fn bubble_row(parts: LineParts, show_name: bool, max_width: f32) -> Element<'static, Message> {
    let mut inner = column![].spacing(2);
    if show_name && !parts.is_self {
        inner = inner.push(text(format!("@{}", parts.name)).size(12).font(parts.font).color(parts.color));
    }
    if let Some((play, reveal)) = parts.voice {
        inner = inner.push(row![play, rich(parts.tail).size(15), reveal].spacing(8).align_y(Alignment::Center));
    } else {
        let mut spans = parts.body;
        spans.extend(parts.tail);
        inner = inner.push(rich(spans).size(15));
        inner = inner.push_maybe(parts.chips.as_deref().and_then(|content| payment_chips(content, 0.0)));
        inner = inner.push_maybe(parts.attachment.as_ref().map(|media| attachment(media, 0.0)));
    }
    let bubble = container(inner.spacing(4))
        .padding([8, 12])
        .max_width(max_width)
        .style(theme::bubble(parts.color, parts.is_self));
    let space = Space::with_width(Length::Fill);
    if parts.is_self {
        row![space, bubble].into()
    } else {
        row![bubble, space].into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::Conversation;
    use witchat_core::ChatLine;

    fn entry(from: &str, is_self: bool, system: bool) -> Entry {
        Entry {
            conv: Conversation::Mesh,
            line: ChatLine {
                id: "1".into(),
                from: from.into(),
                peer_id: None,
                content: "hi".into(),
                timestamp_ms: 1,
                is_self,
                is_private: false,
            },
            system,
            media: None,
        }
    }

    #[test]
    fn a_name_heads_each_run_of_one_author() {
        let (amy, bob, me, sys) = (
            entry("amy", false, false),
            entry("bob", false, false),
            entry("me", true, false),
            entry("amy", false, true),
        );
        assert!(starts_run(None, &amy, false), "first line");
        assert!(!starts_run(Some(&amy), &amy, false), "amy again");
        assert!(starts_run(Some(&amy), &bob, false), "new author");
        assert!(starts_run(Some(&amy), &amy, true), "after a day break");
        assert!(starts_run(Some(&sys), &amy, false), "after a system line, even one naming amy");
        assert!(starts_run(Some(&me), &entry("me", false, false), false), "a peer named like us is not us");
    }

    #[test]
    fn bubbles_cap_at_four_fifths_but_keep_room_for_words() {
        assert_eq!(max_width(1000.0), 800.0);
        assert_eq!(max_width(100.0), MIN_WIDTH);
    }
}
