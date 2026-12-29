//! BitChat "matrix" look: terminal green on black (or on white in light
//! mode), monospace. Colors come from [`palette`].

use iced::widget::{button, container, text_input};
use iced::{Background, Border, Color, Shadow, Theme};

mod card;
mod chrome;
mod palette;
pub use card::{
    avatar, card, card_row, close_button, field, float_menu, switch, CARD_PADDING, CARD_SPACING, GROUP_SPACING,
    SECTION_LABEL_SIZE,
};
pub use chrome::{count_pill, hairline, scrollbar, segment, segment_bar, tooltip};
pub use palette::{p, set_dark, wash, Palette};

/// Orange (hue ~30 deg) is reserved for us, so peers never get it.
const RESERVED_HUE: f32 = 30.0;
const RESERVED_DELTA: f32 = 18.0;
const HUE_SLOTS: u32 = 36;

/// Stable per-peer nickname color in the active palette.
pub fn peer_color(seed: &str) -> Color {
    peer_color_in(seed, p())
}

/// Like iOS `MinimalDistancePalette`: the hue comes from the seed, the
/// saturation and brightness from the palette, so a peer keeps its hue
/// across dark and light.
fn peer_color_in(seed: &str, palette: &Palette) -> Color {
    let allowed: Vec<f32> = (0..HUE_SLOTS)
        .map(|i| i as f32 * 360.0 / HUE_SLOTS as f32)
        .filter(|h| (h - RESERVED_HUE).abs() > RESERVED_DELTA)
        .collect();
    let hash = seed.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    let (saturation, brightness) = palette.peer_sb;
    hsb(allowed[hash as usize % allowed.len()], saturation, brightness)
}

fn hsb(hue: f32, saturation: f32, brightness: f32) -> Color {
    let c = brightness * saturation;
    let x = c * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
    let m = brightness - c;
    let (r, g, b) = match (hue / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    Color::from_rgb(r + m, g + m, b + m)
}

/// Iced's own theme, for what it draws unstyled (scrollbars, pickers).
pub fn application() -> Theme {
    let p = p();
    let name = if p.dark { "bitchat-matrix" } else { "bitchat-matrix-light" };
    Theme::custom(
        String::from(name),
        iced::theme::Palette { background: p.bg, text: p.green, primary: p.green, success: p.green, danger: p.alert },
    )
}

pub fn sidebar(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(p().bg_side)),
        text_color: Some(p().green),
        border: Border { color: p().divider, width: 1.0, radius: 0.0.into() },
        shadow: Shadow::default(),
    }
}

pub fn main_pane(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(p().bg)),
        text_color: Some(p().green),
        border: Border::default(),
        shadow: Shadow::default(),
    }
}

pub fn header_bar(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(p().bg_side)),
        text_color: Some(p().green),
        border: Border { color: p().divider, width: 0.0, radius: 0.0.into() },
        shadow: Shadow::default(),
    }
}

/// Unread-count pill on a conversation row.
pub fn badge(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(p().green)),
        text_color: Some(p().bg),
        border: Border { color: p().green, width: 0.0, radius: 8.0.into() },
        shadow: Shadow::default(),
    }
}

/// A notice across the chat, such as Bluetooth off. Black reads on the warn
/// orange of both palettes.
pub fn warn_strip(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(p().warn)),
        text_color: Some(Color::BLACK),
        border: Border::default(),
        shadow: Shadow::default(),
    }
}

/// Drop zone shown while a file is dragged over the window.
pub fn badge_outline(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(p().bg_row)),
        text_color: Some(p().green),
        border: Border { color: p().green, width: 2.0, radius: 12.0.into() },
        shadow: Shadow::default(),
    }
}

pub fn conv_button(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme: &Theme, status: button::Status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let bg = if selected {
            p().bg_row_sel
        } else if hovered {
            p().bg_row
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if selected { p().green_soft } else { p().green },
            border: Border {
                color: if selected { p().green_dim } else { Color::TRANSPARENT },
                width: if selected { 1.0 } else { 0.0 },
                radius: 8.0.into(),
            },
            shadow: Shadow::default(),
        }
    }
}

pub fn accent_button(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(Background::Color(if hovered { p().green_dim } else { p().bg_row })),
        text_color: p().green_soft,
        border: Border { color: p().green_dim, width: 1.0, radius: 8.0.into() },
        shadow: Shadow::default(),
    }
}

pub fn composer(_theme: &Theme, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused);
    text_input::Style {
        background: Background::Color(p().bg_row),
        border: Border { color: if focused { p().green } else { p().green_dim }, width: 1.0, radius: 8.0.into() },
        icon: p().green,
        placeholder: p().muted,
        value: p().green_soft,
        selection: p().green_dim,
    }
}

/// Android bubble geometry and wash: the author's color at 18% fills the
/// bubble and at 38% outlines it; the corner on the speaker's side is
/// tightened into a small tail.
const BUBBLE_FILL_ALPHA: f32 = 0.18;
const BUBBLE_BORDER_ALPHA: f32 = 0.38;
const BUBBLE_CORNER: f32 = 16.0;
const BUBBLE_TAIL: f32 = 4.0;

/// A Bubbles transcript bubble in `author`'s color; body text keeps the
/// theme's own color.
pub fn bubble(author: Color, is_self: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme: &Theme| bubble_style(author, is_self)
}

fn bubble_style(author: Color, is_self: bool) -> container::Style {
    let (bottom_right, bottom_left) = if is_self { (BUBBLE_TAIL, BUBBLE_CORNER) } else { (BUBBLE_CORNER, BUBBLE_TAIL) };
    let radius = iced::border::Radius { top_left: BUBBLE_CORNER, top_right: BUBBLE_CORNER, bottom_right, bottom_left };
    container::Style {
        background: Some(Background::Color(Color { a: BUBBLE_FILL_ALPHA, ..author })),
        text_color: Some(p().green),
        border: Border { color: Color { a: BUBBLE_BORDER_ALPHA, ..author }, width: 1.0, radius },
        shadow: Shadow::default(),
    }
}

/// Payment chip: Cashu / Lightning hand-off, not a chat action.
pub fn chip_button(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(Background::Color(if hovered { p().bg_row_sel } else { p().bg_row })),
        text_color: p().green_soft,
        border: Border { color: p().green_dim, width: 1.0, radius: 12.0.into() },
        shadow: Shadow::default(),
    }
}

pub fn icon_button(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(Background::Color(if hovered { p().bg_row } else { Color::TRANSPARENT })),
        text_color: p().green,
        border: Border::default(),
        shadow: Shadow::default(),
    }
}

/// Inline nickname editor in the header: no box until focused.
pub fn nick_input(_theme: &Theme, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused);
    text_input::Style {
        background: Background::Color(if focused { p().bg_row } else { Color::TRANSPARENT }),
        border: Border {
            color: if focused { p().green_dim } else { Color::TRANSPARENT },
            width: 1.0,
            radius: 4.0.into(),
        },
        icon: p().green,
        placeholder: p().muted,
        value: p().green,
        selection: p().green_dim,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hue_of(c: Color) -> f32 {
        let max = c.r.max(c.g).max(c.b);
        let min = c.r.min(c.g).min(c.b);
        let d = max - min;
        let h = if max == c.r {
            60.0 * (((c.g - c.b) / d) % 6.0)
        } else if max == c.g {
            60.0 * ((c.b - c.r) / d + 2.0)
        } else {
            60.0 * ((c.r - c.g) / d + 4.0)
        };
        (h + 360.0) % 360.0
    }

    #[test]
    fn peer_colors_are_stable_and_never_orange() {
        assert_eq!(peer_color("aabbccddeeff0011"), peer_color("aabbccddeeff0011"));
        for i in 0..500 {
            let hue = hue_of(peer_color(&format!("peer{i}")));
            assert!((hue - RESERVED_HUE).abs() > RESERVED_DELTA, "hue {hue}");
        }
    }

    #[test]
    fn a_bubble_washes_in_its_author_color_with_the_tail_on_their_side() {
        let author = Color::from_rgb(0.2, 0.4, 0.9);
        let ours = bubble_style(author, true);
        let theirs = bubble_style(author, false);
        assert_eq!(ours.background, Some(Background::Color(Color { a: 0.18, ..author })));
        assert_eq!(ours.border.color, Color { a: 0.38, ..author });
        assert_eq!((ours.border.radius.bottom_right, ours.border.radius.bottom_left), (4.0, 16.0));
        assert_eq!((theirs.border.radius.bottom_right, theirs.border.radius.bottom_left), (16.0, 4.0));
        assert_eq!(theirs.border.radius.top_left, 16.0);
    }

    #[test]
    fn a_peer_keeps_its_hue_and_darkens_on_white() {
        let (dark, light) = (peer_color_in("peer7", &palette::DARK), peer_color_in("peer7", &palette::LIGHT));
        assert!((hue_of(dark) - hue_of(light)).abs() < 1.0);
        assert!(light.r.max(light.g).max(light.b) < dark.r.max(dark.g).max(dark.b));
    }
}
