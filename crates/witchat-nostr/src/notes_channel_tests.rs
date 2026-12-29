//! The notes connection against local relays, and offline where no relay
//! is needed.

use super::*;
use crate::live_relay::{connected, mock, next, send_all};
use std::time::Duration;

const CELL: &str = "u4pru";

fn now() -> u64 {
    Timestamp::now().as_secs()
}

fn channel_on(client: Client, keys: Keys) -> NotesChannel {
    NotesChannel { channel: GeoChannel::for_test(client, keys, CELL), cells: feed_cells(CELL) }
}

/// A client behind a proxy that is not there: nothing leaves the machine.
fn offline_client() -> Client {
    Transport::Tor("127.0.0.1:9".parse().unwrap()).client()
}

fn note(keys: &Keys, cell: &str, content: &str) -> Event {
    note_event(keys, cell, content, "", None, false, false).unwrap()
}

fn shown(item: &FeedItem) -> Option<&str> {
    match item {
        FeedItem::Event(NoteEvent::Note(n)) => Some(n.content.as_str()),
        _ => None,
    }
}

#[tokio::test]
async fn the_feed_says_loaded_once_and_passes_notes_of_its_cells() {
    let (stored_on, a) = mock().await;
    let (_b_relay, b) = mock().await;
    let other = Keys::generate();
    stored_on.add_event(note(&other, CELL, "stored")).await.unwrap();
    let urls = [a, b];
    let notes = channel_on(connected(&urls).await, Keys::generate());
    let mut feed = notes.subscribe(now).await.unwrap();

    let ours = NewNote { content: "ours", nickname: "", expires_at: None, urgent: false, teleported: false };
    notes.post(ours, now()).await.unwrap();
    send_all(&urls, &[&note(&other, "dqcjq", "elsewhere"), &note(&other, CELL, "live")]).await;

    let mut items = Vec::new();
    while items.last().and_then(shown) != Some("live") {
        items.push(next(&mut feed).await);
    }
    assert_eq!(items.iter().filter(|i| **i == FeedItem::Loaded).count(), 1, "{items:?}");
    let texts: Vec<&str> = items.iter().filter_map(shown).collect();
    assert_eq!(texts, ["stored", "live"], "our own echo and other cells' notes are not passed");
    notes.disconnect().await;
}

#[tokio::test]
async fn posts_and_deletes_report_the_relay_and_show_at_once() {
    let (_relay, url) = mock().await;
    let keys = Keys::generate();
    let notes = channel_on(connected(std::slice::from_ref(&url)).await, keys.clone());
    assert_eq!(notes.geohash(), CELL);
    assert_eq!(notes.public_key_hex(), keys.public_key().to_hex());
    assert!(notes.wait_connected(Duration::from_millis(50)).await);

    let new =
        |nickname| NewNote { content: "soup", nickname, expires_at: Some(now() + 60), urgent: true, teleported: true };
    let (shown, published) = notes.post(new(" ana "), now()).await.unwrap();
    assert_eq!(published.accepted, [url.to_string()]);
    assert_eq!((shown.nickname.as_deref(), shown.geohash.as_str(), shown.teleported), (Some("ana"), CELL, true));
    assert_eq!(shown.pubkey, keys.public_key().to_hex());
    let (anon, _) = notes.post(new("  "), now()).await.unwrap();
    assert_eq!(anon.nickname, None);

    let deleted = notes.delete(&shown.id, CELL).await.unwrap();
    assert_eq!(deleted.accepted, [url.to_string()]);
    notes.disconnect().await;
}

#[tokio::test]
async fn offline_it_is_not_connected_tops_up_its_relays_and_disconnects() {
    let client = offline_client();
    let notes = channel_on(client.clone(), Keys::generate());
    assert!(!notes.wait_connected(Duration::from_millis(50)).await);
    notes.refresh_relays().await;
    let relays = client.relays().await;
    assert_eq!(relays.len(), crate::geo::relays_for(CELL).len(), "the nearest relays were added");
    notes.disconnect().await;
    assert!(client.relays().await.values().all(|r| r.status() == RelayStatus::Terminated));
}
