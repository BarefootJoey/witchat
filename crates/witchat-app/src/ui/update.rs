//! The message dispatch: each `Message` goes to its handler here or in the
//! module that owns it (`on_card`, `on_panel`, `on_location`…).

use super::composer::focus_composer;
use super::{contact_card, files, location, panel, App, Message};
use crate::inbox::Conversation;
use crate::mesh_worker::Command;
use iced::{window, Task};
use std::time::{Duration, Instant};
use witchat_protocol::packet::now_millis;

/// iOS caps a burst at 120 s; a talker that vanished without END is stale.
const TALKING_TIMEOUT: Duration = Duration::from_secs(125);

/// Three title clicks inside this ask to wipe (iOS triple-tap).
const TRIPLE_CLICK: Duration = Duration::from_millis(1500);

/// iced has no blur event, so a click or keystroke elsewhere stands in for
/// iOS saving the nickname when its field loses focus.
fn leaves_nick_field(message: &Message) -> bool {
    matches!(
        message,
        Message::DraftChanged(_)
            | Message::Paste(_)
            | Message::Submit
            | Message::Select(_)
            | Message::OpenUnread
            | Message::TitleClicked
            | Message::PickFile
            | Message::RecordStart
            | Message::ToggleFavorite(_)
            | Message::Card(_)
            | Message::JoinGeohash(_)
            | Message::Location(location::LocMsg::Open)
    )
}

impl App {
    pub(super) fn update(&mut self, message: Message) -> Task<Message> {
        if leaves_nick_field(&message) {
            self.commit_nick_draft();
        }
        match message {
            Message::Tick => return self.on_tick(),
            Message::CloseRequested(id) => return self.on_close_requested(id),
            Message::ResetBluetooth => {
                self.reset_offer.taken();
                self.send(Command::ResetBluetooth);
            }
            Message::Focus(on) => {
                self.background.focused = on;
                if on {
                    return self.reread_system_scheme();
                }
            }
            Message::Look(msg) => return self.on_look(msg),
            Message::Resized(size) => {
                self.window_width = size.width;
                self.window_height = size.height;
            }
            Message::Escape => return self.on_escape(),
            Message::DraftChanged(value) => {
                self.draft = value;
                self.slash_pick = 0;
            }
            Message::Paste(msg) => return self.on_paste(msg),
            Message::Submit => return self.on_submit(),
            Message::NickChanged(value) => self.nick_draft = value,
            Message::NickSubmit => self.commit_nick_draft(),
            Message::Select(conv) => self.select(conv),
            Message::OpenUnread => self.open_unread(),
            Message::ToggleFavorite(id) => {
                let on = !self.fingerprint_of(&id).is_some_and(|fp| self.social.is_favorite(&fp));
                self.send(Command::Favorite { to: id, on });
            }
            Message::ToggleVerified(id) => self.toggle_verified(&id),
            Message::Card(msg) => return self.on_card(msg),
            Message::SideMenu(msg) => return self.on_side_menu(msg),
            Message::LeaveGeo(cell) => self.leave_geo(&cell),
            Message::OpenPath(path) => self.report(files::open_path(&path)),
            Message::RevealPath(path) => self.report(files::reveal_path(&path)),
            Message::PlayVoice(path) => self.toggle_voice(&path),
            Message::PickFile => return self.pick_file(),
            Message::FilePicked(Some(path)) => self.send_file(&path.to_string_lossy(), false),
            Message::FilePicked(None) => {}
            Message::DropHover(on) => self.drop_hover = on,
            Message::FileDropped(path) => self.on_dropped(path),
            Message::SlashChosen(index) => {
                self.accept_suggestion(index);
                return focus_composer();
            }
            Message::SlashKey(key) => return self.on_slash_key(key),
            Message::RecordStart => self.start_recording(),
            Message::RecordFinish(keep) => self.recorder.finish(keep),
            Message::JoinGeohash(cell) => self.join_geo(cell),
            Message::OpenUrl(url) => self.report(files::open_url(&url)),
            Message::OpenPayment(url) => self.report(files::open_payment(&url)),
            Message::TitleClicked => self.on_title_click(),
            Message::Panel(msg) => return self.on_panel(msg),
            Message::Debug(msg) => self.on_debug(msg),
            Message::Location(msg) => return self.on_location(msg),
            Message::Notices(msg) => return self.on_notices(msg),
        }
        Task::none()
    }

    fn on_tick(&mut self) -> Task<Message> {
        self.voice.poll();
        self.poll_recorder();
        self.talking.retain(|_, since| since.elapsed() < TALKING_TIMEOUT);
        self.mesh_talking.retain(|_, since| since.elapsed() < TALKING_TIMEOUT);
        self.drain_events();
        let urgent = self.flush_notice_alerts();
        if self.relaunching {
            return self.relaunch();
        }
        if self.status_seen.0 != self.status {
            self.status_seen = (self.status.clone(), Instant::now());
        }
        self.alone.update(self.radio_ready && self.roster.online_peers().next().is_none(), Instant::now());
        self.persist_history();
        self.refresh_my_qr(self.panel.tab == Some(panel::Tab::Settings));
        let flash = self.background.should_flash(urgent, self.social.notifications_off);
        let background = self.background_tick();
        let copy = self.take_report_copy();
        if flash {
            return Task::batch([background, copy, flash_taskbar()]);
        }
        Task::batch([background, copy])
    }

    fn on_submit(&mut self) -> Task<Message> {
        // Enter on a half-typed command or name takes the highlighted suggestion.
        if self.accept_suggestion(self.slash_pick) {
            return focus_composer();
        }
        let line = self.draft.trim().to_string();
        if matches!(self.command_for(&line), Some(Command::Private { ref content, .. }) if !witchat_protocol::private_fits(content))
        {
            // Keep the draft: the user may want to cut it down or save it as a file.
            self.set_error(crate::commands::DM_TOO_LONG.into());
            return Task::none();
        }
        self.draft.clear();
        if !self.run_local(&line) {
            match self.command_for(&line) {
                Some(cmd) => self.send(cmd),
                None if line.starts_with('/') => self.set_error(format!("unknown command {line:?}; type /help")),
                None => {}
            }
        }
        Task::none()
    }

    fn open_unread(&mut self) {
        let next = self
            .roster
            .online_peers()
            .chain(self.roster.offline_peers())
            .map(|p| Conversation::Dm(p.id.clone()))
            .chain(self.group_convs())
            .find(|c| self.inbox.is_unread(c));
        if let Some(conv) = next {
            self.select(conv);
        }
    }

    fn toggle_verified(&mut self, id: &str) {
        let Some(fp) = self.fingerprint_of(id) else {
            return self.set_error("fingerprint unknown until the peer announces".into());
        };
        let on = !self.social.is_verified(&fp);
        self.social.set_verified(&fp, on, now_millis());
        self.save_social();
        self.send(Command::Verified(self.social.verified_list()));
        if on {
            self.offer_route(id);
        }
    }

    /// One click opens settings; three quick clicks ask to wipe (iOS).
    fn on_title_click(&mut self) {
        let now = Instant::now();
        self.title_clicks.retain(|t| now.duration_since(*t) < TRIPLE_CLICK);
        self.title_clicks.push(now);
        self.close_sheet();
        self.set_panel_tab(Some(panel::Tab::Settings));
        if self.title_clicks.len() >= 3 {
            self.title_clicks.clear();
            self.panel.confirm_wipe = true;
        }
    }

    /// Esc closes the contact pane, but only while it is on screen (a
    /// settings or location sheet hides it).
    fn on_escape(&mut self) -> Task<Message> {
        if self.side_menu.take().is_some() {
            return Task::none();
        }
        if self.card.open && self.panel.tab.is_none() && !self.location.open {
            return self.on_card(contact_card::CardMsg::Close);
        }
        Task::none()
    }

    /// Show a failed open (file, folder, link, wallet) in the header.
    fn report(&mut self, err: Option<String>) {
        if let Some(err) = err {
            self.set_error(err);
        }
    }

    /// Save an edited nickname; a blank one rolls a new `anon####`.
    pub(super) fn commit_nick_draft(&mut self) {
        let nick = self.nick_draft.trim().to_string();
        if nick == self.nickname {
            return;
        }
        self.send(Command::SetNick(nick.clone()));
        // Settle now so the next commit does not resend (a blank would roll
        // a second name); the worker's `Me` event brings the final name.
        if nick.is_empty() {
            self.nick_draft = self.nickname.clone();
        } else {
            self.nickname = nick;
        }
    }

    pub(super) fn select(&mut self, conv: Conversation) {
        self.side_menu = None;
        if let Conversation::Dm(id) = &conv {
            self.send(Command::OpenDm(id.clone()));
        }
        if conv != self.selected {
            self.commit_alias();
            self.card = Default::default();
            self.notices.open = false;
            // An error about one chat should not sit in the next chat's
            // header; radio trouble stays until the radio is back.
            if self.radio_ready && self.error.take().is_some() {
                self.status.clear();
            }
        }
        self.set_panel_tab(None);
        self.panel.confirm_wipe = false;
        self.close_sheet();
        self.selected = conv;
        self.sync_notes_feed();
        self.inbox.open(&self.selected);
        self.send_read_receipts();
    }
}

/// Flash the taskbar button until the window is focused (no-op when focused).
fn flash_taskbar() -> Task<Message> {
    window::get_latest().and_then(|id| window::request_user_attention(id, Some(window::UserAttention::Informational)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_and_clicking_elsewhere_save_the_nickname_but_ticks_do_not() {
        assert!(leaves_nick_field(&Message::Submit));
        assert!(leaves_nick_field(&Message::DraftChanged("x".into())));
        assert!(!leaves_nick_field(&Message::Tick));
        assert!(!leaves_nick_field(&Message::NickChanged("x".into())));
    }
}
