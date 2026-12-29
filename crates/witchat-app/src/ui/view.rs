//! BitChat-style layout: the `witchat/ @nick` header, the sidebar beside
//! the main pane, and the selected conversation's header. The sidebar is
//! in `sidebar` and the thread in `thread`.

use super::{chrome, contact_card, route_mark};
use super::{App, Message};
use crate::inbox::Conversation;
use crate::reach::Reach;
use crate::theme;
use iced::font::{Style as FontStyle, Weight};
use iced::widget::{button, column, container, horizontal_rule, row, text, text_input, tooltip, Space};
use iced::{Alignment, Color, Element, Font, Length};

/// The logo mark: white monospace "WIT" on black, drawn as text so it stays
/// sharp at every display scale (a shrunken bitmap blurs the strokes).
fn logo() -> Element<'static, Message> {
    container(text("WIT").size(10).font(BOLD).color(Color::WHITE))
        .padding([4, 3])
        .style(|_| container::Style {
            background: Some(Color::BLACK.into()),
            border: iced::Border { color: theme::p().gray, width: 1.0, radius: 3.0.into() },
            ..container::Style::default()
        })
        .into()
}

/// The 1 px line under a header.
pub(super) fn hairline<'a>() -> Element<'a, Message> {
    horizontal_rule(1).style(theme::hairline).into()
}

pub(super) const SIDEBAR_WIDTH: f32 = 280.0;
pub(super) const BOLD: Font = Font { weight: Weight::Bold, ..Font::MONOSPACE };
/// Consolas lacks the star, moon and envelope glyphs.
pub(super) const SYMBOL: Font = Font::with_name("Segoe UI Symbol");
pub(super) const ITALIC: Font = Font { style: FontStyle::Italic, ..Font::MONOSPACE };

impl App {
    pub(super) fn view(&self) -> Element<'_, Message> {
        let body = row![
            container(self.sidebar()).width(SIDEBAR_WIDTH).height(Length::Fill).style(theme::sidebar),
            container(self.main_pane()).width(Length::Fill).height(Length::Fill).style(theme::main_pane),
        ]
        .height(Length::Fill);
        let page =
            container(column![self.top_bar(), body]).width(Length::Fill).height(Length::Fill).style(theme::main_pane);
        let window = iced::Size::new(self.window_width, self.window_height);
        let page = self.with_side_menu(page.into(), window);
        super::float_menu::RightPressAt::new(page, |at| Message::SideMenu(super::side_menu::MenuMsg::Pointer(at)))
            .into()
    }

    /// `witchat/ @nick` on the left, unread envelope and people pill on the
    /// right. The count is the open location channel's (as its HERE IN
    /// list), else the mesh's, as on iOS. A click on the title opens
    /// settings; three quick ones are the panic wipe, as on iOS.
    fn top_bar(&self) -> Element<'_, Message> {
        let people = match &self.selected {
            Conversation::Geo(cell) => self.location.people.people(cell, &self.nickname).len(),
            _ => self.roster.online_count(),
        };
        let mut right = row![].spacing(10).align_y(Alignment::Center);
        let unread = self.unread_dms();
        if unread > 0 {
            right = right.push(chrome::icon(
                format!("✉ {unread}"),
                theme::p().orange,
                "open the unread chat",
                Message::OpenUnread,
            ));
        }
        right = right.push(chrome::people_pill(people));
        let title = button(text("witchat/").size(18).font(BOLD).color(theme::p().green))
            .on_press(Message::TitleClicked)
            .padding(0)
            .style(theme::icon_button);
        let bar = container(
            row![
                logo(),
                chrome::tip(title, "settings (three quick clicks: panic wipe)", tooltip::Position::Bottom),
                text("@").size(16).color(theme::p().gray),
                text_input("nickname", &self.nick_draft)
                    .on_input(Message::NickChanged)
                    .on_submit(Message::NickSubmit)
                    .size(16)
                    .padding([2, 4])
                    .width(220)
                    .style(theme::nick_input),
                Space::with_width(Length::Fill),
                right,
            ]
            .spacing(2)
            .align_y(Alignment::Center)
            .padding([8, 14]),
        )
        .width(Length::Fill)
        .style(theme::header_bar);
        column![bar, hairline()].into()
    }

    /// The worker's route for this peer; before its first word, the roster's.
    pub(super) fn reach_of(&self, id: &str) -> Reach {
        let online = self.roster.get(id).is_some_and(|p| p.online);
        self.reach.get(id).copied().unwrap_or(if online { Reach::Mesh } else { Reach::Offline })
    }

    fn main_pane(&self) -> Element<'_, Message> {
        if let Some(tab) = self.panel.tab {
            return self.panel_view(tab);
        }
        if self.location.open {
            return self.location_view();
        }
        let pane = column![self.channel_header(), self.bluetooth_off_strip()];
        if self.notices.open && matches!(self.selected, Conversation::Mesh | Conversation::Geo(_)) {
            return pane.push(self.notices_view()).width(Length::Fill).height(Length::Fill).into();
        }
        let thread = if self.drop_hover {
            container(self.drop_target()).padding(16).height(Length::Fill).into()
        } else {
            self.thread()
        };
        let chat = pane.push(thread).push(self.composer()).width(Length::Fill).height(Length::Fill);
        match &self.selected {
            Conversation::Dm(id) if self.card.open => row![chat, self.contact_pane(id)].into(),
            _ => chat.into(),
        }
    }

    fn channel_header(&self) -> Element<'_, Message> {
        let status_color = match (&self.error, self.radio_ready) {
            (Some(_), false) => theme::p().alert,
            (Some(_), true) => theme::p().warn,
            _ => theme::p().gray,
        };
        let (title, title_color, kind, actions): (String, Color, String, Element<'_, Message>) = match &self.selected {
            Conversation::Mesh => (
                "#mesh".into(),
                theme::p().green,
                match self.mesh_talkers() {
                    Some(who) => format!("● {who} talking live - the voice note follows"),
                    None => "public · bluetooth mesh".into(),
                },
                self.notices_button(),
            ),
            Conversation::Geo(cell) => (
                format!("#{cell}"),
                theme::p().geo,
                format!("location channel · nostr · {}", self.geo_link_state(cell).unwrap_or("connected")),
                row![
                    self.notices_button(),
                    button(text("leave").size(12))
                        .on_press(Message::LeaveGeo(cell.clone()))
                        .padding([3, 8])
                        .style(theme::accent_button),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .into(),
            ),
            Conversation::Dm(id) => {
                (format!("@{}", self.display_name(id)), theme::peer_color(id), self.dm_kind(id), self.dm_actions(id))
            }
            // iOS titles a GeoDM `#geohash/@name`.
            Conversation::GeoDm { cell, pubkey } => (
                format!("#{cell}/@{}", self.geo_dm_name(cell, pubkey)),
                theme::peer_color(pubkey),
                format!(
                    "private · nostr gift wrap · from your #{cell} key{}",
                    if self.joined.contains(cell) { "" } else { " · join the channel to send" }
                ),
                Space::with_width(0).into(),
            ),
            Conversation::Group(id) => {
                (self.group_name(id), theme::p().green_soft, self.group_kind(id), Space::with_width(0).into())
            }
        };
        let route = match &self.selected {
            Conversation::Dm(id) if !self.talking.contains_key(id) => Some(self.reach_of(id)),
            _ => None,
        };
        let kind: Element<'_, Message> = match route {
            Some(reach) => row![
                text("● ").size(11).font(SYMBOL).color(route_mark::color(reach)),
                text(route_mark::word(reach)).size(11).color(route_mark::color(reach)),
                text(format!(" · {kind}")).size(11).color(theme::p().gray),
            ]
            .into(),
            None => text(kind).size(11).color(theme::p().gray).into(),
        };
        let bar = container(
            row![
                column![text(title).size(18).font(BOLD).color(title_color), kind].spacing(2),
                Space::with_width(Length::Fill),
                column![text(self.visible_status()).size(11).color(status_color), self.reset_offer(), actions]
                    .align_x(Alignment::End)
                    .spacing(4),
            ]
            .align_y(Alignment::Center)
            .padding([8, 16]),
        )
        .width(Length::Fill)
        .style(theme::header_bar);
        column![bar, hairline()].into()
    }

    fn reset_offer(&self) -> Element<'_, Message> {
        if !self.reset_offer.shown(self.error.as_deref()) {
            return Space::with_height(0).into();
        }
        button(text("reset Bluetooth").size(12))
            .on_press(Message::ResetBluetooth)
            .padding([3, 8])
            .style(theme::accent_button)
            .into()
    }

    /// Errors and radio trouble stay; routine notes fade once read.
    fn visible_status(&self) -> &str {
        let fresh = self.status_seen.0 != self.status || self.status_seen.1.elapsed() < super::STATUS_TTL;
        if self.bluetooth_off {
            ""
        } else if self.error.is_some() || !self.radio_ready || fresh {
            &self.status
        } else {
            ""
        }
    }

    /// Who is holding the mic in `#mesh` right now, by name.
    pub(super) fn mesh_talkers(&self) -> Option<String> {
        let mut names: Vec<String> = self.mesh_talking.keys().map(|id| self.display_name(id)).collect();
        names.sort();
        (!names.is_empty()).then(|| names.join(", "))
    }

    fn dm_kind(&self, id: &str) -> String {
        if self.talking.contains_key(id) {
            return "● talking live - the voice note arrives when they let go".into();
        }
        let peer = self.roster.get(id);
        let reach = self.reach_of(id);
        if let Some(caption) = route_mark::caption(reach) {
            if reach == Reach::Offline && peer.is_some_and(|p| self.favorite_mark(p).0 == "★") {
                return "no Nostr key yet — turn Bluetooth on and open this chat once".into();
            }
            return caption.into();
        }
        let session = match self.roster.session(id) {
            Some("secured") => "end-to-end encrypted",
            Some("failed") => "handshake failed - sending retries it",
            Some(_) => "securing…",
            None => "not secured yet",
        };
        let auth = match peer.and_then(|p| p.authenticated) {
            Some(true) => " · signing key bound",
            Some(false) => " · SIGNING KEY MISMATCH",
            None => "",
        };
        format!("{session}{auth}")
    }

    /// iOS puts these in the toolbar as icons: the star, and the info
    /// button that opens the contact pane.
    fn dm_actions(&self, id: &str) -> Element<'_, Message> {
        let favorite = self.roster.get(id).is_some_and(|p| self.favorite_mark(p).0 == "★");
        let (star, star_color, star_hint) =
            if favorite { ("★", theme::p().gold, "unfavorite") } else { ("☆", theme::p().gray, "favorite") };
        let (info_color, info_hint) =
            if self.card.open { (theme::p().green_soft, "hide contact (Esc)") } else { (theme::p().green, "contact") };
        row![
            chrome::icon(star, star_color, star_hint, Message::ToggleFavorite(id.to_string())),
            chrome::icon("ⓘ", info_color, info_hint, Message::Card(contact_card::CardMsg::Toggle)),
        ]
        .spacing(2)
        .into()
    }
}
