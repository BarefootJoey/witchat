//! Background worker: owns the BLE radio, the mesh router, and the Nostr
//! links, and talks to the GUI over two channels. Command handling lives in
//! `worker_commands`, the main loop in `worker_loop` and the events the GUI
//! hears in `ui_event`.

use crate::geo_dm::GeoDmIn;
use crate::geo_link::GeoLink;
use crate::ledger::Ledger;
use crate::nostr_link::{NostrIn, NostrLink};
use crate::outbound::Outbound;
use anyhow::Result;
use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use witchat_ble::BleEvent;
use witchat_core::router::Ingest;
use witchat_core::{ChatLine, MeshEvent, MeshRouter};
use witchat_nostr::{derive_geo_seed, GeoMessage, Transport};
use witchat_protocol::PeerId;

pub use crate::commands::{parse_command_line, Command};
pub use crate::ui_event::{Delivery, GeoSighting, UiEvent};
use crate::worker_loop::{mesh_loop, push_mesh};

pub struct MeshHandle {
    pub tx: UnboundedSender<Command>,
    pub rx: Receiver<UiEvent>,
}

/// Long enough to stop advertising and close a few links; short enough
/// that quitting never feels stuck.
const STOP_WAIT: Duration = Duration::from_secs(3);

impl MeshHandle {
    /// Have the worker release Bluetooth (`BleCentral::shutdown`) and wait
    /// for it, at most [`STOP_WAIT`]. Later calls return at once.
    pub fn stop(&self) {
        let _ = stop_worker(&self.tx);
    }
}

impl Drop for MeshHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Debug, PartialEq, Eq)]
enum StopOutcome {
    Released,
    /// The worker had already returned. A second stop (an explicit `stop`,
    /// then `Drop`) can still queue its request just before the worker
    /// drops the channel, and that request is discarded unanswered.
    AlreadyStopped,
    TimedOut,
}

fn stop_worker(tx: &UnboundedSender<Command>) -> StopOutcome {
    let (done_tx, done_rx) = mpsc::channel();
    if tx.send(Command::Shutdown(done_tx)).is_err() {
        return StopOutcome::AlreadyStopped;
    }
    match done_rx.recv_timeout(STOP_WAIT) {
        Ok(()) => StopOutcome::Released,
        Err(mpsc::RecvTimeoutError::Disconnected) => StopOutcome::AlreadyStopped,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            tracing::warn!(
                "mesh worker did not release Bluetooth in time; phones may not connect to the next run for a few minutes"
            );
            StopOutcome::TimedOut
        }
    }
}

#[cfg(windows)]
static WORKER: std::sync::OnceLock<UnboundedSender<Command>> = std::sync::OnceLock::new();

/// [`MeshHandle::stop`] for code that cannot reach the handle, such as a
/// console close handler.
#[cfg(windows)]
pub fn stop_running_worker() {
    if let Some(tx) = WORKER.get() {
        let _ = stop_worker(tx);
    }
}

/// Bluetooth options from the command line.
#[derive(Debug, Clone, Copy)]
pub struct Radio {
    /// Also use the official debug/testnet service UUID.
    pub testnet: bool,
    /// Publish our GATT server so phones can connect in (Windows, when the
    /// adapter supports it). `--no-advertise` turns it off for A/B tests.
    pub advertise: bool,
    /// Scan in windows even on mains power (`--low-power`); on battery the
    /// worker does so anyway.
    pub low_power: bool,
}

/// `transport` is fixed before any relay connects, so a Tor user never
/// touches a relay directly, even at startup.
pub fn spawn(radio: Radio, nickname: Option<String>, transport: Transport) -> Result<MeshHandle> {
    let (cmd_tx, cmd_rx) = unbounded_channel();
    #[cfg(windows)]
    let _ = WORKER.set(cmd_tx.clone());
    let (evt_tx, worker_rx) = mpsc::channel();
    let evt_rx = forward_with_wake(worker_rx)?;
    thread::Builder::new().name("witchat-mesh".into()).spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(WORKER_THREADS)
            .enable_all()
            .build()
            .expect("tokio");
        if let Err(err) = rt.block_on(mesh_loop(radio, nickname, transport, cmd_rx, evt_tx.clone())) {
            let _ = evt_tx.send(UiEvent::Error(err.to_string()));
        }
    })?;
    Ok(MeshHandle { tx: cmd_tx, rx: evt_rx })
}

/// Pass worker events through and wake the GUI for each burst. Blocks
/// while idle; the pause caps redraws while a file transfer streams
/// progress events.
fn forward_with_wake(worker_rx: Receiver<UiEvent>) -> Result<Receiver<UiEvent>> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new().name("witchat-events".into()).spawn(move || {
        while let Ok(event) = worker_rx.recv() {
            if tx.send(event).is_err() {
                return;
            }
            while let Ok(event) = worker_rx.try_recv() {
                let _ = tx.send(event);
            }
            crate::wake::wake();
            thread::sleep(WAKE_GAP);
        }
    })?;
    Ok(rx)
}

/// A router that relays only broadcast carriers whose Nostr event verifies.
pub(crate) fn new_router(identity: witchat_crypto::Identity) -> MeshRouter {
    let mut router = MeshRouter::new(identity);
    router.set_carrier_gate(Box::new(witchat_nostr::gateway::relay_gate()));
    router
}

/// Everything the worker owns. Fields are crate-visible for `worker_commands`.
pub(crate) struct Worker {
    pub(crate) router: MeshRouter,
    pub(crate) out: Outbound,
    pub(crate) nostr: NostrLink,
    pub(crate) geo: GeoLink,
    pub(crate) evt_tx: Sender<UiEvent>,
    /// Fingerprints whose files never touch disk.
    pub(crate) blocked: HashSet<String>,
    /// Private media ids already accepted, kept across restarts.
    pub(crate) ledger: Ledger,
    /// Private message ids already shown (Nostr and mesh), kept 25 h.
    pub(crate) dm_seen: Arc<Ledger>,
    pub(crate) nostr_in: NostrIn,
    pub(crate) geo_in: UnboundedSender<GeoMessage>,
    pub(crate) geo_dm_in: GeoDmIn,
    pub(crate) transport: Transport,
    /// Stops the proxy watcher when Tor is turned off.
    pub(crate) tor_watch: Option<tokio::sync::oneshot::Sender<()>>,
    /// Daily relay-directory download over the current route.
    pub(crate) relay_refresh: tokio::task::JoinHandle<()>,
    /// Sent mesh DMs not yet acknowledged, kept for 24 h.
    pub(crate) outbox: crate::outbox::Outbox,
    /// Where the router's carried courier mail is kept between runs.
    pub(crate) carried: crate::carried::CarriedFile,
    /// Where heard peers' Noise keys are kept between runs.
    pub(crate) peer_keys: crate::peer_keys::PeerKeysFile,
    pub(crate) prekey_file: crate::prekey_file::PrekeyFile,
    pub(crate) group_file: crate::group_file::GroupFile,
    /// A DM relay was connected at the last check: groups send over Nostr,
    /// and the gateway publishes deposits instead of holding them.
    pub(crate) group_relay_up: bool,
    pub(crate) diag: crate::diag::DiagState,
    pub(crate) relays: crate::relay_schedule::RelaySchedule,
    pub(crate) stay_awake: crate::stay_awake::StayAwake,
    /// The user's setting; held only while relaying on mains power.
    pub(crate) stay_awake_wanted: bool,
    pub(crate) gateway: crate::worker_gateway::GatewayLink,
    pub(crate) bridge: crate::worker_bridge::BridgeLink,
    pub(crate) courier: crate::worker_courier::CourierLink,
    /// Peers sent our Nostr route on this connection (iOS `sentNostrRouteExchanges`).
    pub(crate) route_sent: crate::route_exchange::RouteGate,
    /// The routes last sent to the window, so only changes go out.
    pub(crate) reach_sent: std::collections::BTreeMap<String, crate::reach::Reach>,
    pub(crate) advertise: crate::advertise::AdvertiseRetry,
}

impl Worker {
    /// Build the identity-dependent parts: router, Nostr inbox, geo identities.
    pub(crate) async fn links_for(
        router: &MeshRouter,
        transport: Transport,
        nostr_in: &NostrIn,
        geo_in: &UnboundedSender<GeoMessage>,
        geo_dm_in: &GeoDmIn,
        dm_seen: &Arc<Ledger>,
        evt_tx: &Sender<UiEvent>,
    ) -> (NostrLink, GeoLink) {
        let secret = router.identity.noise_secret_bytes();
        let nostr = NostrLink::start(
            &secret,
            router.identity.sender_id(),
            transport,
            nostr_in.clone(),
            dm_seen.clone(),
            evt_tx.clone(),
        )
        .await;
        let geo = GeoLink::new(
            derive_geo_seed(&secret),
            transport,
            geo_in.clone(),
            geo_dm_in.clone(),
            dm_seen.clone(),
            evt_tx.clone(),
            nostr_in.gateway.clone(),
        );
        (nostr, geo)
    }

    pub(crate) fn watch_tor(&mut self) {
        if let Some(stop) = self.tor_watch.take() {
            let _ = stop.send(());
        }
        if let Transport::Tor(proxy) = self.transport {
            self.tor_watch = Some(crate::tor_link::watch(proxy, self.evt_tx.clone()));
        }
    }

    pub(crate) fn announce_me(&self) {
        send(
            &self.evt_tx,
            UiEvent::Me {
                id: self.router.local_peer_id().hex,
                nick: self.router.identity.nickname.clone(),
                fingerprint: self.router.local_fingerprint(),
                npub: self.nostr.npub(),
            },
        );
    }

    /// Our announce, also kept for gossip sync like iOS does.
    pub(crate) fn announce_packet(&mut self) -> Option<witchat_protocol::Packet> {
        let packet = self.router.build_announce()?;
        self.router.remember_public(&packet);
        Some(packet)
    }

    /// Announce, plus our prekey bundle when its hourly rebroadcast is due.
    pub(crate) fn send_announce(&mut self) {
        if let Some(announce) = self.announce_packet() {
            self.out.send(&announce);
        }
        if let Some(bundle) = self.router.build_prekey_bundle(false) {
            self.out.send(&bundle);
        }
        self.prekey_file.save_if_dirty(&mut self.router);
    }

    pub(crate) fn apply_ingest(&mut self, ingest: Ingest) {
        self.apply_ingest_from(ingest, None);
    }

    /// `ingress`: the link the ingested packet arrived on.
    fn apply_ingest_from(&mut self, ingest: Ingest, ingress: Option<&str>) {
        for event in ingest.events {
            let Some(event) = self.through_outbox(event) else { continue };
            let Some(event) = self.on_group_event(event) else { continue };
            match event {
                MeshEvent::FileReceived(file) => self.on_file(file),
                MeshEvent::NostrCarrier { from, payload, directed } => self.on_carrier(&from, &payload, directed),
                MeshEvent::NostrRoute { peer, noise_key, text } => self.on_nostr_route(&peer, &noise_key, &text),
                MeshEvent::PeerLost(peer) => {
                    self.route_sent.forget(&peer);
                    self.out.links().unbind_peer(&peer.hex);
                    push_mesh(&self.router, &self.evt_tx, MeshEvent::PeerLost(peer));
                }
                MeshEvent::PublicMessage(line) => {
                    self.bridge_radio(&line);
                    push_mesh(&self.router, &self.evt_tx, MeshEvent::PublicMessage(line));
                }
                other => push_mesh(&self.router, &self.evt_tx, other),
            }
        }
        if let Some(key) = &ingest.duplicate {
            if self.router.link_degree > witchat_core::relay_policy::CANCEL_ABOVE_DEGREE {
                self.relays.cancel(key);
            }
        }
        if let Some(relay) = ingest.relay {
            match ingress {
                Some(link) => self.schedule_relay(relay, link),
                None => self.out.send(&relay),
            }
        }
        for packet in ingest.outbox {
            self.out.send(&packet);
        }
        if !ingest.nostr.is_empty() {
            self.nostr.send_group(ingest.nostr);
        }
        self.save_courier_state();
        self.prekey_file.save_if_dirty(&mut self.router);
    }

    pub(crate) fn update_stay_awake(&mut self) {
        let want = self.stay_awake_wanted && self.router.relay_enabled && !crate::power::on_battery();
        self.stay_awake.set(want);
    }

    fn schedule_relay(&mut self, relay: witchat_protocol::Packet, ingress: &str) {
        use rand::Rng;
        let range = witchat_core::relay_policy::relay_delay_ms(&relay, self.router.link_degree);
        let delay = Duration::from_millis(rand::thread_rng().gen_range(range));
        let key = MeshRouter::dedup_key(&relay);
        let out = self.out.clone();
        let ingress = ingress.to_string();
        self.relays.schedule(key, delay, async move { out.relay(&relay, &ingress) });
    }

    pub(crate) fn save_courier_state(&mut self) {
        if self.router.courier.store.take_dirty() {
            self.carried.save(&self.router.courier.store);
        }
        if self.router.courier.take_keys_dirty() {
            self.peer_keys.save(&self.router.courier.known_keys());
        }
    }

    pub(crate) fn on_geo(&self, msg: GeoMessage) {
        let mine = self.geo.my_pubkey(&msg.geohash) == msg.pubkey;
        send(
            &self.evt_tx,
            UiEvent::GeoSeen(GeoSighting {
                geohash: msg.geohash.clone(),
                pubkey: msg.pubkey.clone(),
                nickname: (!msg.presence).then(|| msg.nickname.clone()),
                teleported: msg.teleported,
                mine,
                history_at: msg.history.then_some(msg.created_at),
            }),
        );
        if msg.presence || msg.sample {
            return;
        }
        tracing::debug!(geohash = %msg.geohash, "geo: message");
        let line = ChatLine {
            id: msg.pubkey,
            from: msg.nickname,
            peer_id: None,
            content: msg.content,
            timestamp_ms: msg.created_at.saturating_mul(1000),
            is_self: false,
            is_private: false,
        };
        send(&self.evt_tx, UiEvent::GeoLine { geohash: msg.geohash, line });
    }

    pub(crate) fn handle_ble(&mut self, event: BleEvent) {
        let evt_tx = &self.evt_tx;
        match event {
            BleEvent::Adapter(info) => {
                send(evt_tx, UiEvent::Status(format!("adapter: {info}")));
                self.diag.adapter = Some(info);
            }
            BleEvent::Report(report) => {
                self.diag.radio = report;
                self.diag.prune_links();
            }
            BleEvent::Radio { ready, detail } => {
                // The footer shows this too, but only the log survives for a bug report.
                tracing::info!(ready, %detail, "BLE radio");
                if ready {
                    self.advertise.radio_back(std::time::Instant::now());
                    send(evt_tx, UiEvent::Status(detail));
                } else {
                    self.advertise.radio_off();
                    for gone in self.router.peers.drain() {
                        send(evt_tx, UiEvent::PeerLost(gone.hex));
                    }
                    send(evt_tx, UiEvent::Error(detail));
                }
            }
            BleEvent::PeerFound { id, name } => {
                tracing::debug!(%name, "radio saw a bitchat advertiser");
                send(evt_tx, UiEvent::Linking { id, name });
            }
            BleEvent::Connected { id, name } => {
                tracing::info!(%name, "BLE link up");
                if id.starts_with("in:") && self.advertise.phone_subscribed() {
                    tracing::info!(%name, "BLE role: a phone came back to our service; keeping it");
                    self.report_role(self.diag.role.clone());
                }
                self.out.links().up(&id, std::time::Instant::now());
                send(&self.evt_tx, UiEvent::LinkUp { id: id.clone(), name });
                // Phones list us as soon as they hear an announce; do not
                // make a returning peer wait for the 15 s timer.
                if let Some(announce) = self.announce_packet() {
                    self.out.send(&announce);
                }
                self.out.flush_spool();
            }
            BleEvent::Disconnected(id) => {
                if id == "in:bluez" {
                    self.out.links().down_inbound();
                } else {
                    self.out.links().down(&id);
                }
                send(evt_tx, UiEvent::LinkDown(id));
            }
            BleEvent::Error(err) => send(evt_tx, UiEvent::Error(err)),
            BleEvent::NeedsReset(hint) => send(evt_tx, UiEvent::NeedsReset(hint)),
            BleEvent::Frame { from, data } => {
                self.diag.frame_in(&from, data.len());
                if let Some(peer) = self.router.direct_announcer(&data) {
                    self.bind_link(&from, &peer.hex);
                }
                self.router.link_degree = self.out.links().degree();
                let neighbor = self.out.links().peer_of(&from).map(PeerId::from_hex);
                let ingest = self.router.ingest_via(&data, neighbor.as_ref());
                self.apply_ingest_from(ingest, Some(&from));
            }
        }
    }

    fn bind_link(&mut self, link: &str, peer: &str) {
        let (first, retire, bound) = {
            let mut links = self.out.links();
            let first = links.peer_of(link).is_none();
            let retire = links.bind(link, peer);
            (first, retire, links.peer_of(link).is_some())
        };
        if first && bound {
            tracing::info!(link = %link, peer = %peer, "BLE link bound to peer");
        }
        let Some(central) = self.out.central().cloned() else { return };
        for old in retire {
            self.out.links().down(&old);
            self.diag.retired_links += 1;
            let central = central.clone();
            tokio::spawn(async move {
                central.retire_duplicate(&old).await;
            });
        }
    }
}

const WAKE_GAP: Duration = Duration::from_millis(50);
/// The work is I/O-bound; one worker per core (28 on some PCs) only adds
/// threads and memory.
const WORKER_THREADS: usize = 4;

pub(crate) fn send(tx: &Sender<UiEvent>, event: UiEvent) {
    let _ = tx.send(event);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn every_worker_router_gates_broadcast_carriers() {
        let fresh = MeshRouter::new(witchat_crypto::Identity::generate("plain"));
        assert!(!fresh.has_carrier_gate());
        assert!(new_router(witchat_crypto::Identity::generate("worker")).has_carrier_gate());
    }

    #[test]
    fn stop_waits_for_the_worker_once_then_returns_at_once() {
        let (tx, mut rx) = unbounded_channel();
        let (_evt_tx, evt_rx) = mpsc::channel();
        let worker = thread::spawn(move || match rx.blocking_recv() {
            Some(Command::Shutdown(done)) => {
                thread::sleep(Duration::from_millis(100));
                let _ = done.send(());
            }
            _ => panic!("expected a shutdown"),
        });
        let handle = MeshHandle { tx, rx: evt_rx };
        let start = Instant::now();
        handle.stop();
        assert!(start.elapsed() >= Duration::from_millis(100), "stop returned before the worker answered");
        worker.join().unwrap();
        let again = Instant::now();
        drop(handle);
        assert!(again.elapsed() < Duration::from_millis(50), "a stopped worker is not waited on again");
    }

    /// `/quit` stops, then the handle's `Drop` stops again while the worker
    /// is still returning: the second request is dropped unanswered. That
    /// is not a timeout, so it must not warn that Bluetooth is still held.
    #[test]
    fn a_stop_request_dropped_by_an_exiting_worker_is_not_a_timeout() {
        let (tx, mut rx) = unbounded_channel();
        let worker = thread::spawn(move || {
            let Some(Command::Shutdown(first)) = rx.blocking_recv() else { panic!("expected a shutdown") };
            first.send(()).unwrap();
            let Some(Command::Shutdown(_second)) = rx.blocking_recv() else { panic!("expected a second shutdown") };
            // Returning drops `_second` and the receiver, as the worker does.
        });
        assert_eq!(stop_worker(&tx), StopOutcome::Released);
        let start = Instant::now();
        assert_eq!(stop_worker(&tx), StopOutcome::AlreadyStopped);
        assert!(start.elapsed() < STOP_WAIT, "returned without waiting out the timeout");
        worker.join().unwrap();
        assert_eq!(stop_worker(&tx), StopOutcome::AlreadyStopped, "a closed channel is already stopped");
    }
}
