//! The sidebar: channels, location channels, location DMs, groups and
//! people, each a row with its last line, and the radio note at the foot.

use super::side_menu::{MenuMsg, Target};
use super::view::SYMBOL;
use super::{cards, route_mark};
use super::{App, Message};
use crate::inbox::Conversation;
use crate::roster::PeerEntry;
use crate::theme;
use iced::widget::{button, column, container, mouse_area, row, scrollable, text, Space};
use iced::{Alignment, Color, Element, Length};

impl App {
    pub(super) fn sidebar(&self) -> Element<'_, Message> {
        let mut items: Vec<Element<'_, Message>> =
            vec![section("channels"), self.conv_row(Conversation::Mesh, None), section("location")];
        for cell in self.location_cells() {
            let row = self.conv_row(Conversation::Geo(cell.clone()), None);
            items.push(with_menu(row, Target::Channel(cell)));
        }
        items.push(
            button(text("#location channels…").size(12).color(theme::p().geo))
                .on_press(Message::Location(super::location::LocMsg::Open))
                .padding([4, 10])
                .width(Length::Fill)
                .style(theme::conv_button(self.location.open))
                .into(),
        );
        if let Conversation::Geo(cell) = &self.selected {
            // The label is uppercase; a geohash is not.
            let here = row![
                cards::section_label("here in"),
                text(format!("#{cell}")).size(theme::SECTION_LABEL_SIZE).color(theme::p().geo),
            ]
            .align_y(Alignment::Center);
            items.push(container(here).padding(SECTION_PADDING).into());
            items.extend(self.geo_people_rows(cell));
        }
        let geo_dms = self.inbox.geo_dms();
        let selected_new = matches!(self.selected, Conversation::GeoDm { .. }) && !geo_dms.contains(&self.selected);
        if !geo_dms.is_empty() || selected_new {
            items.push(section("location dms"));
            if selected_new {
                items.push(self.conv_row(self.selected.clone(), None));
            }
            for conv in geo_dms {
                items.push(self.conv_row(conv, None));
            }
        }
        let groups = pinned_first(self.group_convs(), |conv| self.is_pinned_conv(conv));
        if !groups.is_empty() {
            items.push(section("groups"));
            for conv in groups {
                let open = self.selected == conv;
                let id = match &conv {
                    Conversation::Group(id) => id.clone(),
                    _ => String::new(),
                };
                items.push(with_menu(self.conv_row(conv, None), Target::Group(id.clone())));
                if open {
                    items.extend(self.group_member_rows(&id));
                }
            }
        }
        items.push(section("people"));
        let online = pinned_first(self.roster.online_peers().collect(), |p| self.is_pinned_peer(p));
        let nobody_online = online.is_empty();
        if nobody_online {
            let hint = super::first_run::people_hint(
                self.radio_ready,
                self.error.is_some(),
                &self.alone,
                std::time::Instant::now(),
            );
            for line in hint {
                items.push(text(format!("  {line}")).size(12).color(theme::p().gray).into());
            }
        }
        for peer in online {
            self.push_person(&mut items, peer);
        }
        // Phones advertise from rotating addresses, so a connected peer can
        // also look like a radio still linking; the hint only helps when
        // nobody is listed yet.
        if nobody_online && !self.linking.is_empty() {
            let n = self.linking.len();
            let noun = if n == 1 { "radio" } else { "radios" };
            items.push(text(format!("  linking {n} {noun}…")).size(12).color(theme::p().gray).into());
        }
        let offline = pinned_first(self.roster.offline_peers().filter(|p| !self.is_blocked(p)).collect(), |p| {
            self.is_pinned_peer(p)
        });
        if !offline.is_empty() {
            items.push(section("seen recently"));
            for peer in offline {
                self.push_person(&mut items, peer);
            }
        }
        let list = scrollable(column(items).spacing(4)).height(Length::Fill).style(theme::scrollbar);
        column![
            list,
            super::view::hairline(),
            text(radio_note(self.advertising, self.advertise_retry)).size(11).color(theme::p().gray)
        ]
        .spacing(6)
        .padding(10)
        .width(Length::Fill)
        .into()
    }

    /// A person's row; a right-click opens its menu at the pointer.
    fn push_person<'a>(&'a self, items: &mut Vec<Element<'a, Message>>, peer: &'a PeerEntry) {
        let row = self.conv_row(Conversation::Dm(peer.id.clone()), Some(peer));
        items.push(with_menu(row, Target::Person(peer.id.clone())));
    }

    /// Joined channels plus saved ones still connecting.
    fn location_cells(&self) -> Vec<String> {
        let mut cells: Vec<String> = self.joined.iter().chain(self.social.geohashes.iter()).cloned().collect();
        if let Conversation::Geo(cell) = &self.selected {
            cells.push(cell.clone());
        }
        cells.sort();
        cells.dedup();
        cells
    }

    fn conv_row(&self, conv: Conversation, peer: Option<&PeerEntry>) -> Element<'_, Message> {
        let selected = self.selected == conv;
        let badge = self.inbox.badge(&conv);
        let mut head = row![].spacing(6).align_y(Alignment::Center);
        match (&conv, peer) {
            (Conversation::Geo(cell), _) => {
                let color = if self.joined.contains(cell) { theme::p().geo } else { theme::p().gray };
                head = head.push(text(format!("#{cell}")).size(15).color(color));
            }
            (Conversation::GeoDm { cell, pubkey }, _) => {
                head = head.push(
                    text(format!("#{cell}/@{}", self.geo_dm_name(cell, pubkey)))
                        .size(15)
                        .color(theme::peer_color(pubkey)),
                );
            }
            (Conversation::Group(id), _) => {
                head = head.push(text(self.group_name(id)).size(15).color(theme::p().green_soft));
                if self.is_pinned_conv(&conv) {
                    head = head.push(tag("pinned"));
                }
                if self.social.is_muted(&crate::social_local::group_key(id)) {
                    head = head.push(tag("muted"));
                }
            }
            (_, None) => head = head.push(text("#mesh").size(15).color(theme::p().green)),
            (_, Some(p)) => {
                let (fav, fav_color) = self.favorite_mark(p);
                head = head.push(text(fav).size(13).font(SYMBOL).color(fav_color));
                head = head.push(text("●").size(10).font(SYMBOL).color(route_mark::color(self.reach_of(&p.id))));
                let nick_color = if p.online { theme::peer_color(&p.id) } else { theme::p().gray };
                head = head.push(text(self.display_name(&p.id)).size(15).color(nick_color));
                if self.is_verified(p) {
                    head = head.push(text("✓").size(13).font(SYMBOL).color(theme::p().verified));
                } else if self.is_vouched(p) {
                    head = head.push(text("✓").size(13).font(SYMBOL).color(theme::p().vouched));
                }
                if self.roster.session(&p.id) == Some("secured") {
                    head = head.push(text("e2e").size(10).color(theme::p().green_dim));
                }
                if self.is_pinned_peer(p) {
                    head = head.push(tag("pinned"));
                }
                if p.fingerprint.as_deref().is_some_and(|fp| self.social.is_muted(fp)) {
                    head = head.push(tag("muted"));
                }
            }
        }
        head = head.push(Space::with_width(Length::Fill));
        if let Some(badge) = badge {
            head = head.push(container(text(badge).size(11).color(theme::p().bg)).padding([1, 7]).style(theme::badge));
        }
        let body = column![head, text(self.preview(&conv)).size(11).color(theme::p().gray)].spacing(2);
        button(body)
            .on_press(Message::Select(conv))
            .padding([6, 10])
            .width(Length::Fill)
            .style(theme::conv_button(selected))
            .into()
    }

    /// iOS: star for our favorites, moon when they favorited us first.
    pub(super) fn favorite_mark(&self, peer: &PeerEntry) -> (&'static str, Color) {
        match &peer.fingerprint {
            Some(fp) if self.social.is_favorite(fp) => ("★", theme::p().gold),
            Some(fp) if self.social.awaits_us(fp) => ("☾", theme::p().gray),
            _ => (" ", theme::p().gray),
        }
    }

    fn is_verified(&self, peer: &PeerEntry) -> bool {
        peer.fingerprint.as_deref().is_some_and(|fp| self.social.is_verified(fp))
    }

    fn is_vouched(&self, peer: &PeerEntry) -> bool {
        let now = witchat_protocol::packet::now_millis();
        peer.fingerprint.as_deref().is_some_and(|fp| self.social.is_vouched(fp, now))
    }

    fn is_pinned_peer(&self, peer: &PeerEntry) -> bool {
        peer.fingerprint.as_deref().is_some_and(|fp| self.social.is_pinned(fp))
    }

    fn is_pinned_conv(&self, conv: &Conversation) -> bool {
        match conv {
            Conversation::Group(id) => self.social.is_pinned(&crate::social_local::group_key(id)),
            _ => false,
        }
    }

    pub(super) fn is_blocked(&self, peer: &PeerEntry) -> bool {
        peer.fingerprint.as_deref().is_some_and(|fp| self.social.is_blocked(fp))
    }

    fn preview(&self, conv: &Conversation) -> String {
        match conv {
            Conversation::Dm(id) if self.talking.contains_key(id) => return "● talking…".into(),
            Conversation::Mesh => {
                if let Some(who) = self.mesh_talkers() {
                    return format!("● {who} talking…");
                }
            }
            _ => {}
        }
        let fallback = match conv {
            Conversation::Mesh => "bluetooth mesh",
            Conversation::Dm(_) => "direct message",
            Conversation::Geo(cell) => self.geo_link_state(cell).unwrap_or("location · nostr"),
            Conversation::GeoDm { .. } => "location dm · nostr",
            Conversation::Group(_) => "private group",
        };
        self.inbox
            .last(conv)
            .map(|l| {
                let body: String = l.content.chars().take(28).collect();
                match conv {
                    _ if l.is_self => format!("you: {body}"),
                    Conversation::Mesh | Conversation::Geo(_) => format!("{}: {body}", self.sender_name(l)),
                    Conversation::Group(_) => format!("{}: {body}", l.from),
                    Conversation::Dm(_) | Conversation::GeoDm { .. } => body,
                }
            })
            .unwrap_or_else(|| fallback.into())
    }
}

/// Sidebar footer: what the radio is really doing, no stronger.
fn radio_note(advertising: Option<bool>, retrying: bool) -> &'static str {
    match advertising {
        Some(false) if retrying => "BLE central-only for now: advertising did not start, and witchat tries again. Until then it connects to phones that advertise.",
        Some(true) => "BLE both ways: connects out and advertises. Wi-Fi Aware phones show up only if a BLE peer relays them.",
        Some(false) => "BLE central-only: connects to phones that advertise; phones cannot connect in. Wi-Fi Aware phones show up only if a BLE peer relays them.",
        None => "No Bluetooth yet. Location channels and favorites over Nostr still work.",
    }
}

const SECTION_PADDING: iced::Padding = iced::Padding { top: 10.0, right: 0.0, bottom: 2.0, left: 0.0 };

/// iOS section label, with room above it to part one list from the next.
/// Pinned rows first, each part in its original order (iOS sorts pinned
/// chats to the top of its inbox; here, of their own section).
fn pinned_first<T>(items: Vec<T>, pinned: impl Fn(&T) -> bool) -> Vec<T> {
    let (mut first, rest): (Vec<T>, Vec<T>) = items.into_iter().partition(|item| pinned(item));
    first.extend(rest);
    first
}

/// A small gray word after a name: pinned, muted.
fn tag<'a>(word: &'a str) -> Element<'a, Message> {
    text(word).size(10).color(theme::p().gray).into()
}

/// A sidebar row whose right-click opens `target`'s menu.
fn with_menu(row: Element<'_, Message>, target: Target) -> Element<'_, Message> {
    mouse_area(row).on_right_press(Message::SideMenu(MenuMsg::Open(target))).into()
}

fn section<'a>(label: &str) -> Element<'a, Message> {
    container(cards::section_label(label)).padding(SECTION_PADDING).into()
}

#[cfg(test)]
mod tests {
    use super::{pinned_first, radio_note};

    #[test]
    fn pinned_rows_lead_their_section_in_their_own_order() {
        let rows = vec!["a", "P1", "b", "P2", "c"];
        assert_eq!(pinned_first(rows, |r| r.starts_with('P')), ["P1", "P2", "a", "b", "c"]);
        assert_eq!(pinned_first(vec!["a", "b"], |_| false), ["a", "b"]);
    }

    #[test]
    fn footer_claims_advertising_only_when_it_runs() {
        assert!(radio_note(Some(true), false).contains("advertises"));
        assert!(!radio_note(Some(false), false).contains("both ways"));
        assert!(!radio_note(None, false).contains("BLE both"));
    }

    #[test]
    fn footer_says_when_advertising_will_be_tried_again() {
        assert!(radio_note(Some(false), true).contains("tries again"));
        assert!(!radio_note(Some(false), false).contains("tries again"));
        assert!(!radio_note(Some(true), true).contains("tries again"));
    }
}
