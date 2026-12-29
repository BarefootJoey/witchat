//! The light/dark choice (Android's `System`, `Light`, `Dark`; witchat
//! defaults to Dark, the look it has always had) and the operating system's own preference, read directly: the
//! Windows "app mode" registry value, or the freedesktop settings portal.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    System,
    Light,
    #[default]
    Dark,
}

impl Scheme {
    pub const ALL: [Scheme; 3] = [Scheme::System, Scheme::Light, Scheme::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Scheme::System => "system",
            Scheme::Light => "light",
            Scheme::Dark => "dark",
        }
    }

    /// Whether to draw dark. `System` follows the OS and, when the OS has no
    /// preference or cannot be asked, keeps witchat's dark look.
    pub fn is_dark(self, system_dark: Option<bool>) -> bool {
        match self {
            Scheme::Light => false,
            Scheme::Dark => true,
            Scheme::System => system_dark.unwrap_or(true),
        }
    }
}

/// How the transcript is laid out (Android `ChatUiMode`): the terminal
/// stream witchat has always drawn, or messenger bubbles. Matrix stays the
/// default so an existing window does not change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transcript {
    #[default]
    Matrix,
    Bubbles,
}

impl Transcript {
    pub const ALL: [Transcript; 2] = [Transcript::Matrix, Transcript::Bubbles];

    pub fn label(self) -> &'static str {
        match self {
            Transcript::Matrix => "matrix",
            Transcript::Bubbles => "bubbles",
        }
    }
}

/// The freedesktop `org.freedesktop.appearance color-scheme` value:
/// 1 prefers dark, 2 prefers light, anything else is no preference.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn portal_prefers_dark(value: u32) -> Option<bool> {
    match value {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// Whether the OS asks apps to be dark; None when it does not say. Blocking
/// (a registry read or one D-Bus call): run it off the GUI thread.
#[cfg(windows)]
pub fn system_prefers_dark() -> Option<bool> {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

    let mut value = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let got = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut len),
        )
    };
    // Missing before Windows 10 1809 and on some stripped installs.
    got.is_ok().then_some(value == 0)
}

#[cfg(target_os = "linux")]
pub fn system_prefers_dark() -> Option<bool> {
    use zbus::blocking::Connection;
    use zbus::zvariant::OwnedValue;

    const DEST: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const IFACE: &str = "org.freedesktop.portal.Settings";
    const KEY: (&str, &str) = ("org.freedesktop.appearance", "color-scheme");

    let conn = Connection::session().map_err(|e| tracing::debug!(%e, "appearance: no session bus")).ok()?;
    let call = |method: &str| conn.call_method(Some(DEST), PATH, Some(IFACE), method, &KEY);
    // `ReadOne` is portal version 2; older portals only have `Read`, which
    // wraps the value in one more variant.
    let value: u32 = match call("ReadOne") {
        Ok(reply) => reply.body().deserialize::<OwnedValue>().ok()?.downcast_ref::<u32>().ok()?,
        Err(_) => {
            let reply = call("Read").map_err(|e| tracing::debug!(%e, "appearance: no settings portal")).ok()?;
            let outer: OwnedValue = reply.body().deserialize().ok()?;
            let inner: OwnedValue = outer.downcast_ref::<zbus::zvariant::Value>().ok()?.try_into().ok()?;
            inner.downcast_ref::<u32>().ok()?
        }
    };
    portal_prefers_dark(value)
}

/// [`system_prefers_dark`] given at most `wait`: a stalled portal must not
/// hold the window. The read finishes and is dropped if it is late.
pub fn system_prefers_dark_within(wait: std::time::Duration) -> Option<bool> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(system_prefers_dark());
    });
    rx.recv_timeout(wait).ok().flatten()
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn system_prefers_dark() -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixed_choice_wins_and_system_follows_the_os_or_stays_dark() {
        for os in [Some(true), Some(false), None] {
            assert!(!Scheme::Light.is_dark(os));
            assert!(Scheme::Dark.is_dark(os));
        }
        assert!(Scheme::System.is_dark(Some(true)));
        assert!(!Scheme::System.is_dark(Some(false)));
        assert!(Scheme::System.is_dark(None), "no preference keeps witchat dark");
    }

    #[test]
    fn the_portal_values_map_as_freedesktop_defines_them() {
        assert_eq!(portal_prefers_dark(0), None);
        assert_eq!(portal_prefers_dark(1), Some(true));
        assert_eq!(portal_prefers_dark(2), Some(false));
        assert_eq!(portal_prefers_dark(7), None);
    }

    #[test]
    fn the_setting_is_stored_by_name_and_defaults_to_dark() {
        assert_eq!(serde_json::to_string(&Scheme::Light).ok().as_deref(), Some("\"light\""));
        assert_eq!(serde_json::from_str::<Scheme>("\"dark\"").ok(), Some(Scheme::Dark));
        assert_eq!(Scheme::default(), Scheme::Dark, "an existing window keeps its look");
        assert_eq!(serde_json::to_string(&Transcript::Bubbles).ok().as_deref(), Some("\"bubbles\""));
        assert_eq!(Transcript::default(), Transcript::Matrix);
    }
}
