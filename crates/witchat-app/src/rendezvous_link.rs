//! The bridge's relay connection (iOS `configureBridge` open/close
//! subscription and `publishToRelays`): one rendezvous subscription for our
//! neighborhood and the cells around it, feeding the worker loop.

use crate::worker_gateway::GatewayIn;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::Mutex;
use witchat_nostr::bridge::Rendezvous;
use witchat_nostr::{Event, Transport};

type Slot = Arc<Mutex<Option<Arc<Rendezvous>>>>;

pub struct RendezvousLink {
    slot: Slot,
    /// Bumped on every change; a slower open for an older request gives up,
    /// so the last request wins whatever order the tasks run in.
    generation: Arc<AtomicU64>,
    cells: Option<Vec<String>>,
    transport: Transport,
    events: UnboundedSender<GatewayIn>,
}

impl RendezvousLink {
    pub fn new(transport: Transport, events: UnboundedSender<GatewayIn>) -> Self {
        Self { slot: Slot::default(), generation: Arc::default(), cells: None, transport, events }
    }

    /// Open the subscription for `cells` (ours first), or close it.
    pub fn set(&mut self, cells: Option<Vec<String>>) {
        self.cells = cells.clone();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (slot, current, transport, events) =
            (self.slot.clone(), self.generation.clone(), self.transport, self.events.clone());
        tokio::spawn(async move {
            let mut held = slot.lock().await;
            if current.load(Ordering::SeqCst) != generation {
                return;
            }
            if let Some(old) = held.take() {
                disconnect(old).await;
            }
            let Some(cells) = cells else { return };
            match Rendezvous::open(&cells, transport).await {
                Ok((link, mut rx)) => {
                    *held = Some(Arc::new(link));
                    tokio::spawn(async move {
                        while let Some(event) = rx.recv().await {
                            if events.send(GatewayIn::BridgeEvent(Box::new(event))).is_err() {
                                break;
                            }
                        }
                    });
                }
                Err(err) => tracing::warn!(%err, "bridge: rendezvous did not open"),
            }
        });
    }

    /// Reopen through a new route (Tor on or off).
    pub fn set_transport(&mut self, transport: Transport) {
        self.transport = transport;
        if self.cells.is_some() {
            self.set(self.cells.clone());
        }
    }

    /// Publish on the rendezvous connection when it serves `cell`, else
    /// hand the event back for a publish-only connection.
    pub fn publish(&self, cell: &str, event: Event, fallback: impl FnOnce(Event) + Send + 'static) {
        let slot = self.slot.clone();
        let cell = cell.to_string();
        tokio::spawn(async move {
            let link = slot.lock().await.clone().filter(|l| l.cell() == cell);
            let Some(link) = link else { return fallback(event) };
            match link.publish(&event).await {
                Ok(sent) => tracing::info!(accepted = sent.accepted.len(), "bridge: event published"),
                Err(err) => tracing::debug!(%err, "bridge: event not published"),
            }
        });
    }
}

async fn disconnect(link: Arc<Rendezvous>) {
    if let Ok(link) = Arc::try_unwrap(link) {
        link.disconnect().await;
    }
}
