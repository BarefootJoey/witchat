//! The worker's main loop: radio, Nostr and timers in one `select!`, and
//! router events turned into UI events.

use crate::geo_dm::GeoDmIn;
use crate::identity_store;
use crate::ledger::Ledger;
use crate::mesh_worker::{new_router, send, Command, Delivery, Radio, UiEvent, Worker};
use crate::nostr_link::NostrIn;
use crate::outbound::Outbound;
use anyhow::Result;
use std::collections::HashSet;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};
use witchat_ble::BleCentral;
use witchat_core::{MeshEvent, MeshRouter};
use witchat_nostr::{GeoMessage, InboundDm, Transport};

const HEALTH_EVERY: Duration = Duration::from_secs(60);
const POWER_EVERY: Duration = Duration::from_secs(30);

pub(crate) async fn mesh_loop(
    radio: Radio,
    nickname: Option<String>,
    transport: Transport,
    mut cmd_rx: UnboundedReceiver<Command>,
    evt_tx: Sender<UiEvent>,
) -> Result<()> {
    let mut router = new_router(identity_store::load_or_create(nickname)?);
    crate::gossip_archive::load_into(&mut router);
    crate::board_archive::load_into(&mut router);
    let ledger = Ledger::media();
    let dm_seen = Arc::new(Ledger::nostr_dms());
    crate::relay_refresh::load_cached();
    router.restore_media_receipts(ledger.ids().into_iter().chain(dm_seen.ids()));
    send(&evt_tx, UiEvent::Notices(crate::board_archive::notices(&router, &router.board_posts())));
    send(&evt_tx, UiEvent::Status(format!("identity {}  nick {}", router.local_peer_id(), router.identity.nickname)));
    send(&evt_tx, UiEvent::Status(crate::key_protect::Protection::current().describe().into()));
    if let Some(dir) = crate::logging::log_dir() {
        send(&evt_tx, UiEvent::Status(format!("logs {}", dir.display())));
    }
    let central = connect_central(radio.testnet, &evt_tx).await;
    let mut ble_rx = central.as_ref().map(|c| c.subscribe());
    let mut diag = crate::diag::DiagState::default();
    if let Some(central) = central.as_ref() {
        let (recorded, held) = crate::ble_held::check().await;
        if !recorded.is_empty() {
            tracing::info!(left = recorded.len(), still = held.len(), "BLE: phones the last exit left connected");
            // Windows may already call them gone while they still answer the dead link.
            central.watch_leftovers(&recorded).await;
        }
        if !held.is_empty() {
            tracing::warn!(phones = held.len(), "Windows still holds connections from the last run; offering a reset");
            send(&evt_tx, UiEvent::NeedsReset(crate::ble_held::HINT.into()));
        }
    }
    let has_radio = central.is_some();
    if !has_radio {
        diag.role = "no Bluetooth adapter".into();
    }
    let out = Outbound::spawn(central, evt_tx.clone());
    let (dms, mut dm_rx): (_, UnboundedReceiver<InboundDm>) = unbounded_channel();
    let (unsent, mut unsent_rx): (_, UnboundedReceiver<String>) = unbounded_channel();
    let (group_results, mut group_rx) = unbounded_channel();
    let (gateway_in, mut gateway_rx) = unbounded_channel();
    let nostr_in = NostrIn { dms, unsent, group_results, gateway: gateway_in.clone() };
    let (geo_in, mut geo_rx): (_, UnboundedReceiver<GeoMessage>) = unbounded_channel();
    let (geo_dm_in, mut geo_dm_rx): (GeoDmIn, UnboundedReceiver<(String, InboundDm)>) = unbounded_channel();
    let (nostr, geo) = Worker::links_for(&router, transport, &nostr_in, &geo_in, &geo_dm_in, &dm_seen, &evt_tx).await;
    let geo_seed = geo.seed();
    let courier_mailbox = nostr.mailbox();
    let mut w = Worker {
        router,
        out,
        nostr,
        geo,
        evt_tx,
        blocked: HashSet::new(),
        ledger,
        dm_seen,
        nostr_in,
        geo_in,
        geo_dm_in,
        transport,
        tor_watch: None,
        relay_refresh: crate::relay_refresh::spawn(transport),
        outbox: crate::outbox::Outbox::open_default(),
        carried: crate::carried::CarriedFile::open_default(),
        peer_keys: crate::peer_keys::PeerKeysFile::open_default(),
        prekey_file: crate::prekey_file::PrekeyFile::open_default(),
        group_file: crate::group_file::GroupFile::open_default(),
        group_relay_up: false,
        diag,
        relays: Default::default(),
        stay_awake: Default::default(),
        stay_awake_wanted: false,
        bridge: crate::worker_bridge::BridgeLink::new(gateway_in.clone(), geo_seed),
        courier: crate::worker_courier::CourierLink::new(courier_mailbox, gateway_in.clone()),
        gateway: crate::worker_gateway::GatewayLink::new(gateway_in),
        route_sent: Default::default(),
        reach_sent: Default::default(),
        advertise: crate::advertise::AdvertiseRetry::new(radio.advertise),
    };
    w.router.courier.store = w.carried.load();
    w.router.courier.restore_known_keys(w.peer_keys.load());
    w.prekey_file.load_into(&mut w.router);
    w.load_groups();
    if has_radio && radio.advertise {
        w.start_advertising().await;
    } else if has_radio {
        tracing::info!("BLE role: central-only, --no-advertise");
        w.report_role("central-only: advertising off (--no-advertise)".into());
    }
    w.watch_tor();
    w.announce_me();
    w.send_announce();

    let mut announce_tick = tokio::time::interval(Duration::from_secs(15));
    let mut dm_tick = tokio::time::interval(Duration::from_secs(5));
    let mut diag_tick = tokio::time::interval(Duration::from_secs(2));
    let mut health_tick = tokio::time::interval_at(tokio::time::Instant::now() + HEALTH_EVERY, HEALTH_EVERY);
    let mut power_tick = tokio::time::interval(POWER_EVERY);
    let mut group_tick = tokio::time::interval(Duration::from_secs(15));
    loop {
        tokio::select! {
            _ = announce_tick.tick() => {
                w.check_advertising().await;
                w.send_announce();
                crate::gossip_archive::flush(&mut w.router);
                crate::board_archive::flush(&mut w.router);
                for gone in w.router.peers.expire(Duration::from_secs(90)) {
                    send(&w.evt_tx, UiEvent::PeerLost(gone.hex));
                }
            }
            _ = dm_tick.tick() => {
                let mut tick = w.router.tick_private();
                tick.events.extend(w.router.expire_pings());
                tick.events.extend(w.router.tick_board());
                tick.outbox.extend(w.router.resync_fragments());
                w.router.courier.store.prune(witchat_protocol::packet::now_millis());
                w.out.prune_spool();
                w.apply_ingest(tick);
                w.fail_over_to_nostr();
                w.expire_outbox();
                w.push_reach().await;
            }
            _ = diag_tick.tick() => w.push_diag(),
            _ = group_tick.tick() => {
                w.tick_relays().await;
                w.tick_courier();
            }
            Some(input) = gateway_rx.recv() => w.on_gateway_in(input),
            Some(result) = group_rx.recv() => w.on_group_result(result),
            _ = health_tick.tick() => w.log_health(),
            _ = power_tick.tick() => {
                if let Some(central) = w.out.central() {
                    central.set_low_power(radio.low_power || crate::power::on_battery());
                }
                w.update_stay_awake();
            }
            event = async {
                match ble_rx.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                match event {
                    Ok(event) => w.handle_ble(event),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(skipped = n, "BLE event channel lagged; frames dropped");
                    }
                    Err(_) => ble_rx = None,
                }
            }
            Some(dm) = dm_rx.recv() => {
                if let Some(id) = w.on_nostr_inbound(dm) {
                    w.outbox_acked(&id);
                }
            }
            Some(id) = unsent_rx.recv() => w.nostr_unsent(&id),
            Some(msg) = geo_rx.recv() => w.on_geo(msg),
            Some((cell, dm)) = geo_dm_rx.recv() => w.geo.dms.on_inbound(cell, dm),
            Some(cmd) = cmd_rx.recv() => match cmd {
                Command::Shutdown(done) => {
                    crate::gossip_archive::flush(&mut w.router);
                    crate::board_archive::flush(&mut w.router);
                    if let Some(central) = w.out.central() {
                        crate::ble_held::save(&central.shutdown().await);
                    }
                    let _ = done.send(());
                    return Ok(());
                }
                Command::ResetBluetooth => {
                    crate::gossip_archive::flush(&mut w.router);
                    crate::board_archive::flush(&mut w.router);
                    if w.reset_bluetooth().await {
                        return Ok(());
                    }
                }
                cmd => w.handle_command(cmd).await,
            },
        }
    }
}

async fn connect_central(testnet: bool, evt_tx: &Sender<UiEvent>) -> Option<Arc<BleCentral>> {
    let central = match BleCentral::connect_adapter().await {
        Ok(mut c) => {
            c.include_testnet(testnet);
            Arc::new(c)
        }
        Err(_) => {
            send(evt_tx, UiEvent::Error("no Bluetooth adapter - mesh radio offline".into()));
            return None;
        }
    };
    let scan_c = central.clone();
    tokio::spawn(async move {
        scan_c.maintain_scan().await;
    });
    let pump_c = central.clone();
    tokio::spawn(async move {
        let _ = pump_c.pump().await;
    });
    Some(central)
}

pub(crate) fn push_mesh(router: &MeshRouter, evt_tx: &Sender<UiEvent>, event: MeshEvent) {
    let receipt = |message_id, state| UiEvent::Receipt { message_id, state };
    let fingerprint = |id: &witchat_protocol::PeerId| {
        if let Some(fingerprint) = router.peer_fingerprint(id) {
            send(evt_tx, UiEvent::Fingerprint { id: id.hex.clone(), fingerprint });
        }
    };
    match event {
        MeshEvent::Status(s) => send(evt_tx, UiEvent::Status(s)),
        MeshEvent::PeerDiscovered(id, nick) => {
            send(evt_tx, UiEvent::Peer { id: id.hex.clone(), nick });
            fingerprint(&id);
        }
        MeshEvent::PeerKnown(id, nick) => {
            send(evt_tx, UiEvent::Known { id: id.hex.clone(), nick });
            fingerprint(&id);
        }
        MeshEvent::PeerAuthenticated(id, ok) => {
            fingerprint(&id);
            send(evt_tx, UiEvent::Authenticated { id: id.hex, ok });
        }
        MeshEvent::FavoriteNotice(id, notice) => send(
            evt_tx,
            UiEvent::FavoritedBy {
                fingerprint: router.peer_fingerprint(&id),
                npub: mesh_favorite_npub(&id, &notice),
                id: id.hex,
                on: notice.favorite,
            },
        ),
        MeshEvent::PeerLost(id) => send(evt_tx, UiEvent::PeerLost(id.hex)),
        MeshEvent::PublicMessage(line) | MeshEvent::PrivateMessage(line) => send(evt_tx, UiEvent::Line(line)),
        MeshEvent::HandshakeProgress(id, state) => send(evt_tx, UiEvent::Session { id: id.hex, state }),
        MeshEvent::Delivered(_, id) => send(evt_tx, receipt(id, Delivery::Delivered)),
        MeshEvent::Read(_, id) => send(evt_tx, receipt(id, Delivery::Read)),
        MeshEvent::DeliveryFailed(_, id) => send(evt_tx, receipt(id, Delivery::Failed)),
        MeshEvent::Error(err) => send(evt_tx, UiEvent::Error(err)),
        MeshEvent::VoiceLive { peer, live, public, .. } => {
            send(evt_tx, UiEvent::Talking { id: peer.hex, on: live, public })
        }
        MeshEvent::QrVerified(id, fingerprint, npub) => {
            send(evt_tx, UiEvent::QrVerified { id: id.hex, fingerprint, npub })
        }
        MeshEvent::QrChallenged(id) => {
            send(evt_tx, UiEvent::QrChallenged { fingerprint: router.peer_fingerprint(&id), id: id.hex })
        }
        MeshEvent::QrMismatch(id) => send(evt_tx, UiEvent::QrMismatch(id.hex)),
        MeshEvent::Pong { peer, rtt_ms, hops } => {
            let text = crate::diagnostics::pong_text(&crate::diagnostics::nick(router, &peer), rtt_ms, hops);
            send(evt_tx, UiEvent::Diagnostic { id: peer.hex, text })
        }
        MeshEvent::BoardPosts(posts) => send(evt_tx, UiEvent::Notices(crate::board_archive::notices(router, &posts))),
        MeshEvent::VouchBook(book) => send(evt_tx, UiEvent::VouchBook(book)),
        MeshEvent::BoardArrival(post) => send(
            evt_tx,
            UiEvent::NoticeArrived(crate::notice::Notice::from_post(&post, router.is_own_board_post(&post))),
        ),
        MeshEvent::PingTimeout(peer) => {
            let text = format!("no reply from {}", crate::diagnostics::nick(router, &peer));
            send(evt_tx, UiEvent::Diagnostic { id: peer.hex, text })
        }
        // Need disk access, the block list or the gateway; `Worker::apply_ingest` routes them.
        MeshEvent::FileReceived(_)
        | MeshEvent::Groups(_)
        | MeshEvent::GroupMessage { .. }
        | MeshEvent::GroupJoined { .. }
        | MeshEvent::GroupRemoved { .. }
        | MeshEvent::GroupUndelivered { .. }
        | MeshEvent::NostrCarrier { .. }
        | MeshEvent::NostrRoute { .. } => {}
    }
}

/// The npub a mesh or courier `[FAVORITED]` may bind: only one signed over
/// the sender's own Noise key (iOS, upstream #1936). The sender id is the
/// hash of the static key its handshake or seal proved, so the binding's
/// key must hash to it; a bare npub from the mesh is not trusted.
fn mesh_favorite_npub(sender: &witchat_protocol::PeerId, notice: &witchat_core::FavoriteNotice) -> Option<String> {
    if !notice.favorite {
        return None;
    }
    let binding = witchat_nostr::verify_favorited(&notice.text)?;
    let owner = witchat_protocol::PeerId::from_noise_public_key(&binding.noise);
    if owner.hex != sender.hex {
        tracing::warn!(peer = %sender.hex, "favorite: signed npub names someone else's mesh key");
        return None;
    }
    Some(binding.npub)
}

#[cfg(test)]
mod favorite_tests {
    use super::mesh_favorite_npub;
    use witchat_core::parse_favorite_notice;
    use witchat_crypto::Identity;
    use witchat_nostr::favorite_binding::signed_favorited;
    use witchat_nostr::Keys;

    #[test]
    fn a_mesh_favorite_binds_only_an_npub_signed_over_the_senders_key() {
        let (bob, mallory, nostr) = (Identity::generate("bob"), Identity::generate("mallory"), Keys::generate());
        let text = signed_favorited(&nostr, &bob.noise_public(), &bob.signing_public()).unwrap();
        let notice = parse_favorite_notice(&text).unwrap();
        let npub = mesh_favorite_npub(&bob.peer_id(), &notice);
        assert_eq!(npub, notice.npub, "bob's own binding");
        assert!(mesh_favorite_npub(&mallory.peer_id(), &notice).is_none(), "replayed by mallory");
        let bare = parse_favorite_notice(&format!("[FAVORITED]:{}", notice.npub.unwrap())).unwrap();
        assert!(mesh_favorite_npub(&bob.peer_id(), &bare).is_none(), "a bare npub is not trusted over the mesh");
        let unfav = parse_favorite_notice(&text.replacen("[FAVORITED]", "[UNFAVORITED]", 1)).unwrap();
        assert!(mesh_favorite_npub(&bob.peer_id(), &unfav).is_none());
    }
}
