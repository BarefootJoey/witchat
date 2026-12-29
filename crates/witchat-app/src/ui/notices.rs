//! Mesh board notices: the iOS `NoticesView` mesh tab (pin, list, delete
//! your own) and `BoardAlertsModel` (an unseen count on the pin, and one
//! chat line for urgent notices that are happening now).

use super::geo_notices::{GeoNotes, Tab};
use super::view::BOLD;
use super::{App, Message};
use crate::inbox::Conversation;
use crate::mesh_worker::Command;
use crate::notice::Notice;
use crate::theme;
use iced::widget::{button, column, container, row, scrollable, text, text_input, Space};
use iced::{Alignment, Element, Length, Task};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};
use witchat_protocol::board::CONTENT_MAX_BYTES;
use witchat_protocol::packet::now_millis;

/// iOS `inlineRecencyWindow`: older arrivals are backfill, not news.
const RECENT_MS: u64 = 30 * 60 * 1000;
/// iOS `collapseDelaySeconds`: urgent arrivals this close share one line.
const COLLAPSE: Duration = Duration::from_secs(4);
/// iOS `alertContentMaxChars`.
const ALERT_CHARS: usize = 120;

/// iOS `PostExpiry`. `Forever` is offered only on the geo tab: a mesh
/// notice must fade within days.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Expiry {
    H1,
    H6,
    H24,
    #[default]
    D7,
    Forever,
}

impl Expiry {
    pub(super) const MESH: [Expiry; 4] = [Expiry::H1, Expiry::H6, Expiry::H24, Expiry::D7];
    pub(super) const GEO: [Expiry; 5] = [Expiry::H1, Expiry::H6, Expiry::H24, Expiry::D7, Expiry::Forever];

    fn label(self) -> &'static str {
        match self {
            Expiry::H1 => "1h",
            Expiry::H6 => "6h",
            Expiry::H24 => "24h",
            Expiry::D7 => "7d",
            Expiry::Forever => "permanent",
        }
    }

    /// `None` for a note that stays until deleted.
    pub(super) fn duration(self) -> Option<Duration> {
        let hours = match self {
            Expiry::H1 => 1,
            Expiry::H6 => 6,
            Expiry::H24 => 24,
            Expiry::D7 => 7 * 24,
            Expiry::Forever => return None,
        };
        Some(Duration::from_secs(hours * 3600))
    }
}

#[derive(Debug, Clone)]
pub(super) enum NoticeMsg {
    Toggle,
    Tab(Tab),
    Draft(String),
    Urgent,
    Expiry(Expiry),
    Post,
    Delete(String),
}

#[derive(Default)]
pub(super) struct NoticesState {
    pub(super) open: bool,
    pub(super) tab: Tab,
    pub(super) geo: GeoNotes,
    posts: Vec<Notice>,
    draft: String,
    urgent: bool,
    expiry: Expiry,
    alerts: Alerts,
}

impl NoticesState {
    pub(super) fn set_posts(&mut self, posts: Vec<Notice>) {
        self.posts = posts;
    }

    pub(super) fn posts(&self) -> &[Notice] {
        &self.posts
    }

    pub(super) fn arrived(&mut self, notice: Notice) {
        self.alerts.arrive(notice, now_millis(), Instant::now());
    }

    pub(super) fn unseen_mesh(&self) -> usize {
        self.alerts.unseen("")
    }

    /// Mesh-board notices still live: urgent first, then newest.
    fn mesh_posts(&self, now_ms: u64) -> Vec<&Notice> {
        let mut posts: Vec<&Notice> =
            self.posts.iter().filter(|n| n.geohash.is_empty() && n.expires_at > now_ms).collect();
        posts.sort_by(|a, b| b.urgent.cmp(&a.urgent).then(b.created_at.cmp(&a.created_at)));
        posts
    }
}

/// iOS `BoardAlertsModel`, without the clock: time is passed in.
#[derive(Default)]
struct Alerts {
    /// Post ids seen this session, so eviction and re-sync never re-alert.
    handled: HashSet<String>,
    /// Unseen post id to its board ("" for mesh), until the view opens.
    unseen: HashMap<String, String>,
    pending: BTreeMap<String, Vec<Notice>>,
    flush_at: Option<Instant>,
}

impl Alerts {
    fn arrive(&mut self, notice: Notice, now_ms: u64, now: Instant) {
        if !self.handled.insert(notice.id.clone()) || notice.own {
            return;
        }
        self.unseen.insert(notice.id.clone(), notice.geohash.clone());
        if !notice.urgent || now_ms.saturating_sub(notice.created_at) > RECENT_MS {
            return;
        }
        self.pending.entry(notice.geohash.clone()).or_default().push(notice);
        self.flush_at.get_or_insert(now + COLLAPSE);
    }

    /// Chat lines due by `now`, one per board.
    fn due(&mut self, now: Instant) -> Vec<(String, String)> {
        if self.flush_at.is_none_or(|at| now < at) {
            return Vec::new();
        }
        self.flush_at = None;
        std::mem::take(&mut self.pending).into_iter().map(|(board, notices)| (board, alert_line(&notices))).collect()
    }

    fn unseen(&self, board: &str) -> usize {
        self.unseen.values().filter(|b| *b == board).count()
    }

    fn mark_seen(&mut self, board: &str) {
        self.unseen.retain(|_, b| b != board);
    }
}

fn alert_line(notices: &[Notice]) -> String {
    match notices {
        [one] => {
            let content: String = one.content.chars().take(ALERT_CHARS).collect();
            let more = if one.content.chars().count() > ALERT_CHARS { "…" } else { "" };
            format!("📌 urgent notice from @{}: {content}{more}", one.nickname)
        }
        many => format!("📌 {} new urgent notices - open 📌 to view", many.len()),
    }
}

/// "fades in 23h", as iOS words a notice's remaining life.
pub(super) fn fades(expires_at: u64, now_ms: u64) -> String {
    let left = expires_at.saturating_sub(now_ms) / 1000;
    match left {
        0..3600 => format!("fades in {}m", (left / 60).max(1)),
        3600..172_800 => format!("fades in {}h", left / 3600),
        _ => format!("fades in {}d", left / 86_400),
    }
}

impl App {
    pub(super) fn on_notices(&mut self, msg: NoticeMsg) -> Task<Message> {
        let state = &mut self.notices;
        match msg {
            NoticeMsg::Toggle => {
                state.open = !state.open;
                // A location room has only its own cell's notices.
                state.tab = if matches!(self.selected, Conversation::Geo(_)) { Tab::Geo } else { state.tab };
                if state.open {
                    state.alerts.mark_seen("");
                }
            }
            NoticeMsg::Tab(tab) => state.tab = tab,
            NoticeMsg::Draft(value) => state.draft = value,
            NoticeMsg::Urgent => state.urgent = !state.urgent,
            NoticeMsg::Expiry(expiry) if state.tab == Tab::Geo => state.geo.expiry = expiry,
            NoticeMsg::Expiry(expiry) => state.expiry = expiry,
            NoticeMsg::Post => {
                let content = state.draft.trim().to_string();
                if content.is_empty() || content.len() > CONTENT_MAX_BYTES {
                    return Task::none();
                }
                state.draft.clear();
                if state.tab == Tab::Geo {
                    self.post_geo_notice(content);
                } else {
                    let urgent = std::mem::take(&mut state.urgent);
                    let lifetime = state.expiry.duration().unwrap_or(Duration::from_secs(7 * 86_400));
                    self.send(Command::PostNotice { content, urgent, lifetime });
                }
            }
            NoticeMsg::Delete(id) if state.tab == Tab::Geo => {
                self.send(Command::Notes(crate::commands::NotesCommand::Delete(id)));
            }
            NoticeMsg::Delete(id) => self.send(Command::DeleteNotice(id)),
        }
        self.sync_notes_feed();
        Task::none()
    }

    /// Urgent lines whose collapse window ended. True when one went into a
    /// conversation that is not open, so the taskbar may flash.
    pub(super) fn flush_notice_alerts(&mut self) -> bool {
        let mut unseen = false;
        for (board, line) in self.notices.alerts.due(Instant::now()) {
            let conv = match board.as_str() {
                "" => Conversation::Mesh,
                cell if self.joined.contains(cell) => Conversation::Geo(cell.to_string()),
                _ => continue,
            };
            unseen |= self.inbox.push_notice(&conv, line, &self.selected);
        }
        unseen
    }

    /// The pin in the `#mesh` header, with the unseen count.
    pub(super) fn notices_button(&self) -> Element<'_, Message> {
        let unseen = self.notices.unseen_mesh();
        let (label, color) =
            if unseen > 0 { (format!("📌 {unseen}"), theme::p().orange) } else { ("📌".into(), theme::p().green) };
        let hint = if self.notices.open { "hide notices" } else { "notices" };
        super::chrome::icon(label, color, hint, Message::Notices(NoticeMsg::Toggle))
    }

    /// Shown in place of the thread while the notices are open.
    pub(super) fn notices_view(&self) -> Element<'_, Message> {
        let state = &self.notices;
        let list = if state.tab == Tab::Geo { self.geo_notices_list() } else { self.mesh_notices_list() };
        let list = match self.selected {
            Conversation::Mesh => column![self.notices_tabs(), list].spacing(10),
            _ => list,
        };
        column![
            scrollable(container(list).padding([12, 18]).max_width(760)).height(Length::Fill).style(theme::scrollbar),
            self.notice_composer(),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn mesh_notices_list(&self) -> iced::widget::Column<'_, Message> {
        let now_ms = now_millis();
        let mut list = column![text(
            "pin short notices for people around you. they hop phone to phone, even offline, and disappear on their own after a few days."
        )
        .size(12)
        .color(theme::p().gray)]
        .spacing(10);
        let posts = self.notices.mesh_posts(now_ms);
        if posts.is_empty() {
            list = list.push(text("no notices yet. pin the first notice for people around here.").size(13));
        }
        for notice in posts {
            list = list.push(notice_row(notice, now_ms));
        }
        list
    }

    /// iOS's mesh / geo scope switch, shown in `#mesh`.
    fn notices_tabs(&self) -> Element<'_, Message> {
        let tab = |label: &'static str, which: Tab| {
            button(text(label).size(12))
                .on_press(Message::Notices(NoticeMsg::Tab(which)))
                .padding([3, 10])
                .style(theme::conv_button(self.notices.tab == which))
        };
        row![tab("mesh", Tab::Mesh), tab("geo", Tab::Geo)].spacing(6).into()
    }

    fn notice_composer(&self) -> Element<'_, Message> {
        let state = &self.notices;
        let geo = state.tab == Tab::Geo;
        let mut controls = row![].spacing(6).align_y(Alignment::Center);
        // iOS: urgency is a mesh-tab choice.
        if !geo {
            let urgent_color = if state.urgent { theme::p().alert } else { theme::p().gray };
            controls = controls.push(
                button(text(if state.urgent { "⚠ urgent" } else { "urgent" }).size(12).color(urgent_color))
                    .on_press(Message::Notices(NoticeMsg::Urgent))
                    .padding([3, 8])
                    .style(theme::chip_button),
            );
        }
        let (options, chosen): (&[Expiry], Expiry) =
            if geo { (&Expiry::GEO, state.geo.expiry) } else { (&Expiry::MESH, state.expiry) };
        for &expiry in options {
            controls = controls.push(
                button(text(expiry.label()).size(12))
                    .on_press(Message::Notices(NoticeMsg::Expiry(expiry)))
                    .padding([3, 8])
                    .style(theme::conv_button(chosen == expiry)),
            );
        }
        let used = state.draft.trim().len();
        if used > CONTENT_MAX_BYTES - 112 {
            let color = if used > CONTENT_MAX_BYTES { theme::p().alert } else { theme::p().gray };
            controls = controls.push(text(format!("{used}/{CONTENT_MAX_BYTES}")).size(11).color(color));
        }
        let input = text_input(if geo { "leave a note…" } else { "post a notice…" }, &state.draft)
            .on_input(|v| Message::Notices(NoticeMsg::Draft(v)))
            .on_submit(Message::Notices(NoticeMsg::Post))
            .padding(10)
            .style(theme::composer);
        let post = button(text("PIN").size(12).font(BOLD))
            .on_press(Message::Notices(NoticeMsg::Post))
            .padding([8, 14])
            .style(theme::accent_button);
        container(column![controls, row![input, post].spacing(8).align_y(Alignment::Center)].spacing(8))
            .padding([10, 18])
            .width(Length::Fill)
            .style(theme::header_bar)
            .into()
    }
}

fn notice_row(notice: &Notice, now_ms: u64) -> Element<'_, Message> {
    let mut head =
        row![text(format!("@{}", notice.nickname)).size(12).font(BOLD).color(theme::peer_color(&notice.nickname))]
            .spacing(8)
            .align_y(Alignment::Center);
    if notice.urgent {
        head = head.push(text("urgent").size(11).color(theme::p().alert));
    }
    head = head.push(text(fades(notice.expires_at, now_ms)).size(11).color(theme::p().gray));
    head = head.push(Space::with_width(Length::Fill));
    if notice.own {
        head = head.push(
            button(text("delete").size(11))
                .on_press(Message::Notices(NoticeMsg::Delete(notice.id.clone())))
                .padding([2, 8])
                .style(theme::chip_button),
        );
    }
    let border = if notice.urgent { theme::badge_outline } else { theme::card };
    container(column![head, text(&notice.content).size(14)].spacing(4))
        .padding(10)
        .width(Length::Fill)
        .style(border)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(id: &str, urgent: bool, created_at: u64) -> Notice {
        Notice {
            id: id.into(),
            geohash: String::new(),
            content: "flood on main st".into(),
            nickname: "ranger".into(),
            created_at,
            expires_at: created_at + 3_600_000,
            urgent,
            own: false,
        }
    }

    #[test]
    fn urgent_news_lines_the_chat_once_and_collapses() {
        let (now_ms, now) = (10_000_000, Instant::now());
        let mut alerts = Alerts::default();
        alerts.arrive(notice("a", true, now_ms - 1_000), now_ms, now);
        assert!(alerts.due(now).is_empty(), "waits for the collapse window");
        let lines = alerts.due(now + COLLAPSE);
        assert_eq!(lines, [(String::new(), "📌 urgent notice from @ranger: flood on main st".to_string())]);

        alerts.arrive(notice("b", true, now_ms), now_ms, now);
        alerts.arrive(notice("c", true, now_ms), now_ms, now);
        alerts.arrive(notice("b", true, now_ms), now_ms, now);
        assert_eq!(alerts.due(now + COLLAPSE)[0].1, "📌 2 new urgent notices - open 📌 to view");
        assert_eq!(alerts.unseen(""), 3);
        alerts.mark_seen("");
        assert_eq!(alerts.unseen(""), 0);
    }

    #[test]
    fn backfill_calm_and_own_notices_never_line_the_chat() {
        let (now_ms, now) = (10_000_000, Instant::now());
        let mut alerts = Alerts::default();
        alerts.arrive(notice("old", true, now_ms - RECENT_MS - 1), now_ms, now);
        alerts.arrive(notice("calm", false, now_ms), now_ms, now);
        alerts.arrive(Notice { own: true, ..notice("mine", true, now_ms) }, now_ms, now);
        assert!(alerts.due(now + COLLAPSE).is_empty());
        assert_eq!(alerts.unseen(""), 2, "own notices are not news");
    }

    #[test]
    fn remaining_life_reads_like_ios() {
        assert_eq!(fades(1_000 + 30_000, 1_000), "fades in 1m");
        assert_eq!(fades(23 * 3_600_000 + 5, 0), "fades in 23h");
        assert_eq!(fades(5 * 86_400_000, 0), "fades in 5d");
    }
}
