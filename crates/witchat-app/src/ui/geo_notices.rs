//! The notices geo tab (iOS `NoticesView` geo scope): the cell's board
//! posts merged with the Nostr location notes around it. The cell is the
//! open location room, or in `#mesh` the building cell around the last
//! location fix, as iOS uses `currentBuildingGeohash`.

use super::notices::{fades, Expiry, NoticeMsg};
use super::view::BOLD;
use super::{App, Message};
use crate::commands::NotesCommand;
use crate::inbox::Conversation;
use crate::mesh_worker::Command;
use crate::notice::{merge, GeoItem, NoteRow};
use crate::theme;
use iced::widget::{button, column, container, row, text, Column, Space};
use iced::{Alignment, Element, Length};
use witchat_protocol::packet::now_millis;

/// iOS `Strings.geoDescription`.
const DESCRIPTION: &str = "add short permanent notes to this location for other visitors to find.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Tab {
    #[default]
    Mesh,
    Geo,
}

pub(super) struct GeoNotes {
    /// The cell the worker reads for us, if any.
    requested: Option<String>,
    notes: Vec<NoteRow>,
    loaded: bool,
    /// iOS: each tab keeps its own expiry; geo starts at permanent.
    pub(super) expiry: Expiry,
}

impl Default for GeoNotes {
    fn default() -> Self {
        Self { requested: None, notes: Vec::new(), loaded: false, expiry: Expiry::Forever }
    }
}

/// The cell the geo tab reads: the open location room, or in `#mesh` the
/// building cell around the last fix; nothing while the tab is not shown.
fn wanted_cell(open: bool, tab: Tab, selected: &Conversation, building: Option<String>) -> Option<String> {
    if !open || tab != Tab::Geo {
        return None;
    }
    match selected {
        Conversation::Geo(cell) => Some(cell.clone()),
        Conversation::Mesh => building,
        _ => None,
    }
}

impl GeoNotes {
    /// Moves the feed to `wanted`; the worker command when that changes
    /// anything (iOS cancels the subscription when the sheet leaves the tab).
    fn retarget(&mut self, wanted: Option<String>) -> Option<NotesCommand> {
        if wanted == self.requested {
            return None;
        }
        self.notes.clear();
        self.loaded = false;
        self.requested = wanted.clone();
        Some(match wanted {
            Some(cell) => NotesCommand::Open(cell),
            None => NotesCommand::Close,
        })
    }

    /// Takes a list only for the cell asked for: a late list from the
    /// previous cell must not show under the new one.
    fn accept(&mut self, cell: &str, notes: Vec<NoteRow>, loaded: bool) -> bool {
        if self.requested.as_deref() != Some(cell) {
            return false;
        }
        self.notes = notes;
        self.loaded = loaded;
        true
    }
}

impl App {
    pub(super) fn sync_notes_feed(&mut self) {
        let notices = &self.notices;
        let wanted = wanted_cell(notices.open, notices.tab, &self.selected, self.building_cell());
        if let Some(cmd) = self.notices.geo.retarget(wanted) {
            self.send(Command::Notes(cmd));
        }
    }

    pub(super) fn on_location_notes(&mut self, cell: String, notes: Vec<NoteRow>, loaded: bool) {
        self.notices.geo.accept(&cell, notes, loaded);
    }

    pub(super) fn post_geo_notice(&mut self, content: String) {
        let Some(cell) = self.notices.geo.requested.clone() else {
            return;
        };
        let lifetime = self.notices.geo.expiry.duration();
        self.send(Command::Notes(NotesCommand::Post { cell, content, lifetime }));
    }

    /// The geo tab's list, under its description.
    pub(super) fn geo_notices_list(&self) -> Column<'_, Message> {
        let mut list = column![text(DESCRIPTION).size(12).color(theme::p().gray)].spacing(10);
        let Some(cell) = self.notices.geo.requested.as_deref() else {
            let hint = match self.selected {
                Conversation::Mesh => "location unavailable. turn on location (🌍) to see notes left around you.",
                _ => "location unavailable",
            };
            return list.push(text(hint).size(13));
        };
        list = list.push(text(format!("#{cell} and the cells around it")).size(11).color(theme::p().geo));
        let now_ms = now_millis();
        let items = merge(cell, self.notices.posts(), &self.notices.geo.notes, now_ms);
        if items.is_empty() {
            let empty = if self.notices.geo.loaded {
                "no notes yet. leave the first note for people who come here."
            } else {
                "loading notes…"
            };
            list = list.push(text(empty).size(13));
        }
        for item in items {
            list = list.push(geo_row(item, now_ms));
        }
        list
    }
}

fn geo_row(item: GeoItem, now_ms: u64) -> Element<'static, Message> {
    let color = theme::peer_color(&item.author);
    let mut head =
        row![text(format!("@{}", item.author)).size(12).font(BOLD).color(color)].spacing(8).align_y(Alignment::Center);
    if item.urgent {
        head = head.push(text("urgent").size(11).color(theme::p().alert));
    }
    // iOS `notices.source.*`: where the notice came from.
    head = head.push(text(if item.from_nostr { "net" } else { "mesh" }).size(11).color(theme::p().gray));
    if let Some(at) = item.expires_at {
        head = head.push(text(fades(at, now_ms)).size(11).color(theme::p().gray));
    }
    head = head.push(Space::with_width(Length::Fill));
    if item.own {
        head = head.push(
            button(text("delete").size(11))
                .on_press(Message::Notices(NoticeMsg::Delete(item.id)))
                .padding([2, 8])
                .style(theme::chip_button),
        );
    }
    let border = if item.urgent { theme::badge_outline } else { theme::card };
    container(column![head, text(item.content).size(14)].spacing(4))
        .padding(10)
        .width(Length::Fill)
        .style(border)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str) -> NoteRow {
        NoteRow {
            note: witchat_nostr::LocationNote {
                id: id.into(),
                pubkey: "ab".repeat(32),
                content: "hi".into(),
                created_at: 1,
                nickname: None,
                geohash: "dqcjqcpe".into(),
                expires_at: None,
                teleported: false,
            },
            own: false,
        }
    }

    #[test]
    fn the_geo_tab_reads_the_room_or_the_building_cell_only_while_shown() {
        let building = Some("dqcjqcpe".to_string());
        let room = Conversation::Geo("dqcjq".into());
        assert_eq!(wanted_cell(true, Tab::Geo, &room, building.clone()).as_deref(), Some("dqcjq"));
        assert_eq!(wanted_cell(true, Tab::Geo, &Conversation::Mesh, building.clone()), building);
        assert_eq!(wanted_cell(true, Tab::Geo, &Conversation::Mesh, None), None, "no fix, no cell");
        assert_eq!(wanted_cell(true, Tab::Mesh, &room, building.clone()), None);
        assert_eq!(wanted_cell(false, Tab::Geo, &room, building.clone()), None);
        assert_eq!(wanted_cell(true, Tab::Geo, &Conversation::Dm("x".into()), building), None);
    }

    #[test]
    fn the_feed_opens_moves_and_closes_once_each() {
        let mut geo = GeoNotes::default();
        assert_eq!(geo.retarget(None), None, "already closed");
        assert_eq!(geo.retarget(Some("a".into())), Some(NotesCommand::Open("a".into())));
        assert_eq!(geo.retarget(Some("a".into())), None, "already open");
        assert!(geo.accept("a", vec![row("1")], true));
        assert_eq!(geo.retarget(Some("b".into())), Some(NotesCommand::Open("b".into())));
        assert!(geo.notes.is_empty() && !geo.loaded, "a's list does not carry over");
        assert_eq!(geo.retarget(None), Some(NotesCommand::Close));
    }

    #[test]
    fn a_late_list_from_another_cell_is_dropped() {
        let mut geo = GeoNotes::default();
        geo.retarget(Some("b".into()));
        assert!(!geo.accept("a", vec![row("1")], true));
        assert!(geo.notes.is_empty());
        assert!(geo.accept("b", vec![row("2")], false));
        assert_eq!(geo.notes.len(), 1);
    }

    #[test]
    fn the_geo_tab_starts_on_permanent_and_mesh_cannot_pick_it() {
        assert_eq!(GeoNotes::default().expiry, Expiry::Forever);
        assert_eq!(Expiry::Forever.duration(), None);
        assert!(!Expiry::MESH.contains(&Expiry::Forever));
        assert_eq!(Expiry::D7.duration(), Some(std::time::Duration::from_secs(7 * 86_400)));
    }
}
