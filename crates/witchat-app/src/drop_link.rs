//! The bridge courier's relay side (iOS `configureBridgeCourier`): drops
//! publish to the DM relays, where sender and recipient meet without
//! sharing a cell, and one subscription watches the tags the policy names.

use crate::worker_gateway::GatewayIn;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::Mutex;
use witchat_nostr::bridge_courier::{drop_filter, Ticket, DROP_KIND};
use witchat_nostr::{Event, Mailbox, SubscriptionId};
use witchat_protocol::courier::MAX_LIFETIME_MS;

pub struct DropLink {
    mailbox: Arc<Mailbox>,
    tags: Option<Vec<String>>,
    current: Arc<Mutex<Option<SubscriptionId>>>,
    /// The last request wins, whatever order the tasks run in.
    generation: Arc<AtomicU64>,
    events: UnboundedSender<GatewayIn>,
}

impl DropLink {
    pub fn new(mailbox: Arc<Mailbox>, events: UnboundedSender<GatewayIn>) -> Self {
        Self { mailbox, tags: None, current: Arc::default(), generation: Arc::default(), events }
    }

    /// Watch these tags (hex), or nothing.
    pub fn set(&mut self, tags: Option<Vec<String>>) {
        self.tags = tags.clone();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (mailbox, current, latest, events) =
            (self.mailbox.clone(), self.current.clone(), self.generation.clone(), self.events.clone());
        tokio::spawn(async move {
            let mut held = current.lock().await;
            if latest.load(Ordering::SeqCst) != generation {
                return;
            }
            if let Some(old) = held.take() {
                mailbox.unsubscribe(&old).await;
            }
            let Some(tags) = tags else { return };
            let since = witchat_protocol::packet::now_millis().saturating_sub(MAX_LIFETIME_MS) / 1000;
            match mailbox.subscribe_events(drop_filter(&tags, since), DROP_KIND).await {
                Ok((id, mut rx)) => {
                    *held = Some(id);
                    tokio::spawn(async move {
                        while let Some(event) = rx.recv().await {
                            if events.send(GatewayIn::Drop(Box::new(event))).is_err() {
                                break;
                            }
                        }
                    });
                }
                Err(err) => tracing::warn!(%err, "bridge courier: drop subscription did not open"),
            }
        });
    }

    /// The DM relays were reconnected (Tor, new identity): watch again there.
    pub fn relink(&mut self, mailbox: Arc<Mailbox>) {
        self.mailbox = mailbox;
        self.current = Arc::default();
        self.set(self.tags.clone());
    }

    /// Publish; the relays' answer goes back to the worker loop.
    pub fn publish(&self, event: Event, ticket: Ticket) {
        let (mailbox, events) = (self.mailbox.clone(), self.events.clone());
        tokio::spawn(async move {
            let accepted = match mailbox.publish(&event).await {
                Ok(accepted) => accepted,
                Err(err) => {
                    tracing::debug!(%err, "bridge courier: drop not published");
                    false
                }
            };
            let _ = events.send(GatewayIn::DropPublished { ticket, accepted });
        });
    }
}
