//! Building blocks for iOS-style grouped cards (`ThemedCard`,
//! `ThemedSectionLabel`): a labelled card of rows, a setting row with its
//! control on the right, and whole-width action rows.

use super::Message;
use crate::theme;
use iced::font::Weight;
use iced::widget::{button, column, container, row, text, toggler};
use iced::{Alignment, Element, Font, Length};

/// The switch track height; the knob fills it.
const SWITCH_SIZE: f32 = 18.0;

/// iOS section labels are semibold; Consolas falls back to its bold.
const SEMIBOLD: Font = Font { weight: Weight::Semibold, ..Font::MONOSPACE };

/// A card under its uppercase section label.
pub(super) fn group<'a>(label: &str, rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    column![section_label(label), card(rows)].spacing(6).into()
}

/// iOS `ThemedSectionLabel`: small, semibold, uppercase, secondary color.
pub(super) fn section_label<'a>(label: &str) -> Element<'a, Message> {
    container(text(label.to_uppercase()).size(theme::SECTION_LABEL_SIZE).font(SEMIBOLD).color(theme::p().secondary))
        .padding([0, 4])
        .into()
}

/// iOS `ThemedCard`: rows on a green wash with a one-pixel edge.
pub(super) fn card<'a>(rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    container(column(rows).spacing(theme::CARD_SPACING))
        .padding(theme::CARD_PADDING)
        .width(Length::Fill)
        .style(theme::card)
        .into()
}

/// A label with an optional gray note under it, its control on the right.
pub(super) fn setting_row<'a>(
    label: impl text::IntoFragment<'a>,
    note: Option<String>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut words = column![text(label).size(13)].spacing(2);
    if let Some(note) = note {
        words = words.push(text(note).size(11).color(theme::p().gray));
    }
    row![words.width(Length::Fill), control.into()].spacing(10).align_y(Alignment::Center).into()
}

/// A whole-width row that acts on press; `danger` makes it red (iOS Clear
/// and Block rows).
pub(super) fn action_row<'a>(label: impl Into<String>, danger: bool, press: Message) -> Element<'a, Message> {
    button(text(label.into()).size(13))
        .on_press(press)
        .width(Length::Fill)
        .padding([6, 8])
        .style(theme::card_row(danger))
        .into()
}

/// iOS `Toggle`: flipping it sends `press`, and the app's state decides
/// what it shows next.
pub(super) fn switch<'a>(on: bool, press: Message) -> Element<'a, Message> {
    toggler(on).on_toggle(move |_| press.clone()).size(SWITCH_SIZE).style(theme::switch).into()
}

/// A small outlined button for a row's right side.
pub(super) fn small_button<'a>(label: &'a str, press: Message) -> Element<'a, Message> {
    button(text(label).size(12)).on_press(press).padding([3, 8]).style(theme::accent_button).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_labels_are_semibold_monospace() {
        assert_eq!(SEMIBOLD.weight, Weight::Semibold);
        assert_eq!(SEMIBOLD.family, Font::MONOSPACE.family);
    }
}
