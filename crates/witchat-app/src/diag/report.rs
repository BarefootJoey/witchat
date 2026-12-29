//! Reports for public issues use counters, fixed labels and report-local
//! numbers. Never copy free text from logs, drivers, peers or relays.

use super::redact::Labels;
use super::{human_bytes, human_duration, Snapshot};
use crate::outbound::SendStats;
use crate::social::Social;
use std::fmt::Write as _;
use std::path::Path;
use std::time::SystemTime;
use witchat_core::MeshStats;
use witchat_nostr::Transport;

/// `witchat 0.4.0 (abc123def456) windows/x86_64`.
pub fn build_line() -> String {
    format!(
        "witchat {} ({}) {}/{}",
        env!("CARGO_PKG_VERSION"),
        env!("WITCHAT_GIT_REV"),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// The live report behind "Copy diagnostics report".
pub fn live(snap: &Snapshot) -> String {
    let mut r = header("live");
    let mut peer_ids = Labels::default();
    radio(&mut r, snap, &mut peer_ids);
    mesh(&mut r, snap);
    let _ = writeln!(r, "\n[for the mesh]");
    for (label, value) in snap.contribution_lines() {
        let _ = writeln!(r, "{label}: {value}");
    }
    peers(&mut r, snap, &mut peer_ids);
    relays(&mut r, snap);
    r
}

/// `witchat --diag`: what can be checked without starting the mesh.
pub fn offline(adapter_available: bool) -> String {
    let mut r = header("offline");
    let _ = writeln!(r, "adapter available: {}", yes(adapter_available));
    let _ = writeln!(r, "advertising: {}", if cfg!(any(windows, target_os = "linux")) { "supported" } else { "no" });
    let _ = writeln!(r, "key protection: {}", crate::key_protect::Protection::current().describe());
    let _ = writeln!(r, "identity: {}", if crate::identity_store::exists() { "present" } else { "not created yet" });
    preferences(&mut r, Social::default_path().as_deref());
    r
}

fn preferences(r: &mut String, path: Option<&Path>) {
    let Some(settings) = path.and_then(|p| Social::preferences(p).ok()) else {
        let _ = writeln!(r, "settings: unavailable");
        return;
    };
    let tor = match Transport::from_setting(settings.tor_proxy.as_deref()) {
        Ok(Transport::Tor(_)) => "on",
        Ok(Transport::Direct) => "off",
        Err(_) => "invalid proxy",
    };
    let _ = writeln!(r, "tor: {tor}");
    let _ = writeln!(r, "verbose logs: {}", settings.verbose_logs);
}

fn header(kind: &str) -> String {
    let mut r = String::new();
    let _ = writeln!(r, "witchat diagnostics ({kind})");
    let _ = writeln!(r, "build: {}", build_line());
    let _ = writeln!(r, "generated: {}", crate::logging::utc_stamp(SystemTime::now()));
    r
}

fn radio<'a>(r: &mut String, s: &'a Snapshot, peer_ids: &mut Labels<'a>) {
    let radio = &s.radio;
    let mut devices = Labels::default();
    let _ = writeln!(r, "uptime: {}", human_duration(s.uptime));
    let _ = writeln!(r, "\n[radio]");
    let _ = writeln!(r, "adapter available: {}", yes(s.adapter.is_some()));
    let _ = writeln!(r, "role: {}", if s.advertising { "central + peripheral" } else { "central only" });
    let _ = writeln!(
        r,
        "scanning: {}{}  ads in range: {}  bitchat: {}  links: {} out / {} in (max {})  attaching: {}  duplicates retired: {}",
        yes(radio.scanning),
        if radio.low_power { " (battery duty cycle)" } else { "" },
        radio.ads_seen,
        radio.bitchat.len(),
        radio.outbound(),
        radio.inbound(),
        radio.max_links,
        radio.attaching,
        s.retired_links
    );
    for link in &radio.links {
        let (frames_in, bytes_in) = s.frames_in.get(&link.id).copied().unwrap_or_default();
        let _ = writeln!(
            r,
            "  link {}  peer {}  write {}  rssi {}  up {}  heard {}  out {} ({})  in {} ({})",
            devices.number(&link.id),
            s.link_peers.get(&link.id).map_or("-".into(), |id| peer_ids.number(id).to_string()),
            link.max_write.map_or("?".into(), |n| n.to_string()),
            link.rssi.map_or("-".into(), |n| n.to_string()),
            human_duration(link.up_for),
            link.heard_ago.map_or("-".into(), human_duration),
            link.frames_out,
            human_bytes(link.bytes_out),
            frames_in,
            human_bytes(bytes_in),
        );
    }
    for seen in &radio.bitchat {
        let _ = writeln!(
            r,
            "  seen {}  rssi {}{}{}",
            devices.number(&seen.id),
            seen.rssi.map_or("-".into(), |n| n.to_string()),
            if seen.linked { "  linked" } else { "" },
            seen.retry_in.map_or(String::new(), |d| format!("  retry in {}", human_duration(d))),
        );
    }
}

fn mesh(r: &mut String, s: &Snapshot) {
    let m = &s.mesh;
    let _ = writeln!(r, "\n[mesh]");
    let _ = writeln!(r, "relaying: {}  tor: {}  verbose logs: {}", yes(s.relaying), yes(s.tor), yes(s.verbose));
    let _ = writeln!(r, "received {}: {}", m.received_total(), MeshStats::line(&m.received));
    let _ = writeln!(r, "relayed: {}", m.relayed);
    let _ = writeln!(r, "dropped {}: {}", m.dropped_total(), MeshStats::line(&m.drops));
    let _ = writeln!(r, "queued {}: {}", s.sent_total(), sent_line(&s.sent));
    let sync = m.sync;
    let _ = writeln!(
        r,
        "sync: asked {}  answered {}  sent {}  rate-limited {}  holding {} announces, {} messages, {} group messages, {} prekey bundles, {} fragments",
        sync.asked,
        sync.answered,
        sync.sent,
        sync.rate_limited,
        sync.held_announces,
        sync.held_messages,
        sync.held_group_messages,
        sync.held_bundles,
        sync.held_fragments
    );
    let confirmed = s.topology.edges.iter().filter(|e| e.confirmed).count();
    let _ = writeln!(
        r,
        "topology: {} nodes, {} links ({} confirmed)",
        s.topology.nodes().len(),
        s.topology.edges.len(),
        confirmed
    );
    let _ = writeln!(r, "courier mail carried: {}  outbox waiting: {}", s.courier, s.outbox);
    let _ = writeln!(r, "prekeys: {}", s.prekey_line());
}

fn peers<'a>(r: &mut String, s: &'a Snapshot, peer_ids: &mut Labels<'a>) {
    let _ =
        writeln!(r, "\n[peers] {} known, {} direct, {} secured sessions", s.peers.len(), s.direct_peers(), s.secured);
    for p in &s.peers {
        let _ = writeln!(
            r,
            "  peer {}  {}{}{}  session {}  seen {} ago  caps {}",
            peer_ids.number(&p.id),
            if p.direct { "direct" } else { "relayed" },
            if p.connected { " online" } else { "" },
            if p.verified { " signed" } else { " UNSIGNED" },
            p.session,
            human_duration(p.seen),
            if p.caps.raw == 0 { "-".into() } else { p.caps.names().join(",") },
        );
    }
}

fn relays(r: &mut String, s: &Snapshot) {
    let _ = writeln!(r, "\n[relays] {}", s.relay_summary());
    for relay in s.relays.iter().filter(|r| r.state != witchat_nostr::relay_health::RelayState::Healthy) {
        let _ = writeln!(r, "  {}  ok {}  failed {}", relay.state.label(), relay.ok, relay.failures);
    }
}

fn sent_line(sent: &SendStats) -> String {
    let mut line = MeshStats::line(&sent.queued);
    if sent.no_link > 0 {
        let _ = write!(line, "  (with no link up: {})", sent.no_link);
    }
    line
}

fn yes(on: bool) -> &'static str {
    if on {
        "yes"
    } else {
        "no"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn offline_report_reads_only_flags_and_never_migrates_a_legacy_store() {
        let path = crate::social::tests::temp_path("diag");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let legacy = r#"{"favorites":["private"],"tor_proxy":"127.0.0.1:9150","verbose_logs":true}"#;
        fs::write(&path, legacy).unwrap();
        let mut report = String::new();
        preferences(&mut report, Some(&path));
        assert_eq!(report, "tor: on\nverbose logs: true\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), legacy);
        assert!(!Social::sealed_path(&path).exists());
        fs::write(&path, r#"{"tor_proxy":"private"}"#).unwrap();
        report.clear();
        preferences(&mut report, Some(&path));
        assert_eq!(report, "tor: invalid proxy\nverbose logs: false\n");
        fs::write(&path, "invalid").unwrap();
        report.clear();
        preferences(&mut report, Some(&path));
        assert_eq!(report, "settings: unavailable\n");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
