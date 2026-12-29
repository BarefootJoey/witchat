//! Header building blocks: bare glyph buttons with a hover hint (iOS
//! toolbar icons and `.help`), the hint itself, and the people pill.

use super::view::SYMBOL;
use super::Message;
use crate::theme;
use iced::alignment::Horizontal;
use iced::widget::{button, container, text, tooltip};
use iced::{Color, Element};

/// Wide enough for "999 people" at the pill's size, so the header does not
/// shift as people come and go.
pub(super) const PILL_WIDTH: f32 = 96.0;
const PILL_TEXT_SIZE: f32 = 12.0;
const PILL_PADDING: [u16; 2] = [2, 8];
/// Consolas advances about 0.55 em per glyph.
#[cfg(test)]
const MONO_ADVANCE: f32 = 0.55;

/// A hover hint in a boxed tooltip.
pub(super) fn tip<'a>(
    content: impl Into<Element<'a, Message>>,
    hint: impl Into<String>,
    position: tooltip::Position,
) -> Element<'a, Message> {
    tooltip(content, text(hint.into()).size(11), position).gap(4).padding(6).style(theme::tooltip).into()
}

/// A bare glyph button that says what it does on hover.
pub(super) fn icon<'a>(
    glyph: impl Into<String>,
    color: Color,
    hint: impl Into<String>,
    press: Message,
) -> Element<'a, Message> {
    let glyph = button(text(glyph.into()).size(15).font(SYMBOL).color(color))
        .on_press(press)
        .padding([2, 6])
        .style(theme::icon_button);
    tip(glyph, hint, tooltip::Position::Bottom)
}

/// "1 person", "3 people".
pub(super) fn people_label(n: usize) -> String {
    format!("{n} {}", if n == 1 { "person" } else { "people" })
}

/// Green with someone in it, gray when alone.
fn people_color(n: usize) -> Color {
    if n > 0 {
        theme::p().green
    } else {
        theme::p().gray
    }
}

/// The people count as a fixed-width capsule.
pub(super) fn people_pill<'a>(n: usize) -> Element<'a, Message> {
    container(text(people_label(n)).size(PILL_TEXT_SIZE).color(people_color(n)))
        .padding(PILL_PADDING)
        .width(PILL_WIDTH)
        .align_x(Horizontal::Center)
        .style(theme::count_pill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_person_and_many_people() {
        assert_eq!(people_label(0), "0 people");
        assert_eq!(people_label(1), "1 person");
        assert_eq!(people_label(2), "2 people");
    }

    #[test]
    fn the_count_is_green_only_with_someone_in_it() {
        assert_eq!(people_color(0), theme::p().gray);
        assert_eq!(people_color(1), theme::p().green);
        assert_ne!(theme::p().gray, theme::p().green);
    }

    #[test]
    fn the_pill_fits_three_digits_of_people() {
        let text = people_label(999).chars().count() as f32 * PILL_TEXT_SIZE * MONO_ADVANCE;
        let sides = 2.0 * f32::from(PILL_PADDING[1]);
        assert!(text + sides <= PILL_WIDTH, "{text} + {sides} > {PILL_WIDTH}");
    }
}
