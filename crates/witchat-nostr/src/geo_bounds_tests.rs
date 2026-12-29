//! Geo channel edges that need no relay: distances, the seed, tag parsing,
//! how publish results count, and how a cell's relay list is kept, all on
//! clients whose relays never connect.

use super::*;
use crate::relay_health;
use std::collections::HashMap;
use std::time::Instant;

/// A unique relay URL per test, so the shared relay health stays per test.
fn url(name: &str) -> String {
    format!("wss://{name}.geo-bounds.test")
}

/// A client holding `urls`, never connected: nothing leaves the machine.
async fn offline_client(urls: &[String]) -> Client {
    let client = Transport::Direct.client();
    for u in urls {
        client.add_relay(u.as_str()).await.unwrap();
    }
    client
}

async fn offline_channel(geohash: &str, urls: &[String]) -> GeoChannel {
    GeoChannel {
        client: offline_client(urls).await,
        keys: Keys::generate(),
        subscriptions: Subscriptions::default(),
        seen: Seen::default(),
        geohash: geohash.into(),
    }
}

async fn hosts(client: &Client) -> Vec<String> {
    let mut all: Vec<String> = client.relays().await.keys().map(|u| u.to_string()).collect();
    all.sort();
    all
}

fn health(u: &str) -> Option<relay_health::RelayHealth> {
    relay_health::snapshot().into_iter().find(|h| same_relay(&h.url, u))
}

/// Three failures far enough apart to bench `u` for a minute.
fn bench(u: &str) {
    let now = Instant::now();
    for ago in [20, 10, 0] {
        relay_health::record_failure_at(u, "timeout", now - Duration::from_secs(ago));
    }
    assert!(!relay_health::is_usable(u));
}

fn refuse(u: &str) {
    relay_health::record_failure(u, "blocked: not for you");
}

#[test]
fn distances_match_the_haversine_formula() {
    let london_paris = haversine_km(51.5074, -0.1278, 48.8566, 2.3522);
    assert!((london_paris - 343.556).abs() < 0.01, "{london_paris}");
    let new_york_sydney = haversine_km(40.7128, -74.0060, -33.8688, 151.2093);
    assert!((new_york_sydney - 15_988.756).abs() < 0.01, "{new_york_sydney}");
    assert_eq!(haversine_km(10.0, 20.0, 10.0, 20.0), 0.0);
}

#[test]
fn the_geo_seed_depends_on_the_device_secret() {
    let a = derive_geo_seed(&[1; 32]);
    assert_ne!(a, derive_geo_seed(&[2; 32]));
    assert_eq!(a, derive_geo_seed(&[1; 32]));
}

#[test]
fn subscriptions_remember_every_filter() {
    let subs = Subscriptions::default();
    assert!(subs.filters().is_empty());
    let first = Filter::new().kind(Kind::Custom(MESSAGE_KIND));
    let second = Filter::new().kind(Kind::Custom(PRESENCE_KIND)).limit(3);
    subs.add(first.clone());
    subs.add(second.clone());
    assert_eq!(subs.filters(), [first, second]);
}

#[test]
fn only_a_teleport_tag_marks_a_teleported_post() {
    let event = EventBuilder::new(Kind::Custom(MESSAGE_KIND), "here")
        .tags([Tag::custom("g", ["9q8yy"]), Tag::custom("x", ["teleport"]), Tag::custom("t", ["travel"])])
        .finalize(&Keys::generate())
        .unwrap();
    assert!(!parse_geo(&event, "9q8yy").unwrap().teleported);
}

#[test]
fn nicknames_end_in_the_last_four_hex_digits_and_blank_ones_are_anon() {
    let keys = Keys::generate();
    let hex = keys.public_key().to_hex();
    let named = post_event(&keys, "9q8yy", "hi", " alice ", false).unwrap();
    assert_eq!(parse_geo(&named, "9q8yy").unwrap().nickname, format!("alice#{}", &hex[60..]));
    let blank = post_event(&keys, "9q8yy", "hi", "  ", false).unwrap();
    assert_eq!(parse_geo(&blank, "9q8yy").unwrap().nickname, format!("anon#{}", &hex[60..]));
}

#[test]
fn a_publish_result_lists_takers_and_refusers_in_order_and_records_them() {
    let (a, b, c) = (url("taker-a"), url("taker-b"), url("refuser-c"));
    let relay = |u: &str| RelayUrl::parse(u).unwrap();
    let output = Output {
        value: (),
        success: HashMap::from([(relay(&b), ()), (relay(&a), ())]),
        failed: HashMap::from([(relay(&c), "rate-limited: slow".to_string())]),
    };
    let published = Published::from_output(output).unwrap();
    assert_eq!(published.accepted, [relay(&a).to_string(), relay(&b).to_string()]);
    assert_eq!(published.refused, [(relay(&c).to_string(), "rate-limited: slow".to_string())]);
    assert_eq!(health(&a).unwrap().ok, 1);
    assert_eq!(health(&c).unwrap().failures, 1);

    let nobody = Output::<(), ()> {
        value: (),
        success: HashMap::new(),
        failed: HashMap::from([(relay(&url("refuser-d")), "no".to_string())]),
    };
    let err = Published::from_output(nobody).unwrap_err().to_string();
    assert!(err.contains("no relay accepted") && err.contains("refuser-d"), "{err}");
}

#[tokio::test]
async fn an_offline_channel_publishes_nothing_but_still_builds_and_carries() {
    let channel = offline_channel("9q8yy", &[url("offline-a")]).await;
    assert!(channel.publish("hi", "me", false).await.is_err());
    assert!(channel.publish_presence().await.is_err());
    let theirs = post_event(&Keys::generate(), "9q8yy", "carried", "bob", false).unwrap();
    assert!(channel.publish_event(&theirs).await.is_err());
    assert!(channel.send(&theirs).await.is_err());
    assert_eq!(channel.carried(&theirs).unwrap().content, "carried");
    assert_eq!(channel.public_key_hex(), channel.keys().public_key().to_hex());
    assert!(!channel.wait_connected(Duration::from_millis(50)).await);
    let client = channel.client.clone();
    channel.disconnect().await;
    assert!(client.relays().await.values().all(|r| r.status() == RelayStatus::Terminated));
}

#[tokio::test]
async fn posts_skip_refusing_and_benched_relays_but_not_new_ones() {
    let (fresh, refused, benched) = (url("w-fresh"), url("w-refused"), url("w-benched"));
    refuse(&refused);
    bench(&benched);
    let client = offline_client(&[fresh.clone(), refused.clone(), benched.clone()]).await;
    let picked: Vec<String> = writable(&client).await.iter().map(|u| u.to_string()).collect();
    assert_eq!(picked, [RelayUrl::parse(&fresh).unwrap().to_string()]);

    let channel = offline_channel("9q8yy", std::slice::from_ref(&refused)).await;
    let event = channel.build_post("hi", "me", false).unwrap();
    let err = channel.send(&event).await.unwrap_err().to_string();
    assert!(err.contains("takes posts"), "{err}");
}

#[tokio::test]
async fn benched_relays_are_dropped_unless_phones_use_them() {
    let (fresh, kept, dropped) = (url("d-fresh"), url("d-kept"), url("d-dropped"));
    bench(&kept);
    bench(&dropped);
    let client = offline_client(&[fresh.clone(), kept.clone(), dropped.clone()]).await;
    drop_benched(&client, &[format!("{}/", kept.to_uppercase())]).await;
    let mut left = vec![fresh, kept];
    left.sort();
    assert_eq!(hosts(&client).await, left);
}

#[tokio::test]
async fn relay_states_are_recorded_until_the_client_closes() {
    assert!(!record_states(&offline_client(&[]).await).await, "no relays: closed");
    let u = url("states");
    let client = offline_client(std::slice::from_ref(&u)).await;
    assert!(record_states(&client).await);
    let h = health(&u).unwrap();
    assert_eq!((h.ok, h.failures), (0, 1));
    assert_eq!(h.last_error.as_deref(), Some("not connected (Initialized)"));
    client.disconnect().await;
    assert!(!record_states(&client).await, "every relay terminated");
    assert_eq!(health(&u).unwrap().failures, 1, "a closed client records nothing");
}

#[tokio::test]
async fn watching_relays_runs_until_the_client_closes() {
    let u = url("watched");
    let client = offline_client(std::slice::from_ref(&u)).await;
    let watch = tokio::spawn(watch_relays(client.clone(), Duration::from_millis(10)));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!watch.is_finished(), "still watching an open client");
    assert!(health(&u).is_some_and(|h| h.failures >= 1));
    client.disconnect().await;
    tokio::time::timeout(Duration::from_secs(2), watch).await.unwrap().unwrap();
}

#[tokio::test]
async fn waiting_for_a_relay_takes_the_whole_timeout() {
    let client = offline_client(&[url("waiting")]).await;
    let started = Instant::now();
    assert!(!wait_for_any(&client, Duration::from_millis(300)).await);
    assert!(started.elapsed() >= Duration::from_millis(300), "{:?}", started.elapsed());
}

#[tokio::test]
async fn the_relay_report_records_each_open_relay_and_drops_benched_ones() {
    let (down, benched) = (url("r-down"), url("r-benched"));
    bench(&benched);
    let client = offline_client(&[down.clone(), benched.clone()]).await;
    assert!(report_relays(client.clone(), "test".into(), vec![], Duration::ZERO).await);
    assert_eq!(hosts(&client).await, std::slice::from_ref(&down));
    assert_eq!(health(&down).unwrap().last_error.as_deref(), Some("not connected (Initialized)"));
    client.disconnect().await;
    assert!(!report_relays(client, "test".into(), vec![], Duration::ZERO).await, "closed meanwhile");
}

/// Through a proxy that is not there, so the cell's real relays are added
/// but never reached.
#[tokio::test]
async fn a_cell_is_reported_then_topped_up_until_it_closes() {
    let client = Transport::Tor("127.0.0.1:9".parse().unwrap()).client();
    let seed = url("m-seed");
    client.add_relay(seed.as_str()).await.unwrap();
    let cell = tokio::spawn(maintain_cell(
        client.clone(),
        "u4pru".into(),
        Subscriptions::default(),
        Duration::ZERO,
        Duration::from_millis(20),
    ));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!cell.is_finished(), "kept up while the client is open");
    let have = hosts(&client).await;
    assert_eq!(have.len(), RELAYS_PER_CELL, "{have:?}");
    let nearest = &ios_relays_for("u4pru")[..RELAYS_PER_CELL - 1];
    assert!(nearest.iter().all(|r| have.iter().any(|h| same_relay(h, r))), "{have:?}");
    client.disconnect().await;
    tokio::time::timeout(Duration::from_secs(2), cell).await.unwrap().unwrap();
}
