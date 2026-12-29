use super::*;

const NOW_MS: u64 = 1_800_000_000_000;
const NOW_S: u64 = NOW_MS / 1000;
const CELL: &str = "u4pruyd";
const ALICE: &str = "a1a1a1a1a1a1a1a1";

fn event_at(kind: u16, tag: (&str, &str), secs: u64, content: &str) -> Event {
    EventBuilder::new(Kind::from(kind), content)
        .tags([Tag::custom(tag.0, [tag.1])])
        .custom_created_at(Timestamp::from(secs))
        .finalize(&Keys::generate())
        .unwrap()
}

fn chat(content: &str) -> Event {
    event_at(20000, ("g", CELL), NOW_S, content)
}

fn carrier(direction: CarrierDirection, geohash: &str, json: String) -> Vec<u8> {
    NostrCarrier::new(direction, geohash, json.into_bytes()).unwrap().encode()
}

fn deposit(event: &Event) -> Vec<u8> {
    carrier(CarrierDirection::ToGateway, CELL, event.as_json())
}

fn downlink(event: &Event) -> Vec<u8> {
    carrier(CarrierDirection::FromGateway, CELL, event.as_json())
}

/// Same id and signature, different content: fails `verify`.
fn forged(event: &Event) -> String {
    let mut json: serde_json::Value = serde_json::from_str(&event.as_json()).unwrap();
    json["content"] = "forged".into();
    json.to_string()
}

fn publishes(actions: &[Action]) -> usize {
    actions.iter().filter(|a| matches!(a, Action::Publish { .. })).count()
}

fn delivers(actions: &[Action]) -> usize {
    actions.iter().filter(|a| matches!(a, Action::Deliver { .. })).count()
}

fn broadcasts(actions: &[Action]) -> Vec<NostrCarrier> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Broadcast(p) => NostrCarrier::decode(p),
            _ => None,
        })
        .collect()
}

#[test]
fn a_deposit_is_published_once_and_shown() {
    let mut gw = Gateway::new(true);
    let event = chat("hi");
    let actions = gw.on_carrier(&deposit(&event), ALICE, true, true, NOW_MS);
    assert_eq!(
        actions,
        [
            Action::Publish { event: Box::new(event.clone()), geohash: CELL.into() },
            Action::Deliver { event: Box::new(event.clone()), geohash: CELL.into() },
        ]
    );
    assert!(gw.on_carrier(&deposit(&event), ALICE, true, true, NOW_MS).is_empty(), "repeat absorbed");
}

#[test]
fn deposits_need_the_switch_and_a_directed_packet() {
    let event = chat("hi");
    assert!(Gateway::new(false).on_carrier(&deposit(&event), ALICE, true, true, NOW_MS).is_empty());
    let mut gw = Gateway::new(true);
    assert!(gw.on_carrier(&deposit(&event), ALICE, false, true, NOW_MS).is_empty(), "broadcast uplink");
    assert!(gw.on_carrier(&downlink(&event), ALICE, true, true, NOW_MS).is_empty(), "directed downlink");
    let bridge = carrier(CarrierDirection::ToBridge, CELL, event.as_json());
    assert!(gw.on_carrier(&bridge, ALICE, true, true, NOW_MS).is_empty(), "bridge is not ours");
    assert!(gw.on_carrier(b"junk", ALICE, true, true, NOW_MS).is_empty());
}

#[test]
fn deposits_that_fail_validation_are_dropped() {
    let mut gw = Gateway::new(true);
    let refused = [
        ("bad signature", carrier(CarrierDirection::ToGateway, CELL, forged(&chat("x")))),
        ("DM kind", deposit(&event_at(4, ("g", CELL), NOW_S, "x"))),
        ("presence kind", deposit(&event_at(20001, ("g", CELL), NOW_S, ""))),
        ("other cell", deposit(&event_at(20000, ("g", "u4pru"), NOW_S, "x"))),
        ("r tag", deposit(&event_at(20000, ("r", CELL), NOW_S, "x"))),
        ("stale", deposit(&event_at(20000, ("g", CELL), NOW_S - 15 * 60 - 1, "x"))),
        ("future", deposit(&event_at(20000, ("g", CELL), NOW_S + 15 * 60 + 1, "x"))),
        (
            "not a geohash",
            carrier(CarrierDirection::ToGateway, "u4pa", event_at(20000, ("g", "u4pa"), NOW_S, "x").as_json()),
        ),
        ("not json", carrier(CarrierDirection::ToGateway, CELL, "{".into())),
    ];
    for (why, payload) in refused {
        assert!(gw.on_carrier(&payload, ALICE, true, true, NOW_MS).is_empty(), "{why}");
    }
    for kind in CARRIED_KINDS {
        let edge = event_at(kind, ("g", CELL), NOW_S - 15 * 60, "x");
        assert_eq!(publishes(&gw.on_carrier(&deposit(&edge), ALICE, true, true, NOW_MS)), 1, "kind {kind}");
    }
}

#[test]
fn deposits_queue_while_relays_are_down_and_flush_on_reconnect() {
    let mut gw = Gateway::new(true);
    let event = chat("queued");
    let actions = gw.on_carrier(&deposit(&event), ALICE, true, false, NOW_MS);
    assert_eq!((publishes(&actions), delivers(&actions)), (0, 1));
    assert_eq!(gw.engine().queued_uplinks().len(), 1);
    assert!(gw.on_carrier(&deposit(&event), ALICE, true, false, NOW_MS).is_empty(), "a queued id is a duplicate");
    assert!(gw.flush_queued_uplinks(false).is_empty(), "still down");
    assert_eq!(publishes(&gw.flush_queued_uplinks(true)), 1);
    assert!(gw.flush_queued_uplinks(true).is_empty(), "flushed once");

    // Five queued per depositor; a sixth is neither queued nor shown.
    for n in 0..5 {
        assert_eq!(delivers(&gw.on_carrier(&deposit(&chat(&n.to_string())), ALICE, true, false, NOW_MS)), 1);
    }
    assert!(gw.on_carrier(&deposit(&chat("6th")), ALICE, true, false, NOW_MS).is_empty());
    assert_eq!(delivers(&gw.on_carrier(&deposit(&chat("bob")), "b0b0b0b0b0b0b0b0", true, false, NOW_MS)), 1);
}

#[test]
fn the_queue_drops_its_oldest_past_twenty() {
    let mut engine = RelayEngine::new(LIMITS);
    let first = chat("first");
    assert!(engine.enqueue_uplink("p0", CELL, first.clone()));
    for n in 1..21 {
        assert!(engine.enqueue_uplink(&format!("p{}", n % 7), CELL, chat(&n.to_string())));
    }
    assert_eq!(engine.queued_uplinks().len(), 20);
    assert!(!engine.is_uplink_duplicate(&first.id.to_hex()), "oldest evicted");
}

#[test]
fn each_depositor_gets_ten_deposits_a_minute() {
    let mut gw = Gateway::new(true);
    for n in 0..10 {
        assert_eq!(publishes(&gw.on_carrier(&deposit(&chat(&n.to_string())), ALICE, true, true, NOW_MS)), 1);
    }
    assert!(gw.on_carrier(&deposit(&chat("11th")), ALICE, true, true, NOW_MS + 59_999).is_empty());
    assert_eq!(publishes(&gw.on_carrier(&deposit(&chat("other")), "b0b0b0b0b0b0b0b0", true, true, NOW_MS)), 1);
    assert_eq!(publishes(&gw.on_carrier(&deposit(&chat("later")), ALICE, true, true, NOW_MS + 60_001)), 1);
}

#[test]
fn a_downlink_is_shown_once_and_a_forgery_cannot_poison_it() {
    let mut gw = Gateway::new(false);
    let event = chat("from the internet");
    let forgery = carrier(CarrierDirection::FromGateway, CELL, forged(&event));
    assert!(gw.on_carrier(&forgery, ALICE, false, false, NOW_MS).is_empty());
    assert_eq!(
        gw.on_carrier(&downlink(&event), ALICE, false, false, NOW_MS),
        [Action::Deliver { event: Box::new(event.clone()), geohash: CELL.into() }],
        "receivers need no switch"
    );
    assert!(gw.on_carrier(&downlink(&event), ALICE, false, false, NOW_MS).is_empty(), "multi-hop copy");
}

#[test]
fn relay_events_are_rebroadcast_once_when_fresh_and_ours_to_carry() {
    let mut gw = Gateway::new(true);
    let event = chat("relay");
    let sent = broadcasts(&gw.rebroadcast(&event, CELL, true, NOW_MS));
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].direction, CarrierDirection::FromGateway);
    assert_eq!(Event::from_json(&sent[0].event_json).unwrap(), event);
    assert!(gw.rebroadcast(&event, CELL, true, NOW_MS).is_empty(), "once");

    let refused = [
        ("stale backfill", event_at(20000, ("g", CELL), NOW_S - 15 * 60 - 1, "old"), true),
        ("other cell", event_at(20000, ("g", "u4pru"), NOW_S, "x"), true),
        ("presence", event_at(20001, ("g", CELL), NOW_S, ""), true),
    ];
    for (why, event, verified) in refused {
        assert!(gw.rebroadcast(&event, CELL, verified, NOW_MS).is_empty(), "{why}");
    }
    let bad: Event = serde_json::from_str(&forged(&chat("x"))).unwrap();
    assert!(gw.rebroadcast(&bad, CELL, false, NOW_MS).is_empty(), "unverified and bad");
    assert!(Gateway::new(false).rebroadcast(&chat("x"), CELL, true, NOW_MS).is_empty(), "switch off");
}

#[test]
fn no_echo_of_what_we_published_or_learned_from_the_mesh() {
    let mut gw = Gateway::new(true);
    let deposited = chat("deposited");
    gw.on_carrier(&deposit(&deposited), ALICE, true, true, NOW_MS);
    assert!(gw.rebroadcast(&deposited, CELL, true, NOW_MS).is_empty(), "our relay echo");
    let learned = chat("learned");
    gw.on_carrier(&downlink(&learned), ALICE, false, true, NOW_MS);
    assert!(gw.rebroadcast(&learned, CELL, true, NOW_MS).is_empty(), "rule 1");
    assert!(gw.on_carrier(&deposit(&learned), ALICE, true, true, NOW_MS).is_empty(), "never re-published");
    assert!(gw.uplink(&learned, CELL, false, &[ALICE.into()]).is_none(), "never re-uplinked");
    assert!(gw.uplink(&deposited, CELL, false, &[ALICE.into()]).is_none());
}

#[test]
fn downlinks_keep_to_thirty_a_minute_and_drain_later() {
    let mut gw = Gateway::new(true);
    let mut sent = 0;
    let mut timers = Vec::new();
    for n in 0..32 {
        let actions = gw.rebroadcast(&chat(&n.to_string()), CELL, true, NOW_MS + n);
        sent += broadcasts(&actions).len();
        timers.extend(actions.iter().filter_map(|a| match a {
            Action::DrainAfter(d) => Some(*d),
            _ => None,
        }));
    }
    assert_eq!(sent, 30);
    assert_eq!(timers, [Duration::from_millis(60_000 - 30)], "one timer, until the oldest send ages out");
    assert_eq!(gw.engine().pending_downlinks(), 2);
    assert!(
        matches!(gw.drain_timer_fired(NOW_MS + 59_999)[..], [Action::DrainAfter(_)]),
        "too early: the timer is armed again"
    );
    let late = gw.drain_timer_fired(NOW_MS + 60_031);
    assert_eq!(broadcasts(&late).len(), 2);
}

#[test]
fn the_pending_downlinks_keep_the_newest_thirty() {
    let mut engine = RelayEngine::new(LIMITS);
    for n in 0..35 {
        engine.enqueue_pending_downlink(chat(&n.to_string()), CELL);
    }
    assert_eq!(engine.pending_downlinks(), 30);
}

#[test]
fn we_uplink_through_the_first_gateway_only_without_relays() {
    let gw = Gateway::new(false);
    let event = chat("mine");
    let gateways = ["g1g1g1g1g1g1g1g1".to_string(), "g2g2g2g2g2g2g2g2".to_string()];
    assert!(gw.uplink(&event, CELL, true, &gateways).is_none(), "relays up");
    assert!(gw.uplink(&event, CELL, false, &[]).is_none(), "no gateway");
    let (to, payload) = gw.uplink(&event, CELL, false, &gateways).unwrap();
    assert_eq!(to, gateways[0]);
    let sent = NostrCarrier::decode(&payload).unwrap();
    assert_eq!((sent.direction, sent.geohash.as_str()), (CarrierDirection::ToGateway, CELL));
    assert_eq!(Event::from_json(&sent.event_json).unwrap(), event);
}

#[test]
fn switching_off_drops_queues_and_panic_drops_everything() {
    let mut gw = Gateway::new(true);
    gw.on_carrier(&deposit(&chat("q")), ALICE, true, false, NOW_MS);
    assert!(!gw.set_enabled(true), "no change");
    assert!(gw.set_enabled(false));
    assert!(gw.engine().queued_uplinks().is_empty());
    assert!(gw.flush_queued_uplinks(true).is_empty() && gw.drain_timer_fired(NOW_MS).is_empty());

    gw.set_enabled(true);
    let event = chat("published");
    gw.on_carrier(&deposit(&event), ALICE, true, true, NOW_MS);
    gw.reset();
    assert!(!gw.is_enabled());
    gw.set_enabled(true);
    assert_eq!(publishes(&gw.on_carrier(&deposit(&event), ALICE, true, true, NOW_MS)), 1, "caches wiped");
}

#[test]
fn bounded_id_sets_evict_the_oldest() {
    let mut ids = BoundedIdSet::new(2);
    assert!(ids.insert("a") && ids.insert("b") && !ids.insert("a"));
    assert!(ids.insert("c"));
    assert!(!ids.contains("a") && ids.contains("b") && ids.contains("c"));
}

#[test]
fn the_relay_gate_passes_only_verified_fresh_downlinks() {
    let mut gate = CarrierGate::default();
    assert!(gate.accepts(&downlink(&chat("ok")), NOW_MS));
    let bridge = carrier(CarrierDirection::FromBridge, CELL, event_at(20001, ("r", CELL), NOW_S, "").as_json());
    assert!(gate.accepts(&bridge, NOW_MS), "bridge downlinks still relay");
    let refused = [
        ("uplink", deposit(&chat("x"))),
        ("bad signature", carrier(CarrierDirection::FromGateway, CELL, forged(&chat("x")))),
        ("stale", downlink(&event_at(20000, ("g", CELL), NOW_S - 15 * 60 - 1, "x"))),
        ("kind", downlink(&event_at(4, ("g", CELL), NOW_S, "x"))),
        ("gateway with r", downlink(&event_at(20000, ("r", CELL), NOW_S, "x"))),
        ("bridge with g", carrier(CarrierDirection::FromBridge, CELL, chat("x").as_json())),
        ("bridge kind 1", carrier(CarrierDirection::FromBridge, CELL, event_at(1, ("r", CELL), NOW_S, "x").as_json())),
        (
            "geohash",
            carrier(CarrierDirection::FromGateway, "u4pa", event_at(20000, ("g", "u4pa"), NOW_S, "x").as_json()),
        ),
        ("junk", b"junk".to_vec()),
    ];
    for (why, payload) in refused {
        assert!(!gate.accepts(&payload, NOW_MS), "{why}");
    }
}

#[test]
fn the_relay_gate_caps_verifications_at_720_a_minute() {
    let mut gate = CarrierGate::default();
    let payload = downlink(&chat("flood"));
    for n in 0..720 {
        assert!(gate.accepts(&payload, NOW_MS), "check {n}");
    }
    assert!(!gate.accepts(&payload, NOW_MS), "bucket empty");
    assert!(!gate.accepts(&payload, NOW_MS + 80), "under one token back");
    assert!(gate.accepts(&payload, NOW_MS + 90), "one token per 83 ms");
    let idle = NOW_MS + 600_000;
    for n in 0..720 {
        assert!(gate.accepts(&payload, idle), "after idling, check {n}");
    }
    assert!(!gate.accepts(&payload, idle), "the bucket holds at most 720");
}

#[test]
fn the_router_gate_runs_on_the_system_clock() {
    let mut gate = relay_gate();
    let now = witchat_protocol::packet::now_millis() / 1000;
    assert!(gate(&downlink(&event_at(20000, ("g", CELL), now, "now"))));
    assert!(!gate(&downlink(&event_at(20000, ("g", CELL), now - 3600, "an hour ago"))));
}

#[test]
fn a_full_budget_queues_no_stale_or_repeated_event_and_sends_none_gone_stale() {
    let mut gw = Gateway::new(true);
    for n in 0..30 {
        gw.rebroadcast(&chat(&n.to_string()), CELL, true, NOW_MS);
    }
    let stale = event_at(20000, ("g", CELL), NOW_S - 15 * 60 - 1, "old");
    gw.rebroadcast(&stale, CELL, true, NOW_MS);
    assert_eq!(gw.engine().pending_downlinks(), 0, "backfill takes no queue room");
    let waiting = chat("waiting");
    gw.rebroadcast(&waiting, CELL, true, NOW_MS);
    gw.rebroadcast(&waiting, CELL, true, NOW_MS);
    assert_eq!(gw.engine().pending_downlinks(), 1, "queued once");

    // Fresh when queued, stale by the time the window frees.
    let ageing = event_at(20000, ("g", CELL), NOW_S - 15 * 60 + 30, "ageing");
    gw.rebroadcast(&ageing, CELL, true, NOW_MS);
    assert_eq!(gw.engine().pending_downlinks(), 2);
    let sent = broadcasts(&gw.drain_timer_fired(NOW_MS + 60_001));
    assert_eq!(sent.len(), 1, "only the event still fresh goes out");
    assert_eq!(Event::from_json(&sent[0].event_json).unwrap(), waiting);
}

#[test]
fn the_switch_trust_in_the_relay_check_and_chat_kinds() {
    assert!(Gateway::new(true).is_enabled() && !Gateway::new(false).is_enabled());
    let mut gw = Gateway::new(true);
    assert_eq!(broadcasts(&gw.rebroadcast(&chat("checked here"), CELL, false, NOW_MS)).len(), 1);
    let bad: Event = serde_json::from_str(&forged(&chat("x"))).unwrap();
    assert_eq!(broadcasts(&gw.rebroadcast(&bad, CELL, true, NOW_MS)).len(), 1, "the relay pipeline checked it");
    assert!(is_chat(&chat("x")));
    assert!(!is_chat(&event_at(20001, ("g", CELL), NOW_S, "")));
}
