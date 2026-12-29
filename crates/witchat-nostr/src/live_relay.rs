//! A relay on localhost for tests that need one connected: nostr-sdk's
//! MockRelay, which keeps events in memory and answers like a real relay.

use nostr_sdk::local_relay::MockRelay;
use nostr_sdk::prelude::*;
use std::time::Duration;
use tokio::sync::mpsc;

/// How long a test waits for something the relay should deliver.
pub(crate) const PATIENCE: Duration = Duration::from_secs(5);

/// A running relay and its `ws://127.0.0.1:…` address.
pub(crate) async fn mock() -> (MockRelay, RelayUrl) {
    let relay = MockRelay::run().await.unwrap();
    let url = relay.url().await;
    (relay, url)
}

/// A direct client connected to every relay in `urls`.
pub(crate) async fn connected(urls: &[RelayUrl]) -> Client {
    let client = crate::transport::Transport::Direct.client();
    for url in urls {
        client.add_relay(url).await.unwrap();
    }
    client.connect().and_wait(PATIENCE).await;
    for url in urls {
        assert_eq!(client.relay(url).await.unwrap().unwrap().status(), RelayStatus::Connected, "{url}");
    }
    client
}

/// Sends `events` in order from a client of its own: a client never hears
/// back events it sent itself, as nostr-sdk keeps them as seen.
pub(crate) async fn send_all(urls: &[RelayUrl], events: &[&Event]) {
    let sender = connected(urls).await;
    for event in events {
        let output = sender.send_event(event).await.unwrap();
        assert_eq!(output.success.len(), urls.len(), "{:?}", output.failed);
    }
    sender.disconnect().await;
}

/// The next item on `rx`, failing the test if none comes in time.
pub(crate) async fn next<T>(rx: &mut mpsc::UnboundedReceiver<T>) -> T {
    tokio::time::timeout(PATIENCE, rx.recv()).await.expect("nothing arrived in time").expect("channel closed")
}
