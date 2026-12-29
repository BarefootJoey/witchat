//! Window chrome: the hairlines under the headers, the people pill, the
//! panel's segmented tabs and tooltips. iOS draws these with a 1 px
//! separator, a capsule and a segmented picker.

use super::p;
use iced::widget::{button, container, rule, scrollable};
use iced::{Background, Border, Color, Shadow, Theme};

/// Fully round at the pill's height.
const PILL_RADIUS: f32 = 10.0;
/// The segmented control's track and its segments, one step tighter.
const SEGMENT_TRACK_RADIUS: f32 = 8.0;
const SEGMENT_RADIUS: f32 = 6.0;
const TOOLTIP_RADIUS: f32 = 6.0;
const SCROLLER_RADIUS: f32 = 4.0;

/// A 1 px separator in the divider color (iOS `Divider`).
pub fn hairline(_theme: &Theme) -> rule::Style {
    rule::Style { color: p().divider, width: 1, radius: 0.0.into(), fill_mode: rule::FillMode::Full }
}

/// The people count in the top bar: a capsule on the card wash.
pub fn count_pill(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(p().card)),
        text_color: None,
        border: Border { color: p().card_border, width: 1.0, radius: PILL_RADIUS.into() },
        shadow: Shadow::default(),
    }
}

/// The track a segmented control's segments sit in.
pub fn segment_bar(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(p().card)),
        text_color: None,
        border: Border { color: p().card_border, width: 1.0, radius: SEGMENT_TRACK_RADIUS.into() },
        shadow: Shadow::default(),
    }
}

/// One segment: the chosen one is filled and bright, the rest bare.
pub fn segment(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme: &Theme, status: button::Status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let bg = match (selected, hovered) {
            (true, _) => p().bg_row_sel,
            (false, true) => p().bg_row,
            (false, false) => Color::TRANSPARENT,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if selected { p().green_soft } else { p().gray },
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: SEGMENT_RADIUS.into() },
            shadow: Shadow::default(),
        }
    }
}

/// A tooltip's box: the sidebar ground with a card edge, so it stands off
/// whatever it covers in both palettes.
pub fn tooltip(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(p().bg_side)),
        text_color: Some(p().green),
        border: Border { color: p().card_border, width: 1.0, radius: TOOLTIP_RADIUS.into() },
        shadow: Shadow::default(),
    }
}

/// A quiet scroll bar: no rail, a card-edge thumb that brightens when
/// pointed at or dragged. iced's own takes the text color, the bright green.
pub fn scrollbar(_theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let active = match status {
        scrollable::Status::Active => false,
        scrollable::Status::Hovered { is_vertical_scrollbar_hovered: v, is_horizontal_scrollbar_hovered: h }
        | scrollable::Status::Dragged { is_vertical_scrollbar_dragged: v, is_horizontal_scrollbar_dragged: h } => {
            v || h
        }
    };
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            color: if active { p().green_dim } else { p().card_border },
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: SCROLLER_RADIUS.into() },
        },
    };
    scrollable::Style { container: container::Style::default(), vertical_rail: rail, horizontal_rail: rail, gap: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hairline_is_one_divider_pixel_across() {
        let line = hairline(&Theme::Dark);
        assert_eq!((line.color, line.width), (p().divider, 1));
        assert!(matches!(line.fill_mode, rule::FillMode::Full));
    }

    #[test]
    fn the_pill_and_the_segment_track_sit_on_the_card_wash() {
        for (style, radius) in [(count_pill(&Theme::Dark), 10.0), (segment_bar(&Theme::Dark), 8.0)] {
            assert_eq!(style.background, Some(Background::Color(p().card)));
            assert_eq!((style.border.color, style.border.width), (p().card_border, 1.0));
            assert_eq!(style.border.radius.top_left, radius);
        }
    }

    #[test]
    fn only_the_chosen_segment_is_filled_and_bright() {
        let chosen = segment(true)(&Theme::Dark, button::Status::Active);
        let other = segment(false)(&Theme::Dark, button::Status::Active);
        let hovered = segment(false)(&Theme::Dark, button::Status::Hovered);
        assert_eq!((chosen.background, chosen.text_color), (Some(Background::Color(p().bg_row_sel)), p().green_soft));
        assert_eq!((other.background, other.text_color), (Some(Background::Color(Color::TRANSPARENT)), p().gray));
        assert_eq!(hovered.background, Some(Background::Color(p().bg_row)));
        assert_eq!(chosen.border.radius.top_left, 6.0);
    }

    #[test]
    fn the_scroll_thumb_is_quiet_until_pointed_at() {
        let idle = scrollbar(&Theme::Dark, scrollable::Status::Active);
        let near = scrollbar(
            &Theme::Dark,
            scrollable::Status::Hovered {
                is_horizontal_scrollbar_hovered: false,
                is_vertical_scrollbar_hovered: false,
            },
        );
        let on = scrollbar(
            &Theme::Dark,
            scrollable::Status::Hovered { is_horizontal_scrollbar_hovered: false, is_vertical_scrollbar_hovered: true },
        );
        let dragged = scrollbar(
            &Theme::Dark,
            scrollable::Status::Dragged { is_horizontal_scrollbar_dragged: true, is_vertical_scrollbar_dragged: false },
        );
        assert_eq!(idle.vertical_rail.scroller.color, p().card_border);
        assert_eq!(near.vertical_rail.scroller.color, p().card_border);
        assert_eq!(on.vertical_rail.scroller.color, p().green_dim);
        assert_eq!(dragged.horizontal_rail.scroller.color, p().green_dim);
        assert!(idle.vertical_rail.background.is_none());
        assert_eq!(idle.vertical_rail.scroller.border.radius.top_left, 4.0);
    }

    #[test]
    fn a_tooltip_box_has_ground_and_an_edge() {
        let tip = tooltip(&Theme::Dark);
        assert_eq!(tip.background, Some(Background::Color(p().bg_side)));
        assert_eq!((tip.border.color, tip.border.width, tip.border.radius.top_left), (p().card_border, 1.0, 6.0));
        assert_eq!(tip.text_color, Some(p().green));
    }
}
