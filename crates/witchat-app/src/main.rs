mod advertise;
mod app_dirs;
mod appearance;
mod autostart;
mod ble_held;
mod ble_links;
mod board_archive;
mod camera;
mod carried;
mod cli;
mod commands;
mod console_stop;
mod diag;
mod diagnostics;
mod drop_link;
mod drop_record;
mod fanout;
mod geo_dm;
mod geo_lab;
mod geo_link;
mod gossip_archive;
mod group_file;
mod gui_console;
mod history;
mod identity_store;
mod inbox;
mod instance;
#[cfg(any(test, target_os = "linux"))]
mod key_passphrase;
mod key_protect;
mod ledger;
mod link_bindings;
mod locate;
mod logging;
mod media;
mod mesh_worker;
mod mic;
mod nostr_link;
mod notes_link;
mod notice;
mod notice_window;
mod notify;
mod outbound;
mod outbox;
#[cfg(any(test, target_os = "linux"))]
mod passphrase_gate;
mod pay;
mod peer_keys;
mod peer_lookup;
mod photo;
mod power;
mod prekey_file;
mod private_file;
mod ptt_audio;
mod qr_image;
mod qr_lab;
mod reach;
mod recorder;
mod relaunch;
mod relay_mode;
mod relay_refresh;
mod relay_schedule;
mod relay_spool;
mod rendezvous_link;
mod roster;
mod route_exchange;
mod social;
mod social_local;
mod stay_awake;
mod theme;
mod tor_link;
mod ui;
mod ui_event;
mod voice;
mod wake;
mod worker_advertise;
mod worker_bridge;
mod worker_commands;
mod worker_courier;
mod worker_diag;
mod worker_gateway;
mod worker_groups;
mod worker_loop;
mod worker_notes;
mod worker_outbox;

use anyhow::{Context, Result};
use clap::Parser;
use std::path::PathBuf;
use witchat_nostr::Transport;

#[derive(Parser, Debug)]
#[command(name = "witchat", about = "Independent BitChat-compatible desktop client")]
struct Args {
    /// Terminal BLE interop spike instead of the GUI.
    #[arg(long)]
    scan: bool,

    /// Include the official debug/testnet BLE UUID.
    #[arg(long)]
    testnet: bool,

    /// Do not publish the GATT server; connect out to phones only.
    #[arg(long)]
    no_advertise: bool,

    /// Scan in windows as on battery, even when plugged in.
    #[arg(long)]
    low_power: bool,

    /// Join a Nostr geohash channel (internet fallback).
    #[arg(long)]
    geohash: Option<String>,

    /// Nickname override.
    #[arg(long)]
    nick: Option<String>,

    /// Swapped-key QR experiments: `mine`, or a phone's verify URL or QR picture.
    #[arg(long, value_name = "mine|URL|PICTURE")]
    qr_lab: Option<String>,

    /// Location-channel visibility check: heartbeat each of the cell's relays
    /// and list whom they fan out.
    #[arg(long, value_name = "GEOHASH")]
    geo_lab: Option<String>,

    /// How long `--geo-lab` listens.
    #[arg(long, value_name = "SECONDS", default_value_t = 120)]
    listen: u64,

    /// Start hidden in the tray (used by the start-at-login entry).
    #[arg(long, hide = true)]
    background: bool,

    /// Print a redacted diagnostics report (for bug reports) and exit.
    #[arg(long)]
    diag: bool,

    /// Show whether Windows still holds a connection to recently used
    /// phones (run with witchat closed) and exit.
    #[arg(long)]
    ble_links: bool,

    /// Relay for the mesh with no window, as a separate node with its own
    /// identity (for a PC or server left on).
    #[arg(long)]
    relay: bool,

    /// With --relay: let the PC sleep as usual. By default a relay holds
    /// off idle sleep while on mains power.
    #[arg(long, requires = "relay")]
    allow_sleep: bool,

    /// With --relay: share this PC's internet with the mesh (gateway), so
    /// phones with no connection of their own can use location channels.
    #[arg(long, requires = "relay")]
    gateway: bool,

    /// Linux with no session keyring: lock the keys with a passphrase,
    /// typed on the terminal (asked to set one up the first time).
    #[arg(long)]
    passphrase: bool,

    /// Linux with no session keyring: read the passphrase from the first
    /// line of this file (for a relay; keep it off the same disk).
    #[arg(long, value_name = "PATH")]
    passphrase_file: Option<std::path::PathBuf>,
}

/// Read one settings snapshot for the selected profile. Every front end
/// must have a valid relay route before it can start a worker or client.
struct Startup {
    path: PathBuf,
    social: social::Social,
    transport: Transport,
}

impl Startup {
    fn load() -> Result<Self> {
        Self::load_at(social::Social::default_path().context("no per-user data folder")?)
    }

    fn load_at(path: PathBuf) -> Result<Self> {
        let social = social::Social::load(&path)
            .with_context(|| format!("cannot check the relay settings in {}", path.display()))?;
        let transport = Transport::from_setting(social.tor_proxy.as_deref())
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("invalid tor_proxy in {}", path.display()))?;
        Ok(Self { path, social, transport })
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    if args.relay {
        app_dirs::use_profile(relay_mode::PROFILE);
    }
    if args.diag {
        return cli::run_diag();
    }
    if args.ble_links {
        return ble_links::run();
    }
    unlock_keys(&args)?;
    let startup = Startup::load().inspect_err(|err| {
        if !(args.relay || args.scan || args.geohash.is_some() || args.geo_lab.is_some() || args.qr_lab.is_some()) {
            notice_window::show(notice_window::Level::Error, &format!("Witchat did not connect. {err:#}"));
        }
    })?;
    let log_dir = logging::init(startup.social.verbose_logs)?;
    tracing::info!(
        build = %diag::report::build_line(),
        log_dir = %log_dir.display(),
        mode = if args.relay {
            "relay"
        } else if args.scan {
            "scan"
        } else if args.geohash.is_some() {
            "geohash"
        } else {
            "gui"
        },
        testnet = args.testnet,
        advertise = !args.no_advertise,
        tor = startup.transport.is_tor(),
        keep_history = startup.social.keep_history,
        key_protection = key_protect::Protection::current().describe(),
        renderer = %std::env::var("ICED_BACKEND").unwrap_or_else(|_| "default".into()),
        "witchat starting"
    );
    if let Some(source) = args.qr_lab {
        return qr_lab::run(&source);
    }
    if let Some(cell) = args.geo_lab {
        return geo_lab::run(&cell, std::time::Duration::from_secs(args.listen), startup.transport);
    }
    if let Some(geohash) = args.geohash {
        return cli::run_geohash_cli(geohash, args.nick, startup.transport);
    }
    let mode = if args.relay {
        "relay"
    } else if args.scan {
        "scan"
    } else {
        "gui"
    };
    let Some(_instance) = claim_radio(mode, args.background)? else {
        return Ok(());
    };
    let radio = mesh_worker::Radio { testnet: args.testnet, advertise: !args.no_advertise, low_power: args.low_power };
    if args.relay || args.scan {
        console_stop::install();
    }
    if args.relay {
        return relay_mode::run(radio, args.nick, !args.allow_sleep, args.gateway, startup);
    }
    if args.scan {
        return cli::run_scan_cli(radio, args.nick, startup.transport);
    }
    gui_console::release_if_unshared();
    autostart::refresh();
    ui::run_gui(radio, args.nick, args.background, startup)
}

/// Before anything reads a key: the optional Linux passphrase.
#[cfg(target_os = "linux")]
fn unlock_keys(args: &Args) -> Result<()> {
    let ask = passphrase_gate::Ask { file: args.passphrase_file.clone(), prompt: args.passphrase };
    let result = passphrase_gate::start(ask, key_protect::linux_keyring_available());
    if let Err(err) = &result {
        let windowed = !(args.relay || args.scan || std::io::IsTerminal::is_terminal(&std::io::stdin()));
        if windowed {
            notice_window::show(notice_window::Level::Error, &format!("{err:#}"));
        }
    }
    result
}

#[cfg(not(target_os = "linux"))]
fn unlock_keys(args: &Args) -> Result<()> {
    if args.passphrase || args.passphrase_file.is_some() {
        anyhow::bail!("--passphrase is for Linux with no session keyring; Windows protects the keys with DPAPI");
    }
    Ok(())
}

/// None when this run should stop because another witchat has the radio.
fn claim_radio(mode: &str, background: bool) -> Result<Option<instance::InstanceLock>> {
    let started = std::time::Instant::now();
    let owner = loop {
        match instance::claim(mode) {
            Ok(instance::Claim::Ours(lock)) => return Ok(Some(lock)),
            Ok(instance::Claim::Taken { .. }) if relaunch::is_relaunch() && started.elapsed() < relaunch::WAIT => {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            Ok(instance::Claim::Taken { owner }) => break owner,
            Err(err) => {
                tracing::warn!(%err, "single-instance lock unavailable; starting anyway");
                return Ok(Some(instance::InstanceLock::unheld()));
            }
        }
    };
    if mode == "gui" && owner == "gui" {
        if !background {
            if let Err(err) = instance::request_show() {
                tracing::warn!(%err, "could not ask the running window to show");
            }
        }
        tracing::info!("witchat is already running; asked it to show its window");
        return Ok(None);
    }
    let message = format!(
        "{} is already using Bluetooth on this PC. Only one copy of witchat can use it at a time; stop that one first.",
        instance::describe(&owner)
    );
    if mode == "gui" {
        tracing::warn!("{message}");
        notice_window::show(notice_window::Level::Warning, &message);
        return Ok(None);
    }
    anyhow::bail!(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn startup_requires_a_readable_profile_and_a_valid_route() {
        let path = social::tests::temp_path("startup");
        assert_eq!(Startup::load_at(path.clone()).unwrap().transport, Transport::Direct);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for invalid in ["not json", "[]", r#"{"tor_proxy":" "}"#, r#"{"tor_proxy":"invalid"}"#] {
            fs::write(&path, invalid).unwrap();
            assert!(Startup::load_at(path.clone()).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(Startup::load_at(path.clone()).is_err());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn wipe_preserves_only_the_configured_tor_route() {
        let path = social::tests::temp_path("tor-wipe");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"tor_proxy":"127.0.0.1:9050","verbose_logs":true}"#).unwrap();
        fs::write(social::Social::sealed_path(&path), b"unreadable").unwrap();
        let startup = Startup::load_at(path.clone()).unwrap();
        assert!(startup.social.locked());
        assert_eq!(startup.transport, Transport::Tor("127.0.0.1:9050".parse().unwrap()));
        social::Social::wipe(&path, startup.social.tor_proxy.as_deref()).unwrap();
        assert!(!social::Social::sealed_path(&path).exists());
        let after = Startup::load_at(path.clone()).unwrap();
        assert_eq!(after.transport, startup.transport);
        assert!(!after.social.locked() && !after.social.verbose_logs);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
