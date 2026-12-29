//! Notification-area icon, so witchat can keep relaying and receiving with
//! its window closed. Windows, and Linux when a StatusNotifier host (panel)
//! is on the session bus. Elsewhere `Tray::new` returns None and closing
//! the window quits. Linux uses tray-icon's ksni backend, not GTK.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
pub(super) enum TrayAction {
    Open,
    /// The "Mute notifications" check was clicked; the menu has already flipped it.
    ToggleMute,
    Quit,
}

/// The tray menu's top line, e.g. "3 nearby · relays online". "Nearby" is
/// phones in direct Bluetooth range; relays are left out when none is used.
pub(super) fn status_line(nearby: usize, relays_online: Option<bool>) -> String {
    let nearby = if nearby == 0 { "no one nearby".to_string() } else { format!("{nearby} nearby") };
    match relays_online {
        Some(true) => format!("{nearby} · relays online"),
        Some(false) => format!("{nearby} · relays offline"),
        None => nearby,
    }
}

#[cfg(any(windows, target_os = "linux"))]
pub(super) struct Tray {
    _icon: tray_icon::TrayIcon,
    status: tray_icon::menu::MenuItem,
    open: tray_icon::menu::MenuId,
    mute: tray_icon::menu::CheckMenuItem,
    quit: tray_icon::menu::MenuId,
    icon_events: std::sync::mpsc::Receiver<tray_icon::TrayIconEvent>,
    menu_events: std::sync::mpsc::Receiver<tray_icon::menu::MenuEvent>,
}

#[cfg(any(windows, target_os = "linux"))]
impl Tray {
    /// Must run on the thread that pumps window messages (the GUI thread).
    pub(super) fn new(png: &[u8]) -> Option<Self> {
        if !host_present() {
            return None;
        }
        match Self::build(png) {
            Ok(tray) => Some(tray),
            Err(err) => {
                tracing::warn!(error = %err, "tray icon unavailable; closing the window quits");
                None
            }
        }
    }

    fn build(png: &[u8]) -> anyhow::Result<Self> {
        use tray_icon::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
        let image = image::load_from_memory(png)?.resize(32, 32, image::imageops::FilterType::Lanczos3).to_rgba8();
        let icon = tray_icon::Icon::from_rgba(image.to_vec(), image.width(), image.height())?;
        // Shell menus follow the platform's sentence case; only the name stays lowercase.
        // Not clickable; filled in by the first health tick, a minute in.
        let status = MenuItem::new("starting…", false, None);
        let open = MenuItem::new("Open witchat", true, None);
        // Same switch as Settings -> private messages and mentions, inverted.
        let mute = CheckMenuItem::new("Mute notifications", true, false, None);
        let quit = MenuItem::new("Quit witchat", true, None);
        let menu = Menu::new();
        let line = PredefinedMenuItem::separator();
        menu.append_items(&[&status, &line, &open, &mute, &PredefinedMenuItem::separator(), &quit])?;
        let tray = tray_icon::TrayIconBuilder::new()
            .with_tooltip("witchat")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;
        // A handler replaces tray-icon's own channels; ours also wake the GUI.
        let (icon_tx, icon_events) = std::sync::mpsc::channel();
        tray_icon::TrayIconEvent::set_event_handler(Some(move |event| {
            let _ = icon_tx.send(event);
            crate::wake::wake();
        }));
        let (menu_tx, menu_events) = std::sync::mpsc::channel();
        tray_icon::menu::MenuEvent::set_event_handler(Some(move |event| {
            let _ = menu_tx.send(event);
            crate::wake::wake();
        }));
        Ok(Self {
            _icon: tray,
            status,
            open: open.id().clone(),
            mute,
            quit: quit.id().clone(),
            icon_events,
            menu_events,
        })
    }

    pub(super) fn show_status(&self, line: &str) {
        self.status.set_text(line);
    }

    /// Show the setting's state; called at start and whenever it changes.
    pub(super) fn show_muted(&self, muted: bool) {
        self.mute.set_checked(muted);
    }

    pub(super) fn poll(&self) -> Vec<TrayAction> {
        use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
        let mut actions = Vec::new();
        while let Ok(event) = self.icon_events.try_recv() {
            let open = matches!(
                event,
                TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                    | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
            );
            if open {
                actions.push(TrayAction::Open);
            }
        }
        while let Ok(event) = self.menu_events.try_recv() {
            if event.id == self.open {
                actions.push(TrayAction::Open);
            } else if event.id == *self.mute.id() {
                actions.push(TrayAction::ToggleMute);
            } else if event.id == self.quit {
                actions.push(TrayAction::Quit);
            }
        }
        actions
    }
}

#[cfg(windows)]
fn host_present() -> bool {
    true
}

/// A tray icon with no panel host would swallow close-to-hide with nothing
/// to click. Only enable the tray when a StatusNotifier watcher is up.
#[cfg(target_os = "linux")]
fn host_present() -> bool {
    let Ok(conn) = zbus::blocking::Connection::session() else {
        return false;
    };
    conn.call_method(
        Some("org.freedesktop.DBus"),
        "/",
        Some("org.freedesktop.DBus"),
        "NameHasOwner",
        &"org.kde.StatusNotifierWatcher",
    )
    .ok()
    .and_then(|reply| reply.body().deserialize().ok())
    .unwrap_or(false)
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(super) struct Tray;

#[cfg(not(any(windows, target_os = "linux")))]
impl Tray {
    pub(super) fn new(_png: &[u8]) -> Option<Self> {
        None
    }

    pub(super) fn poll(&self) -> Vec<TrayAction> {
        Vec::new()
    }

    pub(super) fn show_muted(&self, _muted: bool) {}

    pub(super) fn show_status(&self, _line: &str) {}
}

#[cfg(test)]
mod tests {
    use super::status_line;

    #[test]
    fn the_status_line_says_who_is_near_and_whether_relays_work() {
        assert_eq!(status_line(3, Some(true)), "3 nearby · relays online");
        assert_eq!(status_line(1, Some(false)), "1 nearby · relays offline");
        assert_eq!(status_line(0, Some(true)), "no one nearby · relays online");
        assert_eq!(status_line(2, None), "2 nearby");
    }
}
