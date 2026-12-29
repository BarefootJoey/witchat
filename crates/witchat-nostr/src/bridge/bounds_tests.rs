//! Edges of the bridge policy and its relay link: the switch, reset, the
//! heartbeat timing, the content limit, the alias and key caps, which `r`
//! tag counts, the radio hint, and the subscription on a local relay.

use super::*;
use crate::live_relay::{connected, mock, next, send_all};
use witchat_protocol::packet::now_millis;

const CELL: &str = "u4pruy";

fn ctx(now_ms: u64) -> Context<'static> {
    Context { now_ms, relays_up: true, location: Some(CELL), advertised: None }
}

fn on(seed: [u8; 32], now_ms: u64) -> Bridge {
    let mut b = Bridge::new(seed);
    assert!(!b.is_enabled());
    b.set_enabled(true, ctx(now_ms));
    assert!(b.is_enabled());
    b
}

fn publishes(actions: &[Action]) -> usize {
    actions.iter().filter(|a| matches!(a, Action::Publish { .. })).count()
}

fn signer_of(actions: &[Action]) -> PublicKey {
    match &actions[0] {
        Action::Publish { event, .. } => event.pubkey,
        other => panic!("{other:?}"),
    }
}

#[test]
fn ios_limits() {
    assert_eq!(LIMITS.max_event_age_secs, 900);
    assert_eq!(PRESENCE_EVERY_MS, 240_000);
}

#[test]
fn reset_turns_off_and_takes_the_new_seed() {
    let now = now_millis();
    let mut b = on([1; 32], now);
    let before = signer_of(&b.outgoing("hi", "a1b2c3d4e5f60718", now, "", &[], ctx(now)));
    b.reset([2; 32]);
    assert!(!b.is_enabled() && b.active_cell().is_none());
    b.set_enabled(true, ctx(now));
    let after = signer_of(&b.outgoing("hi", "a1b2c3d4e5f60718", now, "", &[], ctx(now)));
    assert_ne!(before, after);
}

#[test]
fn heartbeats_wait_out_the_throttle_and_the_interval() {
    let t = now_millis();
    let mut b = on([1; 32], t);
    assert_eq!(publishes(&b.presence(ctx(t + PRESENCE_THROTTLE_MS - 1))), 0);
    assert_eq!(publishes(&b.presence(ctx(t + PRESENCE_THROTTLE_MS))), 1, "exactly the throttle later");

    let mut b = on([1; 32], t);
    assert_eq!(publishes(&b.tick(ctx(t + PRESENCE_THROTTLE_MS))), 1, "the first tick beats");
    let first = t + PRESENCE_THROTTLE_MS;
    assert_eq!(publishes(&b.tick(ctx(first + 60_004))), 0);
    assert_eq!(publishes(&b.tick(ctx(first + PRESENCE_EVERY_MS))), 1);
}

#[test]
fn a_line_of_exactly_the_limit_crosses() {
    let now = now_millis();
    let mut b = on([1; 32], now);
    let line = "x".repeat(MAX_CONTENT_BYTES);
    assert_eq!(publishes(&b.outgoing(&line, "a1b2c3d4e5f60718", now, "", &[], ctx(now))), 1);
    let event = message_event(&Keys::generate(), CELL, &line, None, None).unwrap();
    assert!(matches!(classify(&event, CELL, true), Some(Incoming::Message(_))));
    let longer = message_event(&Keys::generate(), CELL, &format!("{line}x"), None, None).unwrap();
    assert!(classify(&longer, CELL, true).is_none());
}

#[test]
fn radio_aliases_keep_the_newest_up_to_the_cap() {
    let mut b = Bridge::new([1; 32]);
    let mut actions = Vec::new();
    for i in 0..=MAX_RADIO_ALIASES {
        let message = BridgedMessage {
            id: format!("e{i}"),
            radio_hint: Some(format!("r{i}")),
            sender: String::new(),
            nickname: None,
            pubkey: String::new(),
            content: String::new(),
            created_at: 0,
        };
        assert!(b.show(message, &mut actions));
    }
    assert!(b.on_radio("r0").is_empty(), "the oldest made room");
    assert_eq!(b.on_radio("r1"), [Action::Unshow("e1".into())]);
}

#[test]
fn the_key_cache_starts_over_past_sixteen_cells() {
    let mut b = Bridge::new([1; 32]);
    let cells: Vec<String> = (0..=MAX_CACHED_KEYS).map(|i| format!("u4pr{i:02}")).collect();
    for cell in &cells[..MAX_CACHED_KEYS] {
        b.keys_for(cell);
    }
    b.keys_for(&cells[0]);
    assert_eq!(b.keys.len(), MAX_CACHED_KEYS, "a cached cell is no reason to clear");
    b.keys_for(&cells[MAX_CACHED_KEYS]);
    assert_eq!(b.keys.len(), 1);
}

#[test]
fn only_an_r_tag_names_the_cell() {
    let tags = [Tag::custom("g", ["zzzzzz"]), Tag::custom("r", [CELL])];
    let event = EventBuilder::new(Kind::Custom(20000), "hi").tags(tags).finalize(&Keys::generate()).unwrap();
    assert_eq!(first_r(&event), Some(CELL));
}

#[test]
fn the_radio_hint_needs_a_16_hex_sender() {
    let hint = |sender: &str| {
        let m = Tag::custom("m", ["x", sender, "1750000000000"]);
        let tags = [Tag::custom("r", [CELL]), m];
        let event = EventBuilder::new(Kind::Custom(20000), "hi").tags(tags).finalize(&Keys::generate()).unwrap();
        match classify(&event, CELL, true) {
            Some(Incoming::Message(m)) => m.radio_hint,
            _ => panic!("not a message"),
        }
    };
    assert!(hint("a1b2c3d4e5f60718").is_some());
    assert_eq!(hint("zzzzzzzzzzzzzzzz"), None);
    assert_eq!(hint("a1b2"), None);
}

#[tokio::test]
async fn the_rendezvous_passes_chat_and_heartbeats_once_each() {
    let (_a, a) = mock().await;
    let (_b, b) = mock().await;
    let urls = [a, b];
    let client = connected(&urls).await;
    let channel = crate::geo::GeoChannel::for_test(client.clone(), Keys::generate(), CELL);
    let cells = crate::notes::feed_cells(CELL);
    let (link, mut events) = Rendezvous::on(channel, &cells).await.unwrap();
    assert_eq!(link.cell(), CELL);

    let other = Keys::generate();
    let line = message_event(&other, CELL, "hello", None, None).unwrap();
    let beat = presence_event(&other, CELL).unwrap();
    let last = message_event(&other, CELL, "last", None, None).unwrap();
    send_all(&urls, &[&line, &beat, &last]).await;
    let mut got = Vec::new();
    while got.last() != Some(&last.id) {
        got.push(next(&mut events).await.id);
    }
    got.sort();
    let mut want = vec![line.id, beat.id, last.id];
    want.sort();
    assert_eq!(got, want, "both relays deliver each event; it passes once");
    let more = tokio::time::timeout(std::time::Duration::from_millis(300), events.recv()).await;
    assert!(more.is_err(), "a second relay's copy passed: {more:?}");

    let ours = message_event(&Keys::generate(), CELL, "ours", None, None).unwrap();
    assert_eq!(link.publish(&ours).await.unwrap().accepted.len(), 2);
    link.disconnect().await;
    assert!(client.relays().await.values().all(|r| r.status() == RelayStatus::Terminated));
}
