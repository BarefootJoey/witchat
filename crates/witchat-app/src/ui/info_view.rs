//! The info tab of the app sheet (iOS `AppInfoView`): features, symbols,
//! privacy, how to use and about, each in its own card.

use super::cards::group;
use super::panel::setting;
use super::view::SYMBOL;
use super::Message;
use crate::theme;
use iced::widget::text::Span;
use iced::widget::{column, container, rich_text, row, span, text};
use iced::{Alignment, Element};

pub(super) fn info_tab() -> Element<'static, Message> {
    let features = FEATURES.iter().map(|(title, about)| setting(title, about, None)).collect();
    let symbols = symbols()
        .into_iter()
        .map(|(glyph, color, about)| {
            row![
                container(text(glyph).size(14).font(SYMBOL).color(color)).width(44),
                text(about).size(13).color(theme::p().green_soft),
            ]
            .align_y(Alignment::Center)
            .into()
        })
        .collect();
    let privacy = PRIVACY.iter().map(|(title, about)| setting(title, about, None)).collect();
    let how_to =
        HOW_TO.iter().map(|line| text(format!("• {line}")).size(13).color(theme::p().green_soft).into()).collect();
    let about = about();
    column![
        group("features", features),
        group("symbols", symbols),
        group("privacy", privacy),
        group("how to use", how_to),
        group("about", vec![about]),
    ]
    .spacing(theme::GROUP_SPACING)
    .into()
}

/// Where to look for a newer witchat. Witchat never checks by itself (no
/// network call); the link opens only when clicked.
const RELEASES_URL: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");

fn about() -> Element<'static, Message> {
    let gray = |s: &'static str| -> Span<'static, Message> { span(s).color(theme::p().gray) };
    rich_text([
        gray(concat!(
            "witchat ",
            env!("CARGO_PKG_VERSION"),
            " · MIT license · an independent client, not affiliated with the official bitchat apps. ",
            "witchat never checks for updates itself; compare this version with the ",
        )),
        span("latest release").color(theme::p().green).underline(true).link(Message::OpenUrl(RELEASES_URL.to_string())),
        gray("."),
    ])
    .size(12)
    .wrapping(text::Wrapping::Word)
    .into()
}

const FEATURES: &[(&str, &str)] = &[
    ("offline communication", "works without internet using Bluetooth low energy"),
    ("end-to-end encryption", "private messages encrypted with the noise protocol"),
    ("extended range", "messages can relay through other peers on the mesh"),
    ("mentions", "use @nickname to notify specific people; Tab completes the name"),
    ("favorites", "mutual favorites can message over nostr when out of range"),
    ("local channels", "geohash channels to chat with people in nearby regions over decentralized relays"),
    ("voice and files", "voice notes, photos and PDFs over the mesh, encrypted in private chats"),
    (
        "payments",
        "cashu tokens and lightning invoices travel as chat; tap a chip to open a wallet. witchat is not a wallet",
    ),
];

const IDENTITY_NOTE: &str = if cfg!(windows) {
    "your identity is a keypair created on this PC, encrypted for your Windows account (DPAPI); panic wipe replaces it"
} else {
    "your identity is a keypair created on this PC, encrypted with the session keyring when it is available; panic wipe replaces it"
};

const PRIVACY: &[(&str, &str)] = &[
    ("no tracking", "no accounts, no phone numbers, no data collection"),
    ("device-local identity", IDENTITY_NOTE),
    ("quiet notifications", "notifications name who wrote, never what they wrote"),
    ("panic mode", "triple-click witchat/ to wipe identity, chats, and peers this PC has met (asks to confirm)"),
];

const HOW_TO: &[&str] = &[
    "click your nickname at the top to change it",
    "pick #mesh, a location channel or a person in the sidebar",
    "#location channels… lists your block-to-region cells, bookmarks and teleport",
    "verify someone: they scan your QR in settings; you scan theirs with the camera or a picture",
    "type / for commands; Tab completes. /pay sends a cashu token (public chats need /pay <token> public)",
    "+ or drag a file in to send it; the mic button records a voice note",
    "right-click a message to copy its text",
    "right-click a person, group or location channel in the sidebar for its menu",
    "/clear empties the open chat",
    "/ping nick and /trace nick check how a mesh peer is reached",
    "closing the window keeps witchat in the tray (settings > notifications); quit from the tray icon",
];

fn symbols() -> [(&'static str, iced::Color, &'static str); 11] {
    [
        ("★", theme::p().gold, "favorite: enables offline messages via nostr when mutual"),
        ("☾", theme::p().gray, "they favorited you; favorite them back to make it mutual"),
        ("✓", theme::p().verified, "identity verified (fingerprint compared or QR scanned)"),
        ("✓", theme::p().vouched, "vouched for by someone you verified"),
        (
            "·",
            theme::p().gray,
            "private message sent, waiting for the phone (\"queued\": resent when they are back, up to 24 h)",
        ),
        ("✓", theme::p().green_dim, "delivered"),
        ("✓✓", theme::p().green, "read"),
        ("✉", theme::p().orange, "unread private messages"),
        ("●", theme::p().green, "talking live (push-to-talk); the voice note follows"),
        ("🎤", theme::p().orange, "orange mic: someone is talking in #mesh, wait your turn"),
        ("⚑", theme::p().gold, "bookmarked location channel"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_releases_link_is_this_projects_https_releases_page() {
        assert_eq!(RELEASES_URL, "https://github.com/BarefootJoey/witchat/releases");
    }

    #[test]
    fn each_symbol_is_told_apart_by_glyph_or_color_and_explained() {
        let legend = symbols();
        for (i, (glyph, color, about)) in legend.iter().enumerate() {
            assert!(!glyph.is_empty() && !about.is_empty(), "entry {i}");
            let twins = legend.iter().filter(|(g, c, _)| g == glyph && c == color).count();
            assert_eq!(twins, 1, "{glyph} appears twice in the same color");
        }
    }
}
