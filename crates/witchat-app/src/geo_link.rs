//! Worker side of location channels: one Nostr client per joined geohash,
//! all feeding a single inbound queue, plus read-only sampling and (with
//! Tor) presence heartbeats.

use crate::geo_dm::{GeoDmIn, GeoDms};
use crate::ledger::Ledger;
use crate::mesh_worker::UiEvent;
use crate::tor_link;
use crate::worker_gateway::GatewayIn;
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use witchat_nostr::{
    derive_geo_keys, is_valid_geohash, Event, GeoChannel, GeoMessage, GeoSampler, RelayTap, Transport,
};

/// Cells we publish deposits to without having joined them.
const MAX_CARRY_CELLS: usize = 8;
/// A publish-only connection idle this long is closed.
const CARRY_IDLE: Duration = Duration::from_secs(10 * 60);

pub struct GeoLink {
    seed: [u8; 32],
    transport: Transport,
    channels: HashMap<String, (Arc<GeoChannel>, JoinHandle<()>)>,
    /// Read-only counting for listed cells we have not joined.
    sampler: Option<oneshot::Sender<()>>,
    sampled: Vec<String>,
    presence: Option<oneshot::Sender<()>>,
    /// Located cells; heartbeats go to the coarse ones while Tor is on.
    presence_cells: Vec<String>,
    inbound: UnboundedSender<GeoMessage>,
    evt_tx: Sender<UiEvent>,
    /// DMs to our key in each joined cell.
    pub dms: GeoDms,
    /// Location notes for the notices geo tab.
    pub notes: crate::notes_link::NotesLink,
    /// Relay events of joined cells, for the gateway to rebroadcast.
    tap: RelayTap,
    /// Our posts no relay took, for a mesh gateway to carry.
    gateway: UnboundedSender<GatewayIn>,
    /// Publish-only connections for cells mesh peers deposit to.
    carry: CarryCells,
    /// The bridge's rendezvous subscription.
    rendezvous: crate::rendezvous_link::RendezvousLink,
}

type CarryCells = Arc<tokio::sync::Mutex<HashMap<String, (Arc<GeoChannel>, Instant)>>>;

impl GeoLink {
    pub fn new(
        seed: [u8; 32],
        transport: Transport,
        inbound: UnboundedSender<GeoMessage>,
        dm_in: GeoDmIn,
        dm_seen: Arc<Ledger>,
        evt_tx: Sender<UiEvent>,
        gateway: UnboundedSender<GatewayIn>,
    ) -> Self {
        let (tap, mut taps) = tokio::sync::mpsc::unbounded_channel::<(String, Event)>();
        let relay = gateway.clone();
        let rendezvous = crate::rendezvous_link::RendezvousLink::new(transport, gateway.clone());
        tokio::spawn(async move {
            while let Some((cell, event)) = taps.recv().await {
                if relay.send(GatewayIn::Relay { cell, event: Box::new(event) }).is_err() {
                    break;
                }
            }
        });
        Self {
            seed,
            transport,
            channels: HashMap::new(),
            sampler: None,
            sampled: Vec::new(),
            presence: None,
            presence_cells: Vec::new(),
            inbound,
            dms: GeoDms::new(seed, dm_in, dm_seen, evt_tx.clone()),
            notes: crate::notes_link::NotesLink::spawn(seed, transport, evt_tx.clone()),
            evt_tx,
            tap,
            gateway,
            carry: CarryCells::default(),
            rendezvous,
        }
    }

    /// The location-channel seed, which the bridge derives its cells from.
    pub fn seed(&self) -> [u8; 32] {
        self.seed
    }

    /// Open the bridge's rendezvous for `cells`, or close it.
    pub fn set_rendezvous(&mut self, cells: Option<Vec<String>>) {
        self.rendezvous.set(cells);
    }

    /// As a bridge: publish a signed rendezvous event (ours or a mesh
    /// peer's) to `cell`, on the rendezvous connection when it is that cell's.
    pub fn publish_bridge(&self, cell: &str, event: Event) {
        let joined = self.channels.get(cell).map(|(channel, _)| channel.clone());
        let (carry, seed, transport, owned) = (self.carry.clone(), self.seed, self.transport, cell.to_string());
        self.rendezvous.publish(cell, event, move |event| {
            tokio::spawn(publish_via(joined, carry, owned, seed, transport, event));
        });
    }

    pub fn is_joined(&self, cell: &str) -> bool {
        self.channels.contains_key(cell)
    }

    /// Our per-cell public key, hex, as phones see it.
    pub fn my_pubkey(&self, cell: &str) -> String {
        derive_geo_keys(&self.seed, cell).public_key().to_hex()
    }

    pub async fn join(&mut self, cell: &str) {
        if !is_valid_geohash(cell) {
            let _ = self
                .evt_tx
                .send(UiEvent::Error(format!("#{cell} is not a geohash (digits and letters except a, i, l, o)")));
            return;
        }
        if self.is_joined(cell) {
            let _ = self.evt_tx.send(UiEvent::GeoJoined(cell.to_string()));
            return;
        }
        let keys = derive_geo_keys(&self.seed, cell);
        let channel = match GeoChannel::open(cell, keys, self.transport).await {
            Ok(channel) => Arc::new(channel),
            Err(err) => {
                let _ = self.evt_tx.send(UiEvent::Error(err.to_string()));
                let _ = self.evt_tx.send(UiEvent::GeoLeft(cell.to_string()));
                return;
            }
        };
        let sub = channel.clone();
        let inbound = self.inbound.clone();
        let errors = self.evt_tx.clone();
        let tap = self.tap.clone();
        let task = tokio::spawn(async move {
            match sub.subscribe_tapped(Some(tap)).await {
                Ok(mut rx) => {
                    while let Some(msg) = rx.recv().await {
                        if inbound.send(msg).is_err() {
                            break;
                        }
                    }
                }
                Err(err) => {
                    let _ = errors.send(UiEvent::Error(format!("location channel: {err}")));
                }
            }
        });
        self.channels.insert(cell.to_string(), (channel, task));
        tracing::info!(%cell, "geo: joined");
        let _ = self.evt_tx.send(UiEvent::GeoSeen(crate::mesh_worker::GeoSighting {
            geohash: cell.to_string(),
            pubkey: self.my_pubkey(cell),
            nickname: None,
            teleported: false,
            mine: true,
            history_at: None,
        }));
        let _ = self.evt_tx.send(UiEvent::GeoJoined(cell.to_string()));
        // Location DMs use a second set of relays; do not hold "#cell joined"
        // on them. A dead DM relay must not keep the people list on connecting.
        self.dms.open(cell, self.transport).await;
    }

    pub fn leave(&mut self, cell: &str) {
        self.drop_channel(cell);
        let _ = self.evt_tx.send(UiEvent::GeoLeft(cell.to_string()));
    }

    fn drop_channel(&mut self, cell: &str) {
        self.dms.close(cell);
        if let Some((channel, task)) = self.channels.remove(cell) {
            task.abort();
            tokio::spawn(async move {
                if let Ok(channel) = Arc::try_unwrap(channel) {
                    channel.disconnect().await;
                }
            });
        }
    }

    pub fn leave_all(&mut self) {
        let cells: Vec<String> = self.channels.keys().cloned().collect();
        for cell in cells {
            self.leave(&cell);
        }
        self.stop_sampling();
        self.stop_presence();
    }

    /// Reconnect everything through `transport` (Tor on or off). Joined
    /// channels stay joined in the UI; their clients are replaced.
    pub async fn set_transport(&mut self, transport: Transport) {
        self.transport = transport;
        witchat_nostr::relay_health::reset();
        let cells: Vec<String> = self.channels.keys().cloned().collect();
        for cell in &cells {
            self.drop_channel(cell);
        }
        for cell in &cells {
            self.join(cell).await;
        }
        self.sample(self.sampled.clone());
        self.restart_presence();
        let carry = self.carry.clone();
        tokio::spawn(async move {
            let open: Vec<_> = carry.lock().await.drain().map(|(_, (channel, _))| channel).collect();
            close_all(open).await;
        });
        self.notes.send(crate::notes_link::NotesCmd::Transport(transport));
        self.rendezvous.set_transport(transport);
    }

    /// Replace the sampled set; joined cells already count themselves.
    /// Runs in the background so relay connects never stall the mesh loop.
    pub fn sample(&mut self, cells: Vec<String>) {
        self.stop_sampling();
        self.sampled = cells.clone();
        let cells: Vec<String> = cells.into_iter().filter(|c| is_valid_geohash(c) && !self.is_joined(c)).collect();
        if cells.is_empty() {
            return;
        }
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
        let inbound = self.inbound.clone();
        let transport = self.transport;
        tokio::spawn(async move {
            let (sampler, mut rx) = match GeoSampler::start(&cells, transport).await {
                Ok(started) => started,
                Err(err) => {
                    tracing::warn!(%err, "geo: sampling failed");
                    return;
                }
            };
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    msg = rx.recv() => {
                        let Some(msg) = msg else { break };
                        if inbound.send(msg).is_err() {
                            break;
                        }
                    }
                }
            }
            sampler.stop().await;
        });
        self.sampler = Some(stop_tx);
    }

    fn stop_sampling(&mut self) {
        if let Some(stop) = self.sampler.take() {
            let _ = stop.send(());
        }
    }

    /// The cells around the latest location fix (empty once access is removed).
    pub fn set_presence_cells(&mut self, cells: Vec<String>) {
        self.presence_cells = cells;
        self.restart_presence();
    }

    fn restart_presence(&mut self) {
        self.stop_presence();
        let Transport::Tor(proxy) = self.transport else {
            return;
        };
        let cells: Vec<String> = self.presence_cells.iter().filter(|c| tor_link::sends_presence(c)).cloned().collect();
        if !cells.is_empty() {
            tracing::info!(cells = cells.len(), "presence: heartbeats on");
            self.presence = Some(tor_link::heartbeat(self.seed, proxy, cells, self.evt_tx.clone()));
        }
    }

    fn stop_presence(&mut self) {
        if let Some(stop) = self.presence.take() {
            let _ = stop.send(());
        }
    }

    /// Publish in the background; returns false when not joined.
    pub fn publish(&self, cell: &str, text: &str, nickname: &str, teleported: bool) -> bool {
        let Some((channel, _)) = self.channels.get(cell) else {
            return false;
        };
        let channel = channel.clone();
        let text = text.to_string();
        let nickname = nickname.to_string();
        let evt_tx = self.evt_tx.clone();
        let gateway = self.gateway.clone();
        let cell = cell.to_string();
        tokio::spawn(async move {
            let event = match channel.build_post(&text, &nickname, teleported) {
                Ok(event) => event,
                Err(err) => {
                    let _ = evt_tx.send(UiEvent::Error(format!("location post failed: {err}")));
                    return;
                }
            };
            let result = channel.publish_event(&event).await;
            channel.refresh_relays().await;
            match result {
                Ok(sent) => {
                    tracing::info!(accepted = sent.accepted.len(), refused = sent.refused.len(), "geo: posted");
                    for (relay, why) in &sent.refused {
                        tracing::debug!(%relay, %why, "geo: relay refused post");
                    }
                }
                Err(err) => {
                    // The worker tries a mesh gateway before reporting it.
                    tracing::warn!(%err, "geo: publish failed");
                    let error = err.to_string();
                    let _ = gateway.send(GatewayIn::Unsent { cell, event: Box::new(event), error });
                }
            }
        });
        true
    }

    /// A message a mesh gateway carried, for a cell we joined, the first
    /// time it is offered.
    pub fn carried(&self, cell: &str, event: &Event) -> Option<GeoMessage> {
        self.channels.get(cell)?.0.carried(event)
    }

    /// As a gateway: publish a mesh peer's verified event to its cell's
    /// relays, through the joined channel or a publish-only one.
    pub fn publish_carried(&self, cell: &str, event: Event) {
        let joined = self.channels.get(cell).map(|(channel, _)| channel.clone());
        let (carry, seed, transport) = (self.carry.clone(), self.seed, self.transport);
        tokio::spawn(publish_via(joined, carry, cell.to_string(), seed, transport, event));
    }
}

/// Send a finished event through the joined channel, else a publish-only one.
async fn publish_via(
    joined: Option<Arc<GeoChannel>>,
    carry: CarryCells,
    cell: String,
    seed: [u8; 32],
    transport: Transport,
    event: Event,
) {
    let channel = match joined {
        Some(channel) => channel,
        None => match carry_channel(&carry, &cell, seed, transport).await {
            Some(channel) => channel,
            None => return,
        },
    };
    match channel.publish_event(&event).await {
        Ok(sent) => tracing::info!(accepted = sent.accepted.len(), "gateway: carried event published"),
        Err(err) => tracing::debug!(%err, "gateway: carried event not published"),
    }
}

/// The cell's publish-only connection, opened on first use and closed after
/// `CARRY_IDLE` unused; None past `MAX_CARRY_CELLS` busy cells.
async fn carry_channel(
    carry: &CarryCells,
    cell: &str,
    seed: [u8; 32],
    transport: Transport,
) -> Option<Arc<GeoChannel>> {
    let mut cells = carry.lock().await;
    let now = Instant::now();
    let idle: Vec<String> =
        cells.iter().filter(|(_, (_, used))| now.duration_since(*used) >= CARRY_IDLE).map(|(k, _)| k.clone()).collect();
    let closed: Vec<_> = idle.iter().filter_map(|k| cells.remove(k)).map(|(c, _)| c).collect();
    tokio::spawn(close_all(closed));
    if let Some((channel, used)) = cells.get_mut(cell) {
        *used = now;
        return Some(channel.clone());
    }
    if cells.len() >= MAX_CARRY_CELLS {
        tracing::debug!(%cell, "gateway: too many cells to publish for; deposit dropped");
        return None;
    }
    let channel = match GeoChannel::open(cell, derive_geo_keys(&seed, cell), transport).await {
        Ok(channel) => Arc::new(channel),
        Err(err) => {
            tracing::debug!(%err, "gateway: cannot open a cell to publish in");
            return None;
        }
    };
    cells.insert(cell.to_string(), (channel.clone(), now));
    Some(channel)
}

async fn close_all(channels: impl IntoIterator<Item = Arc<GeoChannel>>) {
    for channel in channels {
        if let Ok(channel) = Arc::try_unwrap(channel) {
            channel.disconnect().await;
        }
    }
}
