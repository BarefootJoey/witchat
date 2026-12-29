//! Background BLE writer. GATT writes can take hundreds of milliseconds per
//! link, so the mesh loop only enqueues frames here and keeps reading.
//!
//! Two lanes: control traffic (handshakes, acks, DMs, announces, relays) and
//! bulk transfers (files). A file goes out one fragment at a time and any
//! control packet that arrives meanwhile is sent before the next fragment, so
//! a 1 MiB photo can never starve a handshake or a delivery ack.
//!
//! Packets are cut into frames only when they are about to go out, sized to
//! the links' negotiated write size so each frame is one radio packet.

use crate::fanout::{self, Plan};
use crate::link_bindings::LinkBindings;
use crate::mesh_worker::UiEvent;
use crate::relay_spool::RelaySpool;
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use witchat_ble::BleCentral;
use witchat_core::frames_for_link;
use witchat_protocol::{MessageType, Packet};

/// Packets larger than this (about 16 default fragments) ride the bulk lane.
const BULK_BYTES: usize = 16 * 469;
/// Progress events per transfer (every 5 %).
const PROGRESS_STEPS: usize = 20;

/// How much of a packet reached the radio: each frame counts once some
/// link's queue took it. Queued is not delivered; nothing here says a
/// phone heard it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Queued {
    /// Every frame reached at least one link.
    All,
    /// Some frames reached no link, so no receiver can rebuild it.
    Partly,
    /// No frame reached any link.
    None,
}

impl Queued {
    fn of(frames: usize, missed: usize) -> Self {
        match missed {
            0 if frames > 0 => Queued::All,
            m if m >= frames => Queued::None,
            _ => Queued::Partly,
        }
    }
}

/// What a chat line says once its file is done going to the radio.
pub fn queued_label(queued: Queued) -> &'static str {
    match queued {
        Queued::All => "sent",
        Queued::Partly => "partly sent - a link dropped part-way, send it again",
        Queued::None => "not sent - no Bluetooth link took it",
    }
}

/// Where frames go: the live BLE links, or a test double.
pub(crate) trait FrameSink: Send + Sync + 'static {
    /// Send on every link not in `skip`; returns how many accepted.
    fn broadcast(&self, frame: &[u8], skip: &[String]) -> impl Future<Output = usize> + Send;
    /// Smallest single-write size across links, once negotiated.
    fn write_limit(&self) -> impl Future<Output = Option<usize>> + Send;
}

impl FrameSink for BleCentral {
    async fn broadcast(&self, frame: &[u8], skip: &[String]) -> usize {
        BleCentral::broadcast(self, frame, skip).await.unwrap_or(0)
    }

    async fn write_limit(&self) -> Option<usize> {
        BleCentral::write_limit(self).await
    }
}

struct Job {
    packet: Packet,
    plan: Plan,
    /// Tell the user when no live link accepted the packet.
    report: bool,
    /// Chat line whose send progress the UI shows.
    progress: Option<String>,
}

impl Job {
    fn skip(&self, frames: usize) -> Vec<String> {
        let mut skip = self.plan.skip.clone();
        if frames == 1 {
            skip.extend(self.plan.skip_single.iter().cloned());
        }
        skip
    }
}

/// What we queued for the radio since start, by packet type.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SendStats {
    pub queued: BTreeMap<&'static str, u64>,
    /// Packets that reached no link (none was up).
    pub no_link: u64,
    /// Directed packets held for a link (see `relay_spool`).
    pub spooled: u64,
    /// Held packets sent once a link came up.
    pub spool_sent: u64,
}

#[derive(Clone)]
pub struct Outbound {
    lanes: Option<(UnboundedSender<Job>, UnboundedSender<Job>)>,
    evt_tx: Sender<UiEvent>,
    central: Option<Arc<BleCentral>>,
    stats: Arc<Mutex<SendStats>>,
    links: Arc<Mutex<LinkBindings>>,
    spool: Arc<Mutex<RelaySpool>>,
}

impl Outbound {
    pub fn spawn(central: Option<Arc<BleCentral>>, evt_tx: Sender<UiEvent>) -> Self {
        let stats = Arc::new(Mutex::new(SendStats::default()));
        let (links, spool) = (Arc::default(), Arc::default());
        let Some(radio) = central.clone() else {
            return Self { lanes: None, evt_tx, central, stats, links, spool };
        };
        let (urgent_tx, urgent_rx) = unbounded_channel();
        let (bulk_tx, bulk_rx) = unbounded_channel();
        tokio::spawn(run(radio, urgent_rx, bulk_rx, evt_tx.clone(), stats.clone()));
        Self { lanes: Some((urgent_tx, bulk_tx)), evt_tx, central, stats, links, spool }
    }

    pub fn central(&self) -> Option<&Arc<BleCentral>> {
        self.central.as_ref()
    }

    pub fn stats(&self) -> SendStats {
        self.stats.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// Which peer each live link reaches; the worker keeps it current.
    pub fn links(&self) -> MutexGuard<'_, LinkBindings> {
        self.links.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Queue a protocol packet (announce, handshake, sync).
    pub fn send(&self, packet: &Packet) {
        self.enqueue(packet, None, false, None);
    }

    /// Queue a packet to relay; it skips the link it arrived on and every
    /// other link to the same peer.
    pub fn relay(&self, packet: &Packet, ingress: &str) {
        self.enqueue(packet, Some(ingress), false, None);
    }

    /// Queue a packet the user sent; surfaces an error if nothing was linked.
    pub fn send_reported(&self, packet: &Packet) {
        self.enqueue(packet, None, true, None);
    }

    /// Queue a file; the UI shows progress on the chat line `line_id`.
    pub fn send_file(&self, packet: &Packet, line_id: &str) {
        self.enqueue(packet, None, true, Some(line_id.to_string()));
    }

    /// A link came up: send what was held for one, if still fresh.
    pub fn flush_spool(&self) {
        let held = self.spool.lock().map(|mut s| s.drain(Instant::now())).unwrap_or_default();
        if !held.is_empty() {
            tracing::info!(packets = held.len(), "relay spool: sending held directed packets");
            if let Ok(mut stats) = self.stats.lock() {
                stats.spool_sent += held.len() as u64;
            }
        }
        for packet in &held {
            self.send(packet);
        }
    }

    pub fn prune_spool(&self) {
        if let Ok(mut spool) = self.spool.lock() {
            spool.prune(Instant::now());
        }
    }

    fn enqueue(&self, packet: &Packet, ingress: Option<&str>, report: bool, progress: Option<String>) {
        let type_name = MessageType::from_u8(packet.type_id).map_or("unknown", |t| t.as_str());
        let plan = fanout::plan(packet, &self.links().views(), ingress);
        if plan.spool {
            self.hold(packet);
        }
        if let Ok(mut stats) = self.stats.lock() {
            *stats.queued.entry(type_name).or_default() += 1;
            if self.lanes.is_none() {
                stats.no_link += 1;
            }
        }
        let Some((urgent, bulk)) = &self.lanes else {
            outcome(&self.evt_tx, progress.as_ref(), report, Queued::None);
            return;
        };
        let large = packet.encode(false).is_some_and(|b| b.len() > BULK_BYTES);
        let lane = if progress.is_some() || large { bulk } else { urgent };
        let _ = lane.send(Job { packet: packet.clone(), plan, report, progress });
    }

    fn hold(&self, packet: &Packet) {
        let Some(recipient) = fanout::recipient(packet) else { return };
        let held = self
            .spool
            .lock()
            .is_ok_and(|mut s| s.hold(packet, recipient.clone(), fanout::message_id(packet), Instant::now()));
        if held {
            tracing::debug!(peer = %recipient, ty = packet.type_id, "relay spool: holding directed packet until a link comes up");
            if let Ok(mut stats) = self.stats.lock() {
                stats.spooled += 1;
            }
        }
    }
}

/// A file part-way out. Frames are cut when it reaches the front.
struct Transfer {
    job: Job,
    frames: Option<Vec<Vec<u8>>>,
    next: usize,
    /// Most links any one frame reached, for the log.
    delivered: usize,
    /// Frames no link took.
    missed: usize,
    reported_step: usize,
    started: Instant,
}

impl Transfer {
    fn new(job: Job) -> Self {
        Self { job, frames: None, next: 0, delivered: 0, missed: 0, reported_step: 0, started: Instant::now() }
    }
}

async fn run<S: FrameSink>(
    sink: Arc<S>,
    mut urgent: UnboundedReceiver<Job>,
    mut bulk_rx: UnboundedReceiver<Job>,
    evt_tx: Sender<UiEvent>,
    stats: Arc<Mutex<SendStats>>,
) {
    let mut bulk: VecDeque<Transfer> = VecDeque::new();
    loop {
        while let Ok(job) = urgent.try_recv() {
            send_all(&*sink, &job, &evt_tx, &stats).await;
        }
        while let Ok(job) = bulk_rx.try_recv() {
            bulk.push_back(Transfer::new(job));
        }
        if let Some(transfer) = bulk.front_mut() {
            if step(&*sink, transfer, &evt_tx).await {
                bulk.pop_front();
            }
            continue;
        }
        tokio::select! {
            biased;
            job = urgent.recv() => match job {
                Some(job) => send_all(&*sink, &job, &evt_tx, &stats).await,
                None => break,
            },
            job = bulk_rx.recv() => match job {
                Some(job) => bulk.push_back(Transfer::new(job)),
                None => break,
            },
        }
    }
}

async fn send_all<S: FrameSink>(sink: &S, job: &Job, evt_tx: &Sender<UiEvent>, stats: &Mutex<SendStats>) {
    let frames = frames_for_link(&job.packet, sink.write_limit().await);
    let skip = job.skip(frames.len());
    let mut missed = 0;
    for frame in &frames {
        if sink.broadcast(frame, &skip).await == 0 {
            missed += 1;
        }
    }
    let queued = Queued::of(frames.len(), missed);
    if queued == Queued::None {
        if let Ok(mut stats) = stats.lock() {
            stats.no_link += 1;
        }
    }
    outcome(evt_tx, job.progress.as_ref(), job.report, queued);
}

/// Send one fragment of a transfer. Returns true when it is finished.
async fn step<S: FrameSink>(sink: &S, t: &mut Transfer, evt_tx: &Sender<UiEvent>) -> bool {
    if t.frames.is_none() {
        let limit = sink.write_limit().await;
        let frames = frames_for_link(&t.job.packet, limit);
        tracing::info!(frames = frames.len(), link_limit = limit, "file: transfer started");
        t.frames = Some(frames);
    }
    let frames = t.frames.as_deref().unwrap_or_default();
    let total = frames.len();
    if let Some(frame) = frames.get(t.next) {
        let links = sink.broadcast(frame, &t.job.skip(total)).await;
        t.delivered = t.delivered.max(links);
        t.missed += usize::from(links == 0);
        t.next += 1;
    }
    let done = t.next >= total;
    if done {
        let queued = Queued::of(total, t.missed);
        let secs = t.started.elapsed().as_secs_f32();
        tracing::info!(
            frames = total,
            missed = t.missed,
            links = t.delivered,
            secs,
            ?queued,
            "file: transfer finished"
        );
        // The outcome replaces the last percent, so a file a link missed
        // never shows as sent, even for a moment (issue #11).
        outcome(evt_tx, t.job.progress.as_ref(), t.job.report, queued);
        return true;
    }
    let step_now = t.next * PROGRESS_STEPS / total;
    if let Some(id) = &t.job.progress {
        if step_now > t.reported_step {
            t.reported_step = step_now;
            let percent = (step_now * 100 / PROGRESS_STEPS) as u8;
            let _ = evt_tx.send(UiEvent::Progress { id: id.clone(), percent });
        }
    }
    false
}

pub(crate) const PARTLY_SENT: &str =
    "only partly sent over BLE - a link dropped part-way. Keep the phone in range and send it again.";
pub(crate) const NOT_SENT: &str =
    "not delivered over BLE - no live GATT link. Keep the phone in range; witchat will reconnect.";

/// A file's outcome goes on its chat line; another packet the user sent
/// that did not fully reach the radio raises an error.
fn outcome(tx: &Sender<UiEvent>, progress: Option<&String>, report: bool, queued: Queued) {
    if let Some(id) = progress {
        let _ = tx.send(UiEvent::FileQueued { id: id.clone(), queued });
        return;
    }
    if !report {
        return;
    }
    let text = match queued {
        Queued::All => return,
        Queued::Partly => PARTLY_SENT,
        Queued::None => NOT_SENT,
    };
    let _ = tx.send(UiEvent::Error(text.into()));
}

#[cfg(test)]
#[path = "outbound_tests.rs"]
mod tests;
