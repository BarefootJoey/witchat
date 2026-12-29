//! Toasts for private messages and @mentions while witchat is in the
//! background (unfocused or in the tray), and the window/tray behavior
//! that decides what "background" means.

use super::tray::{Tray, TrayAction};
use super::{App, Message, WINDOW_ICON};
use crate::inbox::Conversation;
use crate::notify::Notifier;
use iced::{window, Task};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// One toast per conversation per this window; later ones only add unread.
const PER_CHAT_QUIET: Duration = Duration::from_secs(10);

pub(super) struct Background {
    notifier: Option<Notifier>,
    tray: Option<Tray>,
    pending: Vec<(Conversation, String)>,
    targets: HashMap<u32, Conversation>,
    next_tag: u32,
    last_toast: HashMap<Conversation, Instant>,
    pub focused: bool,
    pub hidden: bool,
    told_about_tray: bool,
    /// Mirrors the OS login entry; read once, updated by the toggle.
    pub autostart: bool,
}

impl Background {
    pub(super) fn new() -> Self {
        Self {
            notifier: Notifier::new(),
            tray: Tray::new(WINDOW_ICON),
            pending: Vec::new(),
            targets: HashMap::new(),
            next_tag: 0,
            last_toast: HashMap::new(),
            focused: true,
            hidden: false,
            told_about_tray: false,
            autostart: crate::autostart::enabled(),
        }
    }

    pub(super) fn has_tray(&self) -> bool {
        self.tray.is_some()
    }

    /// The tray menu's top line, from the once-a-minute health tick.
    pub(super) fn show_status(&self, nearby: usize, relays_online: Option<bool>) {
        if let Some(tray) = &self.tray {
            tray.show_status(&super::tray::status_line(nearby, relays_online));
        }
    }

    /// Keep the tray's "Mute notifications" check in step with the setting.
    pub(super) fn show_muted(&self, muted: bool) {
        if let Some(tray) = &self.tray {
            tray.show_muted(muted);
        }
    }

    /// Flash the taskbar for what would toast (a private message, mention or
    /// group line queued this tick) or an urgent notice, and never while
    /// notifications are off or the window sits in the tray. Other unread
    /// lines only count in the sidebar. Call before `background_tick` drains
    /// the queue.
    pub(super) fn should_flash(&self, urgent: bool, notifications_off: bool) -> bool {
        flash_due(!self.pending.is_empty(), urgent, notifications_off, self.hidden)
    }

    pub(super) fn can_notify(&self) -> bool {
        self.notifier.is_some()
    }

    /// Panic wipe: no queued toasts, none left in the OS notification history.
    pub(super) fn forget(&mut self) {
        self.pending.clear();
        self.targets.clear();
        self.last_toast.clear();
        if let Some(notifier) = &self.notifier {
            notifier.clear_history();
        }
    }
}

/// The key `conv`'s mute is kept under: a private chat's `fingerprint`, a
/// group's `group:<id>`; channels and `#mesh` are not muted per chat.
fn mute_key(conv: &Conversation, fingerprint: Option<String>) -> Option<String> {
    match conv {
        Conversation::Dm(_) => fingerprint,
        Conversation::Group(id) => Some(crate::social_local::group_key(id)),
        _ => None,
    }
}

fn flash_due(alerted: bool, urgent: bool, notifications_off: bool, hidden: bool) -> bool {
    (alerted || urgent) && !notifications_off && !hidden
}

impl App {
    pub(super) fn alert(&mut self, conv: Conversation, body: String) {
        // iOS `notifyPrivateMessage` returns early for a muted chat; a muted
        // group stays quiet the same way (no toast, no taskbar flash).
        let fingerprint = match &conv {
            Conversation::Dm(id) => self.fingerprint_of(id),
            _ => None,
        };
        if mute_key(&conv, fingerprint).is_some_and(|key| self.social.is_muted(&key)) {
            return;
        }
        self.background.pending.push((conv, body));
    }

    /// Show queued toasts (only when in the background), then act on toast
    /// clicks and tray clicks.
    pub(super) fn background_tick(&mut self) -> Task<Message> {
        let pending = std::mem::take(&mut self.background.pending);
        let away = !self.background.focused || self.background.hidden;
        if away && !self.social.notifications_off {
            for (conv, body) in pending {
                self.toast(conv, &body);
            }
        }
        let mut tasks = Vec::new();
        let clicked: Vec<u32> = self.background.notifier.as_ref().map(Notifier::clicked).unwrap_or_default();
        for tag in clicked {
            if let Some(conv) = self.background.targets.get(&tag).cloned() {
                self.select(conv);
                tasks.push(self.show_window());
            }
        }
        if crate::instance::show_requested() {
            tasks.push(self.show_window());
        }
        let actions = self.background.tray.as_ref().map(Tray::poll).unwrap_or_default();
        for action in actions {
            tasks.push(match action {
                TrayAction::Open => self.show_window(),
                TrayAction::ToggleMute => {
                    self.set_notifications_off(!self.social.notifications_off);
                    Task::none()
                }
                TrayAction::Quit => self.quit(),
            });
        }
        Task::batch(tasks)
    }

    fn toast(&mut self, conv: Conversation, body: &str) {
        let Some(notifier) = &self.background.notifier else { return };
        let now = Instant::now();
        if self.background.last_toast.get(&conv).is_some_and(|t| now.duration_since(*t) < PER_CHAT_QUIET) {
            return;
        }
        self.background.last_toast.insert(conv.clone(), now);
        self.background.next_tag = self.background.next_tag.wrapping_add(1);
        let tag = self.background.next_tag;
        notifier.show(tag, &toast_group(&conv), "witchat", body);
        self.background.targets.insert(tag, conv);
        if self.background.targets.len() > 64 {
            self.background.targets.retain(|t, _| tag.wrapping_sub(*t) < 64);
        }
    }

    /// One switch for Settings and the tray menu: saved, and both show it.
    pub(super) fn set_notifications_off(&mut self, off: bool) {
        self.social.notifications_off = off;
        self.save_social();
        self.background.show_muted(off);
        tracing::info!(muted = off, "notifications: switched");
    }

    /// The process ends right after `iced::exit`, so Bluetooth is released first.
    fn quit(&self) -> Task<Message> {
        if let Some(handle) = &self.handle {
            handle.stop();
        }
        iced::exit()
    }

    /// After a Bluetooth reset: a fresh witchat takes over once this one exits.
    pub(super) fn relaunch(&mut self) -> Task<Message> {
        self.relaunching = false;
        match crate::relaunch::spawn() {
            Ok(()) => self.quit(),
            Err(err) => {
                tracing::warn!(%err, "could not restart witchat after the Bluetooth reset");
                self.set_error(format!(
                    "Bluetooth was reset, but witchat could not restart itself ({err}); start it again."
                ));
                Task::none()
            }
        }
    }

    /// Closing hides to the tray unless the user chose to quit on close.
    pub(super) fn on_close_requested(&mut self, id: window::Id) -> Task<Message> {
        if !self.background.has_tray() || self.social.quit_on_close {
            return self.quit();
        }
        self.background.hidden = true;
        self.background.focused = false;
        if !self.background.told_about_tray {
            self.background.told_about_tray = true;
            if let Some(notifier) = &self.background.notifier {
                notifier.show(
                    0,
                    "tray",
                    "witchat is still running",
                    "it keeps relaying and receiving messages. right-click the tray icon to quit.",
                );
            }
        }
        window::change_mode(id, window::Mode::Hidden)
    }

    /// Login start: stay in the tray, or show the window when there is no
    /// tray to bring it back from.
    pub(super) fn start_hidden(&mut self, background: bool) -> Task<Message> {
        if !background {
            return Task::none();
        }
        if !self.background.has_tray() {
            return self.show_window();
        }
        self.background.hidden = true;
        self.background.focused = false;
        self.background.told_about_tray = true;
        Task::none()
    }

    pub(super) fn toggle_autostart(&mut self) {
        let on = !self.background.autostart;
        match crate::autostart::set(on) {
            Ok(()) => self.background.autostart = on,
            Err(err) => self.set_error(err),
        }
    }

    fn show_window(&mut self) -> Task<Message> {
        self.background.hidden = false;
        window::get_latest()
            .and_then(|id| window::change_mode::<Message>(id, window::Mode::Windowed).chain(window::gain_focus(id)))
    }
}

/// Windows replaces a toast with the same tag; keep one per conversation.
fn toast_group(conv: &Conversation) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    conv.hash(&mut hasher);
    format!("c{:x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::{flash_due, mute_key, Background};

    #[test]
    fn a_private_chat_mutes_by_fingerprint_a_group_by_its_key() {
        let fp = || Some("ab12".to_string());
        assert_eq!(mute_key(&Conversation::Dm("p".into()), fp()), fp());
        assert_eq!(mute_key(&Conversation::Dm("p".into()), None), None);
        assert_eq!(mute_key(&Conversation::Group("crew".into()), fp()), Some("group:crew".into()));
        assert_eq!(mute_key(&Conversation::Mesh, fp()), None);
        assert_eq!(mute_key(&Conversation::Geo("9q8yy".into()), fp()), None);
    }
    use crate::inbox::Conversation;
    use std::collections::HashMap;

    fn background(pending: usize) -> Background {
        Background {
            notifier: None,
            tray: None,
            pending: vec![(Conversation::Mesh, "x mentioned you in #mesh".into()); pending],
            targets: HashMap::new(),
            next_tag: 0,
            last_toast: HashMap::new(),
            focused: false,
            hidden: false,
            told_about_tray: false,
            autostart: false,
        }
    }

    #[test]
    fn a_queued_toast_flashes_unless_notifications_are_off() {
        assert!(background(1).should_flash(false, false));
        assert!(!background(0).should_flash(false, false), "nothing queued");
        assert!(!background(1).should_flash(false, true));
    }

    #[test]
    fn the_taskbar_flashes_only_for_what_would_toast_and_never_muted_or_in_the_tray() {
        assert!(flash_due(true, false, false, false), "a private message, mention or group line");
        assert!(flash_due(false, true, false, false), "an urgent notice");
        assert!(!flash_due(false, false, false, false), "plain unread #mesh or location lines");
        assert!(!flash_due(true, true, true, false), "notifications off (tray Mute or settings)");
        assert!(!flash_due(true, true, false, true), "hidden in the tray");
    }
}
