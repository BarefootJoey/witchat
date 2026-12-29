//! The matrix palette in its dark and light forms (iOS `ThemePalette.matrix`:
//! black and system green in dark; white and dark green in light).
//!
//! The active palette is process-wide UI state: the GUI thread picks it
//! when the user's choice or the system scheme changes, and widgets read
//! it while they draw, so no view or style function needs it passed in.

use iced::Color;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub green: Color,
    pub green_dim: Color,
    pub green_soft: Color,
    pub muted: Color,
    pub bg: Color,
    pub bg_side: Color,
    pub bg_row: Color,
    pub bg_row_sel: Color,
    pub divider: Color,
    pub alert: Color,
    pub warn: Color,
    /// BitChat marks our own lines and the unread envelope in system orange.
    pub orange: Color,
    pub gray: Color,
    pub gold: Color,
    pub verified: Color,
    /// iOS draws vouched as the verified seal, unfilled; ours is the same mark, dimmed.
    pub vouched: Color,
    /// Location channels; iOS tints them blue.
    pub geo: Color,
    /// Route mark for Bluetooth and the mesh (iOS `accentBlue`).
    pub mesh: Color,
    /// Route mark for Nostr relays (iOS tints them purple).
    pub nostr: Color,
    /// iOS `cardBackground`: the green washed over the ground (10% dark, 7%
    /// light). Every wash role is mixed by [`wash`] and drawn opaque.
    pub card: Color,
    /// iOS `cardBorder`: the green at 25% dark, one pixel wide. Light uses
    /// 30% (iOS 18%), which the contrast test needs on white.
    pub card_border: Color,
    /// iOS `secondary` for section labels: the green at 80% in dark. On
    /// white 80% falls under 4.5:1 on a card, so light keeps the full green.
    pub secondary: Color,
    /// Peer nickname saturation and brightness (iOS `Color(peerSeed:isDark:)`
    /// bases: 0.80/0.75 dark, 0.70/0.45 light).
    pub peer_sb: (f32, f32),
}

/// `top` at `alpha` over `ground`, mixed in sRGB as iOS mixes it. iced
/// blends a translucent fill in linear light, which shows a 10% green on
/// black about three times as bright and thins a pale edge on white, so
/// washes are mixed here and drawn opaque.
pub const fn wash(top: Color, alpha: f32, ground: Color) -> Color {
    let keep = 1.0 - alpha;
    Color {
        r: top.r * alpha + ground.r * keep,
        g: top.g * alpha + ground.g * keep,
        b: top.b * alpha + ground.b * keep,
        a: 1.0,
    }
}

const DARK_GREEN: Color = Color::from_rgb(0.196, 0.843, 0.294);
const DARK_CARD: Color = wash(DARK_GREEN, 0.10, Color::BLACK);
const LIGHT_GREEN: Color = Color::from_rgb(0.0, 0.48, 0.0);

pub const DARK: Palette = Palette {
    dark: true,
    green: DARK_GREEN,
    green_dim: Color::from_rgb(0.12, 0.45, 0.18),
    green_soft: Color::from_rgb(0.55, 0.90, 0.60),
    muted: Color::from_rgb(0.35, 0.55, 0.38),
    bg: Color::BLACK,
    bg_side: Color::from_rgb(0.02, 0.04, 0.02),
    bg_row: Color::from_rgb(0.05, 0.09, 0.05),
    bg_row_sel: Color::from_rgb(0.07, 0.16, 0.08),
    divider: Color::from_rgb(0.12, 0.22, 0.12),
    alert: Color::from_rgb(0.85, 0.22, 0.18),
    warn: Color::from_rgb(1.0, 0.62, 0.04),
    orange: Color::from_rgb(1.0, 0.584, 0.0),
    gray: Color::from_rgba(0.56, 0.56, 0.58, 0.7),
    gold: Color::from_rgb(1.0, 0.80, 0.0),
    verified: Color::from_rgb(0.25, 0.60, 1.0),
    vouched: Color::from_rgba(0.25, 0.60, 1.0, 0.5),
    geo: Color::from_rgb(0.40, 0.70, 1.0),
    mesh: Color::from_rgb(0.30, 0.62, 1.0),
    nostr: Color::from_rgb(0.84, 0.46, 0.96),
    card: DARK_CARD,
    card_border: wash(DARK_GREEN, 0.25, Color::BLACK),
    secondary: wash(DARK_GREEN, 0.80, DARK_CARD),
    peer_sb: (0.80, 0.75),
};

/// Each role keeps its meaning on white: text and accents darken to stay
/// readable, grounds and hovers become pale green tints. Green is iOS's
/// `rgb(0, 0.5, 0)` a shade darker, so it reads at WCAG AA (4.5:1) on the
/// selected row too.
pub const LIGHT: Palette = Palette {
    dark: false,
    green: LIGHT_GREEN,
    green_dim: Color::from_rgb(0.62, 0.80, 0.64),
    green_soft: Color::from_rgb(0.0, 0.36, 0.04),
    muted: Color::from_rgb(0.40, 0.55, 0.42),
    bg: Color::WHITE,
    bg_side: Color::from_rgb(0.96, 0.98, 0.96),
    bg_row: Color::from_rgb(0.91, 0.96, 0.91),
    bg_row_sel: Color::from_rgb(0.86, 0.94, 0.87),
    divider: Color::from_rgb(0.85, 0.90, 0.85),
    alert: Color::from_rgb(0.75, 0.1, 0.1),
    warn: Color::from_rgb(0.78, 0.42, 0.0),
    // Burnt orange: iOS's light orange measured 2.4:1 on the selected row,
    // and our own nickname and keys are body text.
    orange: Color::from_rgb(0.66, 0.30, 0.0),
    gray: Color::from_rgba(0.40, 0.40, 0.43, 0.85),
    gold: Color::from_rgb(0.70, 0.52, 0.0),
    verified: Color::from_rgb(0.0, 0.478, 1.0),
    vouched: Color::from_rgba(0.0, 0.478, 1.0, 0.5),
    geo: Color::from_rgb(0.0, 0.42, 0.85),
    mesh: Color::from_rgb(0.0, 0.40, 0.82),
    nostr: Color::from_rgb(0.58, 0.16, 0.70),
    card: wash(LIGHT_GREEN, 0.07, Color::WHITE),
    card_border: wash(LIGHT_GREEN, 0.30, Color::WHITE),
    secondary: LIGHT_GREEN,
    peer_sb: (0.70, 0.45),
};

/// Dark until the GUI says otherwise, as witchat has always looked.
static DARK_ACTIVE: AtomicBool = AtomicBool::new(true);

/// The palette widgets draw with now.
pub fn p() -> &'static Palette {
    if DARK_ACTIVE.load(Ordering::Relaxed) {
        &DARK
    } else {
        &LIGHT
    }
}

/// Switches every widget to the dark or light palette from the next draw.
pub fn set_dark(dark: bool) {
    DARK_ACTIVE.store(dark, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG relative luminance.
    fn luminance(c: Color) -> f32 {
        let lin = |v: f32| if v <= 0.039_28 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    fn contrast(a: Color, b: Color) -> f32 {
        let (hi, lo) = (luminance(a).max(luminance(b)), luminance(a).min(luminance(b)));
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn body_text_is_readable_on_both_grounds() {
        for p in [DARK, LIGHT] {
            // WCAG AA: 4.5 for body text; 3 for short labels and marks
            // (alert is "urgent" and the wipe button, never a paragraph).
            let roles = [
                ("green", p.green, 4.5),
                ("green_soft", p.green_soft, 4.5),
                ("alert", p.alert, 3.0),
                ("mesh", p.mesh, 4.5),
                ("nostr", p.nostr, 4.5),
                ("orange", p.orange, 4.5),
            ];
            for (name, fg, least) in roles {
                for bg in [p.bg, p.bg_side, p.bg_row, p.bg_row_sel] {
                    let ratio = contrast(fg, bg);
                    assert!(ratio >= least, "{name} on {bg:?} in dark={}: {ratio:.2}", p.dark);
                }
            }
        }
    }

    /// `top` drawn over an opaque `ground`, mixed in sRGB.
    fn over(top: Color, ground: Color) -> Color {
        let mix = |t: f32, g: f32| t * top.a + g * (1.0 - top.a);
        Color::from_rgb(mix(top.r, ground.r), mix(top.g, ground.g), mix(top.b, ground.b))
    }

    #[test]
    fn text_on_a_card_stays_readable_and_its_edge_shows() {
        for p in [DARK, LIGHT] {
            for ground in [p.bg, p.bg_side] {
                let card = over(p.card, ground);
                for (name, fg, least) in [
                    ("green", p.green, 4.5),
                    ("green_soft", p.green_soft, 4.5),
                    ("alert", p.alert, 3.0),
                    ("orange", p.orange, 4.5),
                ] {
                    let ratio = contrast(fg, card);
                    assert!(ratio >= least, "{name} on a card in dark={}: {ratio:.2}", p.dark);
                }
                let label = contrast(over(p.secondary, card), card);
                assert!(label >= 4.5, "section label in dark={}: {label:.2}", p.dark);
                // The card must read as a card: its edge stands off the fill (light
                // at the iOS 18% measured 1.18 and all but vanished on screen).
                let edge = contrast(over(p.card_border, ground), card);
                assert!(edge > 1.3, "card edge in dark={}: {edge:.2}", p.dark);
            }
        }
    }

    #[test]
    fn washes_are_mixed_in_srgb_and_drawn_opaque() {
        let mixed = wash(Color::from_rgb(1.0, 0.5, 0.25), 0.2, Color::from_rgb(0.5, 0.5, 1.0));
        let want = [0.6, 0.5, 0.85, 1.0];
        for (got, want) in [mixed.r, mixed.g, mixed.b, mixed.a].into_iter().zip(want) {
            assert!((got - want).abs() < 1e-6, "{mixed:?}");
        }
        for p in [DARK, LIGHT] {
            for (name, role) in [("card", p.card), ("card_border", p.card_border), ("secondary", p.secondary)] {
                assert_eq!(role.a, 1.0, "{name} in dark={} would blend in linear light", p.dark);
            }
        }
        assert!((DARK.card.g - 0.0843).abs() < 1e-4, "{:?}", DARK.card);
    }

    #[test]
    fn the_warn_strip_reads_black_on_orange() {
        for p in [DARK, LIGHT] {
            let ratio = contrast(Color::BLACK, p.warn);
            assert!(ratio >= 4.5, "black on warn in dark={}: {ratio:.2}", p.dark);
        }
    }

    #[test]
    fn each_palette_says_which_it_is() {
        for p in [DARK, LIGHT] {
            assert_eq!(p.dark, luminance(p.bg) < 0.5, "dark={}", p.dark);
        }
    }
}
