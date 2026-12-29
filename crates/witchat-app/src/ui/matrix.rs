//! The Matrix transcript, the terminal stream witchat has always drawn:
//! `<@nick> body [stamp]`, left-aligned, color only on names and links
//! (iOS `ChatMessageFormatter`). [`LineParts`] is what both transcript
//! styles lay out.

use super::thread::{attachment, payment_chips, rich};
use super::Message;
use crate::inbox::Media;
use iced::widget::text::Span;
use iced::widget::{column, row, span};
use iced::{Alignment, Color, Element, Font};

/// Matrix lines indent chips and attachments under the text.
const MATRIX_INDENT: f32 = 24.0;

/// The pieces of a chat line both transcript styles lay out.
pub(super) struct LineParts {
    pub is_self: bool,
    pub name: String,
    pub color: Color,
    pub font: Font,
    /// Body text; empty for a voice note or a payment alone.
    pub body: Vec<Span<'static, Message>>,
    /// Timestamp and delivery status.
    pub tail: Vec<Span<'static, Message>>,
    /// A voice note's player and folder link, in place of a body.
    pub voice: Option<(Element<'static, Message>, Element<'static, Message>)>,
    /// The line text, for payment chips.
    pub chips: Option<String>,
    pub attachment: Option<Media>,
}

/// `<@nick> body [stamp]`, chips and attachments indented beneath.
pub(super) fn matrix_row(parts: LineParts) -> Element<'static, Message> {
    let nick = span(format!("<@{}> ", parts.name)).color(parts.color).font(parts.font);
    if let Some((play, reveal)) = parts.voice {
        return row![rich(vec![nick]).size(15), play, rich(parts.tail).size(15), reveal]
            .spacing(8)
            .align_y(Alignment::Center)
            .into();
    }
    let mut spans = vec![nick];
    spans.extend(parts.body);
    spans.extend(parts.tail);
    let header = rich(spans).size(15);
    let chips = parts.chips.as_deref().and_then(|content| payment_chips(content, MATRIX_INDENT));
    let attachment = parts.attachment.as_ref().map(|media| attachment(media, MATRIX_INDENT));
    if chips.is_none() && attachment.is_none() {
        return header.into();
    }
    column![header].push_maybe(chips).push_maybe(attachment).spacing(4).into()
}
