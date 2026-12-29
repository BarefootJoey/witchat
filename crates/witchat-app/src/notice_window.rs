//! A notice shown before witchat exits, when it was started from the desktop
//! and has no terminal to say why. Windows uses the system message box. On
//! Linux, `rfd`'s message box goes through `zenity`, which Pi OS does not ship,
//! so the reason went only to the log; there it is a small iced window, which
//! opens wherever the main window would.
//!
//! Call it only on the way out: winit allows one event loop per process, so
//! after this the main window could not open.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use iced::widget::{button, column, container, horizontal_space, row, scrollable, text};
use iced::{window, Element, Font, Length, Size, Task};

/// How serious the notice is; the Windows message box picks its icon by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Warning,
    Error,
}

const WIDTH: f32 = 520.0;
const PADDING: u16 = 24;
const TEXT_SIZE: u16 = 14;
const LINE_HEIGHT: f32 = 20.0;
/// Monospace at 14 px fits about 56 per line in 472 px; leave slack for word wraps.
const CHARS_PER_LINE: usize = 48;
/// Padding, the gap and the OK button: the height besides the text.
const CHROME: f32 = 2.0 * PADDING as f32 + 16.0 + 36.0;
const MIN_HEIGHT: f32 = 160.0;
/// Past this the text scrolls rather than the window growing off a small screen.
const MAX_HEIGHT: f32 = 440.0;

/// Show `message` and return once it is dismissed. A window that cannot open
/// is logged; the caller has already logged or returned the message itself.
pub fn show(level: Level, message: &str) {
    let message = sentence(message);
    #[cfg(target_os = "linux")]
    {
        let _ = level;
        let env = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        if !has_display(env("DISPLAY"), env("WAYLAND_DISPLAY")) {
            tracing::warn!("no display for the notice window");
            return;
        }
        // winit panics, rather than failing, when it cannot reach the display
        // it was pointed at; that panic must not replace the caller's error.
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(message))) {
            Ok(Ok(())) => {}
            Ok(Err(err)) => tracing::warn!(%err, "could not open the notice window"),
            Err(_) => tracing::warn!("the notice window failed to open"),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let level = match level {
            Level::Warning => rfd::MessageLevel::Warning,
            Level::Error => rfd::MessageLevel::Error,
        };
        rfd::MessageDialog::new().set_title("witchat").set_description(message).set_level(level).show();
    }
}

/// Winit needs an X11 or a Wayland display; with neither set it cannot open one.
fn has_display(x11: bool, wayland: bool) -> bool {
    x11 || wayland
}

/// Errors read as `anyhow` writes them, lower case with no stop; a window
/// shows a sentence.
fn sentence(message: &str) -> String {
    let message = message.trim();
    let mut chars = message.chars();
    let mut out: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => return String::new(),
    };
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// Tall enough for the wrapped text, within the bounds.
fn height(message: &str) -> f32 {
    let lines: usize = message.lines().map(|line| line.chars().count().div_ceil(CHARS_PER_LINE).max(1)).sum();
    (CHROME + lines.max(1) as f32 * LINE_HEIGHT).clamp(MIN_HEIGHT, MAX_HEIGHT)
}

#[derive(Debug, Clone, Copy)]
enum Message {
    Close,
}

struct Notice {
    message: String,
}

fn update(_notice: &mut Notice, message: Message) -> Task<Message> {
    match message {
        Message::Close => iced::exit(),
    }
}

fn view(notice: &Notice) -> Element<'_, Message> {
    let ok =
        button(text("OK").size(TEXT_SIZE)).padding([6, 20]).style(crate::theme::accent_button).on_press(Message::Close);
    let body = column![
        scrollable(text(notice.message.as_str()).size(TEXT_SIZE).line_height(LINE_HEIGHT / TEXT_SIZE as f32))
            .height(Length::Fill),
        row![horizontal_space(), ok],
    ]
    .spacing(16);
    container(body).padding(PADDING).width(Length::Fill).height(Length::Fill).style(crate::theme::main_pane).into()
}

fn run(message: String) -> iced::Result {
    let size = Size::new(WIDTH, height(&message));
    let icon = window::icon::from_file_data(crate::ui::WINDOW_ICON, None).ok();
    iced::application("witchat", update, view)
        .theme(|_| crate::theme::application())
        .default_font(Font::MONOSPACE)
        .window(window::Settings {
            size,
            position: window::Position::Centered,
            resizable: false,
            icon,
            ..window::Settings::default()
        })
        .run_with(move || (Notice { message }, Task::none()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn either_display_will_do() {
        assert!(has_display(true, false));
        assert!(has_display(false, true));
        assert!(has_display(true, true));
        assert!(!has_display(false, false));
    }

    #[test]
    fn an_error_reads_as_a_sentence() {
        assert_eq!(sentence("wrong passphrase"), "Wrong passphrase.");
        assert_eq!(sentence("  stop that one first.\n"), "Stop that one first.");
        assert_eq!(sentence("Already?"), "Already?");
        assert_eq!(sentence("ünlocked"), "Ünlocked.");
        assert_eq!(sentence(""), "");
    }

    #[test]
    fn the_window_fits_its_text_within_bounds() {
        let one = height("short");
        assert_eq!(one, MIN_HEIGHT);
        let five_lines = "x".repeat(CHARS_PER_LINE * 5);
        assert_eq!(height(&five_lines), CHROME + 5.0 * LINE_HEIGHT);
        // Padding 2 x 24, the gap 16 and the button 36, in pixels.
        assert_eq!(height(&five_lines), 200.0);
        let one_more = "x".repeat(CHARS_PER_LINE * 5 + 1);
        assert_eq!(height(&one_more), CHROME + 6.0 * LINE_HEIGHT);
        let broken = "a\nb\nc\nd\ne\nf";
        assert_eq!(height(broken), CHROME + 6.0 * LINE_HEIGHT);
        assert_eq!(height(&"x".repeat(10_000)), MAX_HEIGHT);
    }

    #[test]
    fn the_longest_notices_fit_without_scrolling() {
        let locked = "the keys on this PC are locked with a passphrase. Start witchat from a terminal, or give \
             --passphrase-file PATH, or a systemd credential named witchat-passphrase";
        let busy = "The relay service is already using Bluetooth on this PC. Only one copy of witchat can use it at a \
             time; stop that one first.";
        for message in [locked, busy] {
            assert!(height(&sentence(message)) < MAX_HEIGHT, "{message}");
        }
    }
}
