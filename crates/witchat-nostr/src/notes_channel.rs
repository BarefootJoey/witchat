//! One cell's location-notes connection: the relays nearest the cell (as
//! its chat uses), one subscription for notes and deletes in the cell and
//! its neighbors, and posting under the cell's own key, as iOS
//! `LocationNotesManager` does with `deriveIdentity(forGeohash:)`.

use crate::geo::{GeoChannel, Published};
use crate::notes::{delete_event, feed_cells, feed_filter, note_event, parse_feed_event, LocationNote, NoteEvent};
use crate::transport::Transport;
use crate::NostrError;
use nostr_sdk::prelude::*;
use std::collections::HashSet;
use tokio::sync::mpsc;

/// What the feed sends up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedItem {
    Event(NoteEvent),
    /// The first relay finished its stored notes: an empty list now means
    /// there are none, not that they are still loading.
    Loaded,
}

/// A note to post.
pub struct NewNote<'a> {
    pub content: &'a str,
    pub nickname: &'a str,
    /// NIP-40, Unix seconds; `None` stays until deleted.
    pub expires_at: Option<u64>,
    pub urgent: bool,
    pub teleported: bool,
}

pub struct NotesChannel {
    channel: GeoChannel,
    cells: Vec<String>,
}

impl NotesChannel {
    /// Returns at once; relays connect in the background.
    pub async fn open(geohash: &str, keys: Keys, transport: Transport) -> Result<Self, NostrError> {
        let channel = GeoChannel::open(geohash, keys, transport).await?;
        let cells = feed_cells(&channel.geohash);
        Ok(Self { channel, cells })
    }

    pub fn geohash(&self) -> &str {
        &self.channel.geohash
    }

    /// Our key in this cell, hex: our notes are the ones it signed.
    pub fn public_key_hex(&self) -> String {
        self.channel.public_key_hex()
    }

    /// Notes and deletes for the cell and its neighbors, stored ones first.
    /// `now_secs` is read per event, for NIP-40 and the clock-skew clamp.
    pub async fn subscribe(&self, now_secs: fn() -> u64) -> Result<mpsc::UnboundedReceiver<FeedItem>, NostrError> {
        let mut notifications = self.channel.subscribe_filter(feed_filter(&self.cells)).await?;
        let cells: HashSet<String> = self.cells.iter().cloned().collect();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut loaded = false;
            while let Some(notification) = notifications.next().await {
                let item = match notification {
                    ClientNotification::Event { event, .. } => match parse_feed_event(&event, &cells, now_secs()) {
                        Some(parsed) => FeedItem::Event(parsed),
                        None => continue,
                    },
                    ClientNotification::Message { message, .. }
                        if !loaded && matches!(*message, RelayMessage::EndOfStoredEvents(_)) =>
                    {
                        loaded = true;
                        FeedItem::Loaded
                    }
                    _ => continue,
                };
                if tx.send(item).is_err() {
                    break;
                }
            }
        });
        Ok(rx)
    }

    /// Signs and publishes a note; returns it as the list shows it, so it
    /// can be shown before any relay echoes it.
    pub async fn post(&self, note: NewNote<'_>, now_secs: u64) -> Result<(LocationNote, Published), NostrError> {
        let keys = self.channel.keys();
        let event = note_event(
            keys,
            self.geohash(),
            note.content,
            note.nickname,
            note.expires_at,
            note.urgent,
            note.teleported,
        )?;
        let published = self.channel.send(&event).await?;
        let nickname = Some(note.nickname.trim().to_string()).filter(|n| !n.is_empty());
        let shown = LocationNote {
            id: event.id.to_hex(),
            pubkey: event.pubkey.to_hex(),
            content: note.content.to_string(),
            created_at: event.created_at.as_secs().min(now_secs.saturating_add(crate::notes::CLOCK_SKEW_SECS)),
            nickname,
            geohash: self.geohash().to_string(),
            expires_at: note.expires_at,
            teleported: note.teleported,
        };
        Ok((shown, published))
    }

    /// NIP-09 delete of one of our notes, tagged with the cell it was
    /// posted to.
    pub async fn delete(&self, event_id: &str, geohash: &str) -> Result<Published, NostrError> {
        let event = delete_event(self.channel.keys(), event_id, geohash)?;
        self.channel.send(&event).await
    }

    /// Whether any relay of the cell is up within `timeout`, so a one-shot
    /// post (a bridged board copy) does not go out to no relay.
    pub async fn wait_connected(&self, timeout: std::time::Duration) -> bool {
        self.channel.wait_connected(timeout).await
    }

    /// Drops benched relays and tops up, as the chat connection does.
    pub async fn refresh_relays(&self) {
        self.channel.refresh_relays().await;
    }

    pub async fn disconnect(self) {
        self.channel.disconnect().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn now() -> u64 {
        Timestamp::now().as_secs()
    }

    async fn next_event(feed: &mut mpsc::UnboundedReceiver<FeedItem>, want: impl Fn(&NoteEvent) -> bool) {
        while let Some(item) = feed.recv().await {
            if let FeedItem::Event(event) = item {
                if want(&event) {
                    return;
                }
            }
        }
    }

    /// `cargo test -p witchat-nostr live_notes -- --ignored`: a fresh key
    /// posts a 2-minute note in an empty North Sea building cell, a second
    /// connection reads it, and the author's delete reaches that reader.
    #[tokio::test]
    #[ignore]
    async fn live_notes_post_read_and_delete_through_the_relays() {
        let cell = crate::geo_level::encode_geohash(54.5, 4.0, 8);
        let author = NotesChannel::open(&cell, Keys::generate(), Transport::Direct).await.unwrap();
        let reader = NotesChannel::open(&cell, Keys::generate(), Transport::Direct).await.unwrap();
        let mut feed = reader.subscribe(now).await.unwrap();
        assert!(author.wait_connected(Duration::from_secs(20)).await, "no relay for #{cell}");
        let started = std::time::Instant::now();
        let new =
            NewNote { content: "test", nickname: "", expires_at: Some(now() + 120), urgent: false, teleported: false };
        let (note, _) = author.post(new, now()).await.unwrap();
        let id = note.id.clone();
        let read = tokio::time::timeout(
            Duration::from_secs(45),
            next_event(&mut feed, |e| matches!(e, NoteEvent::Note(n) if n.id == id)),
        )
        .await;
        assert!(read.is_ok(), "the note did not come back through #{cell}");
        println!("note read back in {:?}", started.elapsed());
        author.delete(&note.id, &cell).await.unwrap();
        let deleted = tokio::time::timeout(
            Duration::from_secs(45),
            next_event(&mut feed, |e| matches!(e, NoteEvent::Deletion { targets, .. } if targets.contains(&id))),
        )
        .await;
        author.disconnect().await;
        reader.disconnect().await;
        assert!(deleted.is_ok(), "the delete did not come back");
        println!("delete read back in {:?}", started.elapsed());
    }
}

#[cfg(test)]
#[path = "notes_channel_tests.rs"]
mod bounds_tests;
