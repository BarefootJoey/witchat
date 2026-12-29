//! The route mark beside a private chat: a colored dot and a word, so the
//! route never rests on color alone. Blue for Bluetooth and the mesh, the
//! Nostr color for relays, gray when nothing reaches them (iOS tints its
//! transport caption the same way).

use super::{App, Message};
use crate::reach::Reach;
use crate::theme;
use iced::widget::{container, text, Space};
use iced::{Color, Element, Length};

/// The word after the dot.
pub(super) fn word(reach: Reach) -> &'static str {
    match reach {
        Reach::Bluetooth => "bluetooth",
        Reach::Mesh => "mesh relay",
        Reach::Nostr | Reach::NostrWaiting => "nostr",
        Reach::Offline => "offline",
    }
}

pub(super) fn color(reach: Reach) -> Color {
    match reach {
        Reach::Bluetooth | Reach::Mesh => theme::p().mesh,
        Reach::Nostr | Reach::NostrWaiting => theme::p().nostr,
        Reach::Offline => theme::p().gray,
    }
}

/// What the route means for a message sent now, when the mesh session does
/// not decide it: Nostr wraps every message end to end on its own.
pub(super) fn caption(reach: Reach) -> Option<&'static str> {
    match reach {
        Reach::Bluetooth | Reach::Mesh => None,
        Reach::Nostr => Some("end-to-end encrypted"),
        Reach::NostrWaiting => Some("waiting for a relay; messages go when one connects"),
        Reach::Offline => Some("messages wait for them or a courier"),
    }
}

impl App {
    /// iOS `ConnectivityStatusBanner`: with the radio off, say so across the
    /// chat, not in a corner. The header status then stays quiet.
    pub(super) fn bluetooth_off_strip(&self) -> Element<'_, Message> {
        if !self.bluetooth_off {
            return Space::with_height(0).into();
        }
        container(
            text("bluetooth is off — nobody nearby can reach you. contacts with a Nostr route still can.").size(12),
        )
        .padding([4, 16])
        .width(Length::Fill)
        .style(theme::warn_strip)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Reach; 5] = [Reach::Bluetooth, Reach::Mesh, Reach::Nostr, Reach::NostrWaiting, Reach::Offline];

    #[test]
    fn every_route_has_its_own_words_and_only_the_mesh_defers_to_the_session() {
        for reach in ALL {
            let mesh = matches!(reach, Reach::Bluetooth | Reach::Mesh);
            assert_eq!(caption(reach).is_none(), mesh, "{reach:?}");
        }
        assert_ne!(word(Reach::Bluetooth), word(Reach::Mesh));
        assert_ne!(caption(Reach::Nostr), caption(Reach::NostrWaiting));
        assert_ne!(word(Reach::Offline), word(Reach::Nostr));
    }

    #[test]
    fn mesh_routes_share_a_color_apart_from_nostr_and_offline() {
        assert_eq!(color(Reach::Bluetooth), color(Reach::Mesh));
        assert_eq!(color(Reach::Nostr), color(Reach::NostrWaiting));
        assert_ne!(color(Reach::Mesh), color(Reach::Nostr));
        assert_ne!(color(Reach::Nostr), color(Reach::Offline));
        assert_ne!(color(Reach::Mesh), color(Reach::Offline));
    }
}
