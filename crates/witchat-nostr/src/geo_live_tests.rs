//! A cell channel against a relay that really connects. Events sent over
//! one relay come back in order, so a skipped event is checked by the
//! event after it arriving first.

use super::*;
use crate::live_relay::{connected, mock, next, send_all};

const CELL: &str = "u4pru";

async fn live_channel(urls: &[RelayUrl], keys: Keys) -> GeoChannel {
    GeoChannel {
        client: connected(urls).await,
        keys,
        subscriptions: Subscriptions::default(),
        seen: Seen::default(),
        geohash: CELL.into(),
    }
}

fn presence(keys: &Keys) -> Event {
    EventBuilder::new(Kind::Custom(PRESENCE_KIND), "").tags([Tag::custom("g", [CELL])]).finalize(keys).unwrap()
}

#[tokio::test]
async fn a_channel_with_a_relay_up_is_ready_and_one_without_is_closed() {
    let (_relay, url) = mock().await;
    let up = live_channel(&[url], Keys::generate()).await;
    assert!(up.wait_connected(Duration::from_millis(50)).await);
    let up = up.up_within(Duration::from_millis(50)).await.expect("a relay is up");
    up.disconnect().await;

    let dead = RelayUrl::parse("ws://127.0.0.1:9").unwrap();
    let down = GeoChannel { client: Transport::Direct.client(), ..live_channel(&[], Keys::generate()).await };
    down.client.add_relay(&dead).await.unwrap();
    let Err(err) = down.up_within(Duration::from_millis(50)).await else { panic!("no relay is up") };
    assert!(err.to_string().contains("no relay reachable for #u4pru"), "{err}");
}

#[tokio::test]
async fn subscription_shows_others_and_our_heartbeats_and_taps_only_posts() {
    let (_relay, url) = mock().await;
    let me = Keys::generate();
    let other = Keys::generate();
    let channel = live_channel(std::slice::from_ref(&url), me.clone()).await;
    let (tap, mut tapped) = mpsc::unbounded_channel();
    let mut shown = channel.subscribe_tapped(Some(tap)).await.unwrap();

    let my_post = post_event(&me, CELL, "mine", "me", false).unwrap();
    let my_beat = presence(&me);
    let their_beat = presence(&other);
    let their_post = post_event(&other, CELL, "theirs", "them", false).unwrap();
    let carried = post_event(&other, CELL, "carried first", "them", false).unwrap();
    let last = post_event(&other, CELL, "last", "them", false).unwrap();
    assert!(channel.carried(&carried).is_some(), "a gateway carried it before the relay did");
    send_all(&[url], &[&my_post, &my_beat, &their_beat, &their_post, &carried, &last]).await;

    let beat = next(&mut shown).await;
    assert!(beat.presence && beat.pubkey == me.public_key().to_hex(), "our own post is not shown again: {beat:?}");
    let beat = next(&mut shown).await;
    assert!(beat.presence && beat.pubkey == other.public_key().to_hex(), "{beat:?}");
    let post = next(&mut shown).await;
    assert_eq!(post.content, "theirs");
    assert!(!post.history, "after the relay's end of stored events, posts are live");
    assert_eq!(next(&mut shown).await.content, "last", "an event already carried is not shown twice");

    let ids: Vec<EventId> = [next(&mut tapped).await, next(&mut tapped).await, next(&mut tapped).await]
        .into_iter()
        .map(|(cell, event)| {
            assert_eq!(cell, CELL);
            event.id
        })
        .collect();
    assert_eq!(ids, [my_post.id, their_post.id, last.id], "every new post, ours too, and no heartbeats");
    channel.disconnect().await;
}
