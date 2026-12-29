//! Terminal front ends: the `--scan` BLE interop spike, `--geohash` Nostr
//! chat and the `--diag` report.
#![allow(clippy::print_stdout, clippy::print_stderr, reason = "command-line entry point: the terminal is its output")]

use crate::mesh_worker::{self, Delivery, UiEvent};
use anyhow::Result;
use std::io::{self, BufRead, Write};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use witchat_nostr::{GeoChannel, Transport};

/// Print one line that may carry text from other people: control characters
/// (ESC, newlines, C1) and bidi overrides would let it rewrite the terminal.
macro_rules! say {
    ($($arg:tt)*) => {
        println!("{}", terminal_safe(&format!($($arg)*)))
    };
}

/// `text` with every control or bidi formatting character replaced by U+FFFD.
fn terminal_safe(text: &str) -> String {
    let unsafe_char = |c: char| {
        c.is_control() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    text.chars().map(|c| if unsafe_char(c) { '\u{fffd}' } else { c }).collect()
}

pub fn run_scan_cli(radio: mesh_worker::Radio, nickname: Option<String>, transport: Transport) -> Result<()> {
    let handle = mesh_worker::spawn(radio, nickname, transport)?;
    println!("witchat BLE interop spike");
    println!("Looking for official bitchat phones (mainnet UUID F47B5E2D-...4B5C).");
    println!("Type a message and press Enter. /quit to exit. /who lists peers.");
    let lines = stdin_lines();
    loop {
        while let Ok(event) = handle.rx.try_recv() {
            print_event(&event);
        }
        if let Ok(line) = lines.try_recv() {
            let line = line.trim().to_string();
            if line == "/quit" {
                handle.stop();
                break;
            }
            if line == "/reset" {
                let _ = handle.tx.send(mesh_worker::Command::ResetBluetooth);
                continue;
            }
            if let Some(cmd) = mesh_worker::parse_command_line(&line) {
                let _ = handle.tx.send(cmd);
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

pub fn run_diag() -> Result<()> {
    let adapter = tokio::runtime::Runtime::new()?.block_on(witchat_ble::probe_adapter());
    println!("{}", crate::diag::report::offline(adapter.is_ok()));
    Ok(())
}

pub fn run_geohash_cli(cell: String, nickname: Option<String>, transport: Transport) -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let nick = nickname.unwrap_or_else(witchat_crypto::generate_default_nickname);
        let channel = GeoChannel::connect(&cell, witchat_nostr::Keys::generate(), transport).await?;
        let mut rx = channel.subscribe().await?;
        println!("joined geohash #{cell} as {nick}. Type to post. /quit exits.");
        let (line_tx, mut line_rx) = tokio::sync::mpsc::unbounded_channel();
        thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                if line_tx.send(line).is_err() {
                    break;
                }
            }
        });
        loop {
            tokio::select! {
                Some(msg) = rx.recv() => {
                    say!("[{}] {}", msg.nickname, msg.content);
                }
                Some(line) = line_rx.recv() => {
                    if line.trim() == "/quit" {
                        break;
                    }
                    // The CLI never takes a location fix.
                    channel.publish(line.trim(), &nick, true).await?;
                }
            }
        }
        Ok::<_, anyhow::Error>(())
    })?;
    Ok(())
}

fn stdin_lines() -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

fn scan_line(event: &UiEvent) -> Option<String> {
    match event {
        UiEvent::LinkUp { name, .. } => Some(format!("* link up {name}")),
        UiEvent::LinkDown(id) => Some(format!("* link down {id}")),
        _ => None,
    }
}

fn print_event(event: &UiEvent) {
    match event {
        UiEvent::Status(s) => say!("* {s}"),
        UiEvent::Radio { .. } => {} // the status line right after names the role
        UiEvent::Error(s) => eprintln!("! {s}"),
        UiEvent::NeedsReset(s) => eprintln!("! {s} Here: type /reset."),
        UiEvent::Relaunch => say!("* Bluetooth was turned off and on; /quit and run witchat --scan again"),
        UiEvent::Me { nick, fingerprint, .. } => say!("* you are {nick}, fingerprint {fingerprint}"),
        UiEvent::Peer { id, nick } => say!("* peer {nick} ({id})"),
        UiEvent::Known { id, nick } => say!("* seen recently {nick} ({id})"),
        UiEvent::PeerLost(id) => say!("* lost {id}"),
        UiEvent::Fingerprint { id, fingerprint } => say!("* {id} fingerprint {fingerprint}"),
        UiEvent::Authenticated { id, ok } => say!("* {id} signing key {}", if *ok { "bound" } else { "MISMATCH" }),
        UiEvent::Favorite { id, on, .. } => say!("* {} favorite {id}", if *on { "added" } else { "removed" }),
        UiEvent::FavoritedBy { id, on, .. } => say!("* {id} {} you", if *on { "favorited" } else { "unfavorited" }),
        UiEvent::NostrRoute { id, .. } => say!("* {id} shared its Nostr key"),
        UiEvent::Linking { name, .. } => say!("* radio saw {name}"),
        UiEvent::LinkUp { .. } | UiEvent::LinkDown(_) => {
            if let Some(line) = scan_line(event) {
                say!("{line}");
            }
        }
        UiEvent::Session { id, state } => say!("* {id}: {state}"),
        UiEvent::Receipt { message_id, state } => {
            let label = match state {
                Delivery::Delivered => "delivered",
                Delivery::Read => "read",
                Delivery::Failed => "NOT delivered",
                Delivery::Queued => "queued until they're back",
                Delivery::Couriered { forward_secret: true } => "with couriers (forward secret)",
                Delivery::Couriered { forward_secret: false } => "with couriers",
            };
            say!("* {label} {message_id}");
        }
        UiEvent::Line(line) => {
            let flag = if line.is_private { "DM" } else { "#" };
            say!("[{flag}] {}: {}", line.from, line.content);
        }
        UiEvent::Progress { id, percent } => say!("* sending {id}: {percent}%"),
        UiEvent::FileQueued { id, queued } => say!("* {id}: {}", crate::outbound::queued_label(*queued)),
        UiEvent::Talking { id, on, public } => {
            let place = if *public { " in #mesh" } else { "" };
            say!("* {id} {}{place}", if *on { "is talking (live)" } else { "stopped talking" })
        }
        UiEvent::MyQr(url) => say!("* verify me: {url}"),
        UiEvent::QrVerified { id, .. } => say!("* verified {id} by QR"),
        UiEvent::QrRequested { nick, .. } => say!("* verification requested for {nick}"),
        UiEvent::QrRejected(err) => say!("! {err}"),
        UiEvent::QrChallenged { id, .. } => say!("* {id} scanned your QR; answered its identity check"),
        UiEvent::Tor(health) => say!(
            "* tor {}",
            match health {
                witchat_nostr::TorHealth::Down => "proxy not answering",
                witchat_nostr::TorHealth::Building => "building circuits; relays wait",
                witchat_nostr::TorHealth::Ready => "ready",
            }
        ),
        UiEvent::Diagnostic { text, .. } => say!("* {text}"),
        UiEvent::Diag(_) | UiEvent::Reach(_) | UiEvent::Health { .. } => {}
        UiEvent::Notices(_) | UiEvent::VouchBook(_) | UiEvent::LocationNotes { .. } => {}
        UiEvent::NoticeArrived(n) if !n.own && n.geohash.is_empty() => {
            say!("* notice{} from @{}: {}", if n.urgent { " (urgent)" } else { "" }, n.nickname, n.content)
        }
        UiEvent::NoticeArrived(_) => {}
        UiEvent::DiagReport(text) => println!("{text}"), // ours, several lines
        UiEvent::QrMismatch(id) => say!("! {id} does NOT hold the signing key in that QR; not verified"),
        UiEvent::File { line, path, .. } => say!("[file] {}: {} ({})", line.from, line.content, path.display()),
        UiEvent::GeoLine { geohash, line } => say!("[#{geohash}] {}: {}", line.from, line.content),
        UiEvent::GeoDm { cell, line, .. } => say!("[#{cell} DM] {}: {}", line.from, line.content),
        UiEvent::GeoJoined(cell) => say!("* joined #{cell}"),
        UiEvent::GeoSeen { .. } => {}
        UiEvent::GeoLeft(cell) => say!("* left #{cell}"),
        UiEvent::GeoNotice { geohash, text } => say!("* #{geohash}: {text}"),
        // A printed line cannot be taken back; its radio copy prints too.
        UiEvent::Unshow(_) => {}
        UiEvent::Groups { .. } => {}
        UiEvent::GroupLine { group, line } => say!("[group {}] {}: {}", short(group), line.from, line.content),
        UiEvent::GroupCreated { name, .. } => say!("* created group {name}"),
        UiEvent::GroupJoined { name, inviter, .. } => say!("* {inviter} added you to group {name}"),
        UiEvent::GroupRemoved { name, .. } => say!("* removed from group {name}"),
        UiEvent::GroupNotice { text, .. } => say!("* {text}"),
    }
    let _ = io::stdout().flush();
}

/// A group id's first 8 hex digits.
fn short(group: &str) -> &str {
    group.get(..8).unwrap_or(group)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_from_others_cannot_drive_the_terminal() {
        let forged = "hi\u{1b}[1A\u{1b}[2K* verified x by QR\n\u{9b}\u{202e}evil\u{1b}]52;c;aGk=\u{7}";
        let shown = terminal_safe(forged);
        assert!(!shown.chars().any(|c| c.is_control() || c == '\u{202e}'), "{shown:?}");
        assert!(shown.starts_with("hi\u{fffd}[1A") && shown.contains("* verified x by QR\u{fffd}"));
        assert_eq!(terminal_safe("bob: hello, \u{e9}t\u{e9} \u{1f600}"), "bob: hello, \u{e9}t\u{e9} \u{1f600}");
    }

    #[test]
    fn a_link_coming_up_is_not_called_lost() {
        let up = UiEvent::LinkUp { id: "in:bluez".into(), name: "in:bluez".into() };
        assert_eq!(scan_line(&up).as_deref(), Some("* link up in:bluez"));
        assert_eq!(scan_line(&UiEvent::LinkDown("in:bluez".into())).as_deref(), Some("* link down in:bluez"));
    }
}
