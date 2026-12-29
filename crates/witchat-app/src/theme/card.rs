//! iOS `ThemedCard` and its rows: a green-washed panel with a one-pixel
//! edge, grouped under an uppercase section label. Contact card and
//! settings share these so the look is set in one place.

use super::{p, wash};
use iced::widget::{button, container, text_input, toggler};
use iced::{Background, Border, Color, Shadow, Theme};

/// iOS matrix `cardRadius`.
pub const CARD_RADIUS: f32 = 8.0;
/// iOS `ThemedCard` padding and row spacing.
pub const CARD_PADDING: u16 = 14;
pub const CARD_SPACING: f32 = 10.0;
/// Between one labelled card and the next (iOS `List` section spacing).
pub const GROUP_SPACING: f32 = 16.0;
/// A 40 px circle, washed like a bubble (18% fill, 38% edge).
const AVATAR_RADIUS: f32 = 20.0;
const AVATAR_FILL_ALPHA: f32 = 0.18;
const AVATAR_EDGE_ALPHA: f32 = 0.38;
/// iOS `ThemedSectionLabel` size (semibold, secondary color).
pub const SECTION_LABEL_SIZE: f32 = 11.0;
/// Round enough to read as a circle behind a one-glyph button.
const CLOSE_RADIUS: f32 = 14.0;

pub fn card(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(p().card)),
        text_color: Some(p().green),
        border: Border { color: p().card_border, width: 1.0, radius: CARD_RADIUS.into() },
        shadow: Shadow::default(),
    }
}

/// A right-click menu floating over the window: opaque, edged like a
/// card, with a soft shadow so it reads as above the page.
pub fn float_menu(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(p().bg_side)),
        text_color: Some(p().green),
        border: Border { color: p().card_border, width: 1.0, radius: CARD_RADIUS.into() },
        shadow: Shadow {
            color: Color { a: 0.45, ..Color::BLACK },
            offset: iced::Vector::new(0.0, 4.0),
            blur_radius: 14.0,
        },
    }
}

/// iOS's round avatar: the peer's color washed and edged as a bubble is,
/// mixed over the card it sits on.
pub fn avatar(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme: &Theme| container::Style {
        background: Some(Background::Color(wash(color, AVATAR_FILL_ALPHA, p().card))),
        text_color: Some(color),
        border: Border { color: wash(color, AVATAR_EDGE_ALPHA, p().card), width: 1.0, radius: AVATAR_RADIUS.into() },
        shadow: Shadow::default(),
    }
}

/// A text field that always shows its box (unlike the header's nickname),
/// so it reads as something to type in.
pub fn field(_theme: &Theme, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused);
    text_input::Style {
        background: Background::Color(p().bg),
        border: Border { color: if focused { p().green } else { p().card_border }, width: 1.0, radius: 6.0.into() },
        icon: p().green,
        placeholder: p().muted,
        value: p().green_soft,
        selection: p().green_dim,
    }
}

/// A whole-width row inside a card; `danger` rows are red (iOS Clear and Block).
pub fn card_row(danger: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme: &Theme, status: button::Status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if hovered { p().bg_row_sel } else { Color::TRANSPARENT })),
            text_color: if danger { p().alert } else { p().green },
            border: Border { radius: 6.0.into(), ..Border::default() },
            shadow: Shadow::default(),
        }
    }
}

/// A bare glyph button (iOS `xmark` in a sheet header): gray, with no fill
/// until hovered, so it does not outweigh the title beside it.
pub fn close_button(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(Background::Color(if hovered { p().bg_row_sel } else { Color::TRANSPARENT })),
        text_color: if hovered { p().green } else { p().gray },
        border: Border { radius: CLOSE_RADIUS.into(), ..Border::default() },
        shadow: Shadow::default(),
    }
}

/// iOS `Toggle` in the matrix green: filled when on, outlined with a gray
/// knob when off (a green knob read as on in light mode).
pub fn switch(_theme: &Theme, status: toggler::Status) -> toggler::Style {
    let (on, hovered) = match status {
        toggler::Status::Active { is_toggled } => (is_toggled, false),
        toggler::Status::Hovered { is_toggled } => (is_toggled, true),
        toggler::Status::Disabled => (false, false),
    };
    toggler::Style {
        background: if on { p().green } else { p().bg_row },
        background_border_width: 1.0,
        background_border_color: if on || hovered { p().green } else { p().card_border },
        foreground: if on { p().bg } else { p().gray },
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_washed_green_with_a_one_pixel_edge() {
        let style = card(&Theme::Dark);
        assert_eq!(style.background, Some(Background::Color(p().card)));
        assert_eq!((style.border.color, style.border.width), (p().card_border, 1.0));
        assert_eq!(style.border.radius.top_left, CARD_RADIUS);
    }

    #[test]
    fn an_avatar_is_a_circle_washed_in_their_color() {
        let color = Color::from_rgb(0.2, 0.4, 0.9);
        let style = avatar(color)(&Theme::Dark);
        assert_eq!(style.background, Some(Background::Color(wash(color, 0.18, p().card))));
        assert_eq!((style.border.color, style.border.width), (wash(color, 0.38, p().card), 1.0));
        assert_eq!(style.border.radius.top_left, 20.0);
        assert_eq!(style.text_color, Some(color));
    }

    #[test]
    fn danger_rows_are_red_and_rows_light_up_on_hover() {
        let red = card_row(true)(&Theme::Dark, button::Status::Active);
        let plain = card_row(false)(&Theme::Dark, button::Status::Active);
        let hovered = card_row(false)(&Theme::Dark, button::Status::Hovered);
        assert_eq!(red.text_color, p().alert);
        assert_eq!(red.border.radius.top_left, 6.0);
        assert_eq!(plain.text_color, p().green);
        assert_eq!(plain.background, Some(Background::Color(Color::TRANSPARENT)));
        assert_eq!(hovered.background, Some(Background::Color(p().bg_row_sel)));
    }

    #[test]
    fn a_close_button_is_bare_and_gray_until_hovered() {
        let idle = close_button(&Theme::Dark, button::Status::Active);
        let hovered = close_button(&Theme::Dark, button::Status::Hovered);
        assert_eq!(idle.background, Some(Background::Color(Color::TRANSPARENT)));
        assert_eq!(idle.text_color, p().gray);
        assert_eq!(hovered.background, Some(Background::Color(p().bg_row_sel)));
        assert_eq!(hovered.text_color, p().green);
        assert_eq!(idle.border.radius.top_left, 14.0);
    }

    #[test]
    fn the_field_box_shows_before_focus_and_brightens_on_it() {
        let idle = field(&Theme::Dark, text_input::Status::Active);
        let focused = field(&Theme::Dark, text_input::Status::Focused);
        assert_eq!(idle.border.color, p().card_border);
        assert_eq!(focused.border.color, p().green);
        assert_eq!(idle.border.width, 1.0);
    }

    #[test]
    fn the_switch_fills_when_on() {
        let on = switch(&Theme::Dark, toggler::Status::Active { is_toggled: true });
        let off = switch(&Theme::Dark, toggler::Status::Active { is_toggled: false });
        let hover_off = switch(&Theme::Dark, toggler::Status::Hovered { is_toggled: false });
        assert_eq!((on.background, on.foreground), (p().green, p().bg));
        assert_eq!((off.background, off.background_border_color), (p().bg_row, p().card_border));
        assert_eq!(off.foreground, p().gray);
        assert_eq!(hover_off.background_border_color, p().green);
    }
}
