//! The mailbox against relays that really connect. Events sent over one
//! relay come back in order, so a skipped event is checked by the event
//! after it arriving first.

use super::*;
use crate::live_relay::{connected, mock, next, send_all};

async fn live_mailbox(urls: &[RelayUrl], keys: Keys) -> Mailbox {
    Mailbox {
        client: connected(urls).await,
        keys,
        custom: tokio::sync::Mutex::new(Vec::new()),
        inbox: tokio::sync::Mutex::new(None),
    }
}

fn note(keys: &Keys, kind: u16, text: &str) -> Event {
    EventBuilder::new(Kind::from(kind), text).finalize(keys).unwrap()
}

#[tokio::test]
async fn a_connected_relay_is_reported_and_takes_posts() {
    let (_relay, url) = mock().await;
    let mailbox = live_mailbox(&[url], Keys::generate()).await;
    assert!(mailbox.has_connected_relay().await);
    assert!(mailbox.publish(&note(&Keys::generate(), 1, "hi")).await.unwrap());
    mailbox.disconnect().await;
}

#[tokio::test]
async fn inbox_yields_each_gift_wrap_once_across_relays() {
    let (_a, a) = mock().await;
    let (_b, b) = mock().await;
    let bob = Keys::generate();
    let urls = [a, b];
    let mailbox = live_mailbox(&urls, bob.clone()).await;
    let mut inbox = mailbox.listen().await.unwrap();
    // Another subscription of this client: its events reach listen's stream too.
    let (_id, _notes) = mailbox.subscribe_events(Filter::new().kind(Kind::TextNote), 1).await.unwrap();

    let alice = Keys::generate();
    let first = embedded::encode_private("one", "M1", [1; 8], [2; 8]).unwrap();
    let second = embedded::encode_private("two", "M2", [1; 8], [2; 8]).unwrap();
    let wrap = |content| envelope::wrap(content, &alice, &bob.public_key()).unwrap();
    send_all(&urls, &[&note(&alice, 1, "not a gift wrap"), &wrap(&first), &wrap(&second)]).await;

    let mut got = [next(&mut inbox).await, next(&mut inbox).await];
    got.sort_by_key(|dm| dm.payload != embedded::decode_carried(&first).unwrap());
    for (dm, content) in got.iter().zip([&first, &second]) {
        assert_eq!(dm.sender_hex, alice.public_key().to_hex());
        assert_eq!(Some(&dm.payload), embedded::decode_carried(content).as_ref());
    }
    let more = tokio::time::timeout(std::time::Duration::from_millis(300), inbox.recv()).await;
    assert!(more.is_err(), "both relays deliver each wrap; each shows once: {more:?}");
    mailbox.disconnect().await;
}

#[tokio::test]
async fn own_subscription_gets_only_its_events_of_its_kind() {
    let (_relay, url) = mock().await;
    let mailbox = live_mailbox(std::slice::from_ref(&url), Keys::generate()).await;
    let x = Keys::generate();
    let y = Keys::generate();
    let wide = Filter::new().kinds([Kind::from(1), Kind::from(2)]).author(x.public_key());
    let (_id, mut ours) = mailbox.subscribe_events(wide, 1).await.unwrap();
    let (_other, _theirs) =
        mailbox.subscribe_events(Filter::new().kind(Kind::from(1)).author(y.public_key()), 1).await.unwrap();

    let wrong_kind = note(&x, 2, "kind 2");
    let other_sub = note(&y, 1, "for the other subscription");
    let wanted = note(&x, 1, "wanted");
    send_all(&[url], &[&wrong_kind, &other_sub, &wanted]).await;
    assert_eq!(next(&mut ours).await.id, wanted.id);
    mailbox.disconnect().await;
}
