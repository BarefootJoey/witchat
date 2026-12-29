//! The bridge's relay connection (iOS `configureBridge`): the rendezvous
//! subscription on our cell's relays, the same ones phones pick for it.

use super::rendezvous::{filter, MESSAGE_KIND, PRESENCE_KIND};
use crate::gateway::BoundedIdSet;
use crate::geo::{GeoChannel, Published};
use crate::transport::Transport;
use crate::NostrError;
use nostr_sdk::prelude::*;
use tokio::sync::mpsc;

/// Each relay delivers its copy; one is enough for the policy.
const SEEN_IDS: usize = 1024;
/// iOS asks for no more history than a receiver would still accept.
const BACKFILL_SECS: u64 = 15 * 60;

pub struct Rendezvous {
    channel: GeoChannel,
}

impl Rendezvous {
    /// `cells[0]` is ours: its relays carry the subscription for the whole
    /// ring, and our publishes. Events arrive on the receiver, once each.
    pub async fn open(
        cells: &[String],
        transport: Transport,
    ) -> Result<(Self, mpsc::UnboundedReceiver<Event>), NostrError> {
        let cell = cells.first().ok_or_else(|| NostrError::Other("no rendezvous cell".into()))?;
        // Events arrive signed; this connection's own keys never sign.
        let channel = GeoChannel::open(cell, Keys::generate(), transport).await?;
        Self::on(channel, cells).await
    }

    /// The rendezvous subscription for `cells` on an open channel.
    pub(super) async fn on(
        channel: GeoChannel,
        cells: &[String],
    ) -> Result<(Self, mpsc::UnboundedReceiver<Event>), NostrError> {
        let since = Timestamp::now().as_secs().saturating_sub(BACKFILL_SECS);
        let mut notifications = channel.subscribe_filter(filter(cells, since)).await?;
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut seen = BoundedIdSet::new(SEEN_IDS);
            while let Some(notification) = notifications.next().await {
                let ClientNotification::Event { event, .. } = notification else { continue };
                let kind = event.kind.as_u16();
                if (kind != MESSAGE_KIND && kind != PRESENCE_KIND) || !seen.insert(&event.id.to_hex()) {
                    continue;
                }
                if tx.send(*event).is_err() {
                    break;
                }
            }
        });
        Ok((Self { channel }, rx))
    }

    pub fn cell(&self) -> &str {
        &self.channel.geohash
    }

    pub async fn publish(&self, event: &Event) -> Result<Published, NostrError> {
        self.channel.publish_event(event).await
    }

    pub async fn disconnect(self) {
        self.channel.disconnect().await;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn backfill_is_as_old_as_a_receiver_accepts() {
        assert_eq!(super::BACKFILL_SECS, super::super::LIMITS.max_event_age_secs);
    }
}
