//! Mailbox edges that need no relay: the receive window in seconds, the
//! group binding signature, and the relay list and inbox of a mailbox whose
//! relays never connect.

use super::*;
use secp256k1::schnorr::Signature;
use secp256k1::{Secp256k1, XOnlyPublicKey};
use std::time::Duration;

/// A mailbox on `relays` behind a proxy that is not there: nothing leaves
/// the machine. Relays are "connecting" (they hold subscriptions) when
/// `connect`, otherwise never started (sends to them fail at once).
async fn offline_mailbox(relays: &[&str], connect: bool) -> Mailbox {
    let client = Transport::Tor("127.0.0.1:9".parse().unwrap()).client();
    for relay in relays {
        client.add_relay(*relay).await.unwrap();
    }
    if connect {
        client.connect().await;
    }
    let custom: Vec<String> = relays.iter().map(|r| r.to_string()).collect();
    Mailbox {
        client,
        keys: Keys::generate(),
        custom: tokio::sync::Mutex::new(custom),
        inbox: tokio::sync::Mutex::new(None),
    }
}

async fn relays(mailbox: &Mailbox) -> Vec<String> {
    let mut all: Vec<String> = mailbox.client.relays().await.keys().map(|u| u.to_string()).collect();
    all.sort();
    all
}

#[test]
fn the_receive_window_is_a_day_back_and_fifteen_minutes_each_way() {
    let now = 1_000_000;
    assert!(plausible(now - 86_400 - 900, now));
    assert!(!plausible(now - 86_400 - 901, now));
    assert!(plausible(now + 900, now));
    assert!(!plausible(now + 901, now));
}

#[test]
fn the_group_binding_half_signs_the_digest_of_our_key() {
    let keys = derive_keys(&[4; 32]);
    let (pubkey, signature) = group_binding_half(&keys, |key| {
        let mut digest = *key;
        digest[0] ^= 0x5a;
        digest
    });
    assert_eq!(pubkey, keys.public_key().to_bytes());
    let mut digest = pubkey;
    digest[0] ^= 0x5a;
    let xonly = XOnlyPublicKey::from_byte_array(&pubkey).unwrap();
    let signature = Signature::from_byte_array(signature);
    Secp256k1::verification_only().verify_schnorr(&signature, &digest, &xonly).unwrap();
}

#[tokio::test]
async fn a_mailbox_speaks_for_its_own_key() {
    let mailbox = offline_mailbox(&[], true).await;
    assert_eq!(mailbox.npub(), npub_of(&mailbox.keys));
    let favorited = mailbox.signed_favorited(&[1; 32], &[2; 32]).unwrap();
    let binding = crate::verify_favorited(&favorited).unwrap();
    assert_eq!((binding.npub, binding.noise, binding.signing), (mailbox.npub(), [1; 32], [2; 32]));
}

#[tokio::test]
async fn custom_relays_switch_in_place_and_new_ones_get_the_inbox() {
    let (a, b, c) = ("wss://a.mailbox.test", "wss://b.mailbox.test", "wss://c.mailbox.test");
    let mailbox = offline_mailbox(&[a, b], true).await;
    mailbox.listen().await.unwrap();
    mailbox.set_custom_relays(&[b.to_string(), c.to_string()]).await;
    assert_eq!(relays(&mailbox).await, [b, c]);
    assert_eq!(*mailbox.custom.lock().await, [b, c]);
    let subscribed: Vec<String> = mailbox
        .client
        .subscriptions()
        .await
        .into_values()
        .flat_map(|targets| targets.into_keys())
        .map(|u| u.to_string())
        .collect();
    assert!(subscribed.iter().any(|u| u == c), "{subscribed:?}");
    mailbox.disconnect().await;
    assert!(mailbox.client.relays().await.values().all(|r| r.status() == RelayStatus::Terminated));
}

#[tokio::test]
async fn the_inbox_looks_back_a_day_and_the_clock_skew() {
    let mailbox = offline_mailbox(&["wss://inbox.mailbox.test"], true).await;
    let before = Timestamp::now().as_secs();
    mailbox.listen().await.unwrap();
    let after = Timestamp::now().as_secs();
    let since = mailbox.inbox.lock().await.as_ref().unwrap().since.unwrap().as_secs();
    assert!((before - 87_300..=after - 87_300).contains(&since), "{since}");
    mailbox.disconnect().await;
}

#[tokio::test]
async fn without_a_connected_relay_nothing_is_sent() {
    let mailbox = offline_mailbox(&["wss://send.mailbox.test"], false).await;
    assert!(!mailbox.has_connected_relay().await);
    let event = EventBuilder::new(Kind::TextNote, "x").finalize(&mailbox.keys).unwrap();
    assert!(!mailbox.publish(&event).await.unwrap(), "no relay answered OK");
    let to = Keys::generate().public_key().to_hex();
    let err = mailbox.send(&to, "bitchat1:x").await.unwrap_err().to_string();
    assert!(err.contains("no relay accepted"), "{err}");
    mailbox.disconnect().await;
}

#[tokio::test]
async fn an_own_subscription_ends_on_unsubscribe() {
    let mailbox = offline_mailbox(&["wss://sub.mailbox.test"], true).await;
    let (id, _events) = mailbox.subscribe_events(Filter::new().kind(Kind::TextNote), 1).await.unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(mailbox.client.subscriptions().await.contains_key(&id));
    mailbox.unsubscribe(&id).await;
    assert!(!mailbox.client.subscriptions().await.contains_key(&id));
    mailbox.disconnect().await;
}
