//! Ported from iOS `BridgeServiceTests` and `MeshMessageIdentityTests`.

use super::*;
use witchat_protocol::packet::now_millis;

const CELL: &str = "u4pruy";
const SEED: [u8; 32] = [7; 32];
const MESH_SENDER: &str = "a1b2c3d4e5f60718";
const MESH_TS: u64 = 1_750_000_000_000;

struct Fx {
    b: Bridge,
    now: u64,
    relays: bool,
    location: Option<&'static str>,
    advertised: Option<&'static str>,
}

impl Fx {
    fn off() -> Self {
        Self { b: Bridge::new(SEED), now: now_millis(), relays: true, location: Some(CELL), advertised: None }
    }

    fn on() -> Self {
        let mut fx = Self::off();
        fx.enable();
        fx
    }

    fn enable(&mut self) -> Vec<Action> {
        let ctx = self.ctx();
        self.b.set_enabled(true, ctx)
    }

    fn ctx(&self) -> Context<'static> {
        Context { now_ms: self.now, relays_up: self.relays, location: self.location, advertised: self.advertised }
    }

    fn rendezvous(&mut self, event: &Event) -> Vec<Action> {
        let ctx = self.ctx();
        self.b.on_rendezvous(event, Duration::from_millis(500), ctx)
    }

    fn carrier(&mut self, event: &Event, direction: CarrierDirection, directed: bool) -> Vec<Action> {
        let ctx = self.ctx();
        self.b.on_carrier(&carrier(event, direction), "aabbccdd00112233", directed, ctx)
    }

    fn drain(&mut self) -> Vec<Action> {
        let ctx = self.ctx();
        self.b.drain_timer_fired(ctx)
    }

    fn people(&self) -> usize {
        self.b.participants(self.now).len()
    }
}

fn remote_with(keys: &Keys, cell: &str, content: &str, mesh_ts: u64) -> Event {
    message_event(keys, cell, content, Some("remote"), Some((MESH_SENDER, mesh_ts))).unwrap()
}

fn remote(content: &str) -> Event {
    remote_with(&Keys::generate(), CELL, content, MESH_TS)
}

fn radio_id(content: &str) -> String {
    mesh_message_id(MESH_SENDER, MESH_TS, content)
}

fn carrier(event: &Event, direction: CarrierDirection) -> Vec<u8> {
    NostrCarrier::new(direction, CELL, event.as_json().into_bytes()).unwrap().encode()
}

fn shown(actions: &[Action]) -> Vec<BridgedMessage> {
    actions.iter().filter_map(|a| if let Action::Show(m) = a { Some(m.clone()) } else { None }).collect()
}

fn published(actions: &[Action]) -> Vec<(Event, String)> {
    let each = |a: &Action| match a {
        Action::Publish { event, cell } => Some(((**event).clone(), cell.clone())),
        _ => None,
    };
    actions.iter().filter_map(each).collect()
}

fn broadcasts(actions: &[Action]) -> Vec<NostrCarrier> {
    let each = |a: &Action| if let Action::Broadcast(p) = a { NostrCarrier::decode(p) } else { None };
    actions.iter().filter_map(each).collect()
}

fn tag<'a>(event: &'a Event, name: &str) -> Option<&'a [String]> {
    event.tags.iter().map(|t| t.as_slice()).find(|s| s[0] == name)
}

fn tampered(event: &Event) -> Event {
    let mut json: serde_json::Value = serde_json::from_str(&event.as_json()).unwrap();
    json["content"] = serde_json::Value::String(format!("{} (tampered)", event.content));
    Event::from_json(json.to_string()).unwrap()
}

// Radio message identity

#[test]
fn the_radio_id_matches_the_ios_vector() {
    // First 32 hex chars of sha256("0011223344556677|1750000000123|hello mesh").
    assert_eq!(
        mesh_message_id("0011223344556677", 1_750_000_000_123, "hello mesh"),
        "b83f94d81dcdd1b0c0048f6645995dd4"
    );
    assert_eq!(mesh_message_id("AABBCCDD00112233", 1, "x"), mesh_message_id("aabbccdd00112233", 1, "x"));
    assert_eq!(
        mesh_message_id("aabbccdd00112233", 1, "  hello mesh \n"),
        mesh_message_id("aabbccdd00112233", 1, "hello mesh")
    );
    let base = mesh_message_id("aabbccdd00112233", 5, "x");
    assert_ne!(base, mesh_message_id("aabbccdd00112234", 5, "x"));
    assert_ne!(base, mesh_message_id("aabbccdd00112233", 6, "x"));
    assert_ne!(base, mesh_message_id("aabbccdd00112233", 5, "y"));
}

// Switch and cell

#[test]
fn enabling_opens_the_ring_advertises_the_cell_and_says_hello() {
    let mut fx = Fx::off();
    let actions = fx.enable();
    assert!(actions.contains(&Action::Advertise(Some(CELL.into()))));
    let cells = actions.iter().find_map(|a| if let Action::Subscribe(c) = a { Some(c.clone()) } else { None });
    let cells = cells.expect("subscribed");
    assert_eq!((cells.len(), cells[0].as_str()), (9, CELL), "own cell first, then the 8 around it");
    let hello = published(&actions);
    assert_eq!(hello.len(), 1);
    assert_eq!((hello[0].0.kind.as_u16(), hello[0].1.as_str()), (20001, CELL));
    assert_eq!(fx.b.active_cell(), Some(CELL));
    assert!(fx.enable().is_empty(), "same switch: nothing");
    assert!(fx.b.refresh(fx.ctx()).is_empty(), "same cell: nothing");
}

#[test]
fn the_cell_is_the_neighborhood_of_the_fix_or_else_the_islands() {
    let mut fx = Fx::off();
    fx.location = Some("u4pruydq");
    fx.enable();
    assert_eq!(fx.b.active_cell(), Some(CELL), "truncated to 6");

    let mut fx = Fx::off();
    fx.location = None;
    assert!(!fx.enable().iter().any(|a| matches!(a, Action::Subscribe(_))), "no cell yet");
    fx.advertised = Some("9q8yyk");
    let actions = fx.b.tick(fx.ctx());
    assert!(actions.contains(&Action::Advertise(Some("9q8yyk".into()))));
    fx.location = Some("NOT A CELL");
    fx.advertised = Some("also bad");
    let actions = fx.b.tick(fx.ctx());
    assert_eq!(actions, [Action::Unsubscribe, Action::Advertise(None)], "invalid cells are no cells");
}

#[test]
fn disabling_closes_the_ring_and_forgets_queues_and_people() {
    let mut fx = Fx::on();
    fx.rendezvous(&presence_event(&Keys::generate(), CELL).unwrap());
    assert_eq!(fx.people(), 1);
    let actions = fx.b.set_enabled(false, fx.ctx());
    assert_eq!(actions, [Action::Unsubscribe, Action::Advertise(None)]);
    assert_eq!(fx.people(), 0);
    assert!(fx.rendezvous(&remote("after")).is_empty(), "off: subscription events ignored");
    assert!(fx.b.tick(fx.ctx()).is_empty());
}

#[test]
fn the_heartbeat_comes_every_four_minutes_and_not_twice_in_thirty_seconds() {
    let mut fx = Fx::on();
    assert_eq!(published(&fx.b.tick(fx.ctx())).len(), 0, "the switch just sent one");
    fx.now += 31_000;
    assert_eq!(published(&fx.b.presence(fx.ctx())).len(), 1, "throttle over");
    fx.now += 4 * 60_000;
    assert_eq!(published(&fx.b.tick(fx.ctx())).len(), 1);
    fx.now += 60_000;
    assert!(published(&fx.b.tick(fx.ctx())).is_empty(), "not yet due");
    fx.relays = false;
    fx.now += 4 * 60_000;
    assert!(published(&fx.b.tick(fx.ctx())).is_empty(), "no relay: no heartbeat");
}

// Outgoing

#[test]
fn our_line_goes_out_signed_with_its_radio_coordinates() {
    let mut fx = Fx::on();
    let ts = now_millis();
    let actions = fx.b.outgoing("hello hill", "0011223344556677", ts, "tester", &[], fx.ctx());
    let (event, cell) = published(&actions).pop().unwrap();
    assert_eq!(cell, CELL);
    assert!(event.verify().is_ok());
    assert_eq!(event.content, "hello hill");
    assert_eq!(tag(&event, "r").unwrap(), ["r", CELL]);
    assert_eq!(tag(&event, "n").unwrap(), ["n", "tester"]);
    let id = mesh_message_id("0011223344556677", ts, "hello hill");
    assert_eq!(tag(&event, "m").unwrap(), ["m".to_string(), id, "0011223344556677".into(), ts.to_string()]);
    let own = crate::geo::derive_geo_keys(&SEED, &format!("bridge|{CELL}"));
    assert_eq!(event.pubkey, own.public_key(), "the per-cell bridge identity");
    assert_ne!(own.public_key(), crate::geo::derive_geo_keys(&SEED, CELL).public_key(), "not the chat identity");
}

#[test]
fn the_m_tag_stays_unique_per_message_for_old_parsers() {
    let mut fx = Fx::on();
    let a = published(&fx.b.outgoing("first", MESH_SENDER, MESH_TS, "t", &[], fx.ctx()));
    let b = published(&fx.b.outgoing("second", MESH_SENDER, MESH_TS, "t", &[], fx.ctx()));
    assert_eq!(tag(&a[0].0, "m").unwrap()[1], radio_id("first"));
    assert_eq!(tag(&b[0].0, "m").unwrap()[1], radio_id("second"));
}

#[test]
fn nearby_only_off_or_oversized_sends_no_copy() {
    let mut fx = Fx::on();
    fx.b.nearby_only = true;
    assert!(fx.b.outgoing("just us", MESH_SENDER, MESH_TS, "t", &["b".into()], fx.ctx()).is_empty());
    fx.b.nearby_only = false;
    let big = "x".repeat(MAX_CONTENT_BYTES + 1);
    assert!(fx.b.outgoing(&big, MESH_SENDER, MESH_TS, "t", &[], fx.ctx()).is_empty());
    let mut off = Fx::off();
    assert!(off.b.outgoing("hi", MESH_SENDER, MESH_TS, "t", &[], off.ctx()).is_empty());
}

#[test]
fn without_relays_our_line_is_deposited_with_a_bridge_peer() {
    let mut fx = Fx::on();
    fx.relays = false;
    assert!(fx.b.outgoing("alone", MESH_SENDER, MESH_TS, "t", &[], fx.ctx()).is_empty(), "no bridge peer");
    let actions = fx.b.outgoing("no internet here", MESH_SENDER, MESH_TS, "t", &["abcdef0123456789".into()], fx.ctx());
    let [Action::Deposit { peer, payload }] = actions.as_slice() else { panic!("{actions:?}") };
    assert_eq!(peer, "abcdef0123456789");
    let carrier = NostrCarrier::decode(payload).unwrap();
    assert_eq!((carrier.direction, carrier.geohash.as_str()), (CarrierDirection::ToBridge, CELL));
}

#[test]
fn our_own_events_from_the_subscription_are_ignored_even_after_a_restart() {
    let mut fx = Fx::on();
    let ours = published(&fx.b.outgoing("echo me", MESH_SENDER, MESH_TS, "t", &[], fx.ctx())).pop().unwrap().0;
    assert!(fx.rendezvous(&ours).is_empty());

    let mut restarted = Fx::on();
    let own = crate::geo::derive_geo_keys(&SEED, &format!("bridge|{CELL}"));
    let before = remote_with(&own, CELL, "sent before the restart", MESH_TS);
    assert!(restarted.rendezvous(&before).is_empty());
    assert!(restarted.drain().is_empty() && restarted.people() == 0);
}

// Subscription ingress

#[test]
fn a_remote_line_shows_and_rides_out_after_the_holdoff() {
    let mut fx = Fx::on();
    let event = remote("hi from the hill");
    let actions = fx.rendezvous(&event);
    let rows = shown(&actions);
    assert_eq!(rows.len(), 1);
    let pubkey = event.pubkey.to_hex();
    assert_eq!(rows[0].id, event.id.to_hex());
    assert_eq!(rows[0].sender, format!("remote#{}", &pubkey[60..]));
    assert_eq!(rows[0].radio_hint.as_deref(), Some(radio_id("hi from the hill").as_str()));
    assert!(actions.contains(&Action::DrainAfter(Duration::from_millis(500))));
    assert!(broadcasts(&actions).is_empty(), "held for the jitter");
    assert_eq!(fx.people(), 1);
    let out = broadcasts(&fx.drain());
    assert_eq!(out.len(), 1);
    assert_eq!((out[0].direction, out[0].geohash.as_str()), (CarrierDirection::FromBridge, CELL));
}

#[test]
fn another_bridges_broadcast_during_the_holdoff_wins() {
    let mut fx = Fx::on();
    let event = remote("two gateways");
    assert_eq!(shown(&fx.rendezvous(&event)).len(), 1);
    assert!(shown(&fx.carrier(&event, CarrierDirection::FromBridge, false)).is_empty(), "shown once");
    assert!(broadcasts(&fx.drain()).is_empty());
}

#[test]
fn the_ring_is_accepted_and_nothing_outside_it() {
    let mut fx = Fx::on();
    let neighbor = crate::notes::feed_cells(CELL)[1].clone();
    assert_eq!(shown(&fx.rendezvous(&remote_with(&Keys::generate(), &neighbor, "next door", MESH_TS))).len(), 1);
    let far = remote_with(&Keys::generate(), "9q8yyk", "far away", MESH_TS);
    assert!(fx.rendezvous(&far).is_empty());
}

#[test]
fn a_line_the_radio_already_brought_is_neither_shown_nor_carried() {
    let mut fx = Fx::on();
    fx.b.on_radio(&radio_id("heard on the radio"));
    let actions = fx.rendezvous(&remote("heard on the radio"));
    assert!(actions.is_empty(), "{actions:?}");
    assert_eq!(fx.people(), 0, "a public hint does not place the signer");
}

#[test]
fn a_later_radio_copy_replaces_the_bridged_row_and_cancels_the_rebroadcast() {
    let mut fx = Fx::on();
    let event = remote("bridge arrived first");
    assert_eq!(shown(&fx.rendezvous(&event)).len(), 1);
    let actions = fx.b.on_radio(&radio_id("bridge arrived first"));
    assert_eq!(actions, [Action::Unshow(event.id.to_hex())]);
    assert!(broadcasts(&fx.drain()).is_empty());
    assert_eq!(fx.people(), 1);
    assert!(fx.b.on_radio(&radio_id("bridge arrived first")).is_empty(), "replaced once");
    // Another signer copying the coordinates cannot put a row back.
    assert!(shown(&fx.rendezvous(&remote("bridge arrived first"))).is_empty());
    assert!(fx.b.on_radio("").is_empty());
}

#[test]
fn switching_off_keeps_the_alias_a_later_radio_copy_needs() {
    let mut fx = Fx::on();
    let event = remote("radio arrives after opt-out");
    fx.rendezvous(&event);
    fx.b.set_enabled(false, fx.ctx());
    assert_eq!(fx.b.on_radio(&radio_id("radio arrives after opt-out")), [Action::Unshow(event.id.to_hex())]);
}

#[test]
fn a_copied_radio_hint_does_not_hide_the_signer_later() {
    let mut fx = Fx::on();
    let keys = Keys::generate();
    fx.b.on_radio(&radio_id("island echo"));
    fx.rendezvous(&remote_with(&keys, CELL, "island echo", MESH_TS));
    assert_eq!(fx.people(), 0);
    fx.rendezvous(&remote_with(&keys, CELL, "not on the radio yet", MESH_TS + 1));
    assert_eq!(fx.people(), 1);
}

#[test]
fn spoofed_coordinates_or_a_forged_stable_id_cannot_take_the_genuine_rows_slot() {
    let mut fx = Fx::on();
    let spoof = remote("the exact victim message");
    let genuine = remote("the exact victim message");
    let mut rows = shown(&fx.rendezvous(&spoof));
    rows.extend(shown(&fx.rendezvous(&genuine)));
    assert_eq!(rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>(), [spoof.id.to_hex(), genuine.id.to_hex()]);

    let mut fx = Fx::on();
    let tags = [
        Tag::custom("r", [CELL]),
        Tag::custom("m", [radio_id("the real message"), MESH_SENDER.into(), MESH_TS.to_string()]),
    ];
    let forged =
        EventBuilder::new(Kind::Custom(20000), "impostor payload").tags(tags).finalize(&Keys::generate()).unwrap();
    let rows = shown(&fx.rendezvous(&forged));
    assert_eq!(rows[0].radio_hint.as_deref(), Some(mesh_message_id(MESH_SENDER, MESH_TS, "impostor payload").as_str()));
    assert_eq!(shown(&fx.rendezvous(&remote("the real message"))).len(), 1);
}

#[test]
fn an_old_format_or_malformed_m_tag_gives_no_hint() {
    let mut fx = Fx::on();
    for m in [
        vec!["legacy-uuid".to_string()],
        vec!["x".into(), "short".into(), "1".into()],
        vec!["x".into(), MESH_SENDER.into(), "not a number".into()],
    ] {
        let tags = [Tag::custom("r", [CELL]), Tag::custom("m", m)];
        let event = EventBuilder::new(Kind::Custom(20000), "legacy").tags(tags).finalize(&Keys::generate()).unwrap();
        let rows = shown(&fx.rendezvous(&event));
        assert_eq!((rows.len(), rows[0].radio_hint.clone()), (1, None));
    }
}

#[test]
fn a_duplicate_shows_once_and_rides_out_once() {
    let mut fx = Fx::on();
    let event = remote("twice");
    assert_eq!(shown(&fx.rendezvous(&event)).len(), 1);
    assert!(fx.rendezvous(&event).is_empty());
    assert_eq!(broadcasts(&fx.drain()).len(), 1);
}

#[test]
fn presence_counts_someone_and_shows_nothing() {
    let mut fx = Fx::on();
    let keys = Keys::generate();
    fx.rendezvous(&remote_with(&keys, CELL, "named", MESH_TS));
    let actions = fx.rendezvous(&presence_event(&keys, CELL).unwrap());
    assert!(actions.is_empty(), "no row, no rebroadcast");
    let people = fx.b.participants(fx.now);
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].nickname.as_deref(), Some("remote"), "a heartbeat keeps the name");
    assert!(people[0].display_name().starts_with("remote#"));
    fx.now += 10 * 60_000 + 1_000;
    assert_eq!(fx.people(), 0, "aged out");
}

#[test]
fn people_stay_capped_under_a_rotating_key_flood() {
    let mut fx = Fx::on();
    for _ in 0..148 {
        fx.rendezvous(&presence_event(&Keys::generate(), CELL).unwrap());
    }
    assert_eq!(fx.people(), 128);
}

#[test]
fn one_signer_is_rate_limited() {
    let mut fx = Fx::on();
    let keys = Keys::generate();
    let mut count = 0;
    for i in 0..130u64 {
        count += shown(&fx.rendezvous(&remote_with(&keys, CELL, &format!("rate {i}"), MESH_TS + i))).len();
    }
    assert_eq!(count, 120);
}

#[test]
fn junk_cannot_buy_unbounded_signature_checks() {
    let mut fx = Fx::on();
    let junk = tampered(&remote("junk"));
    for _ in 0..720 {
        assert!(fx.rendezvous(&junk).is_empty());
    }
    let good = remote("good");
    assert!(fx.rendezvous(&good).is_empty(), "budget spent");
    fx.now += 61_000;
    assert_eq!(shown(&fx.rendezvous(&good)).len(), 1, "refilled");
}

#[test]
fn a_stale_event_is_refused() {
    let mut fx = Fx::on();
    let event = remote("old");
    fx.now += (15 * 60 + 60) * 1000;
    assert!(fx.rendezvous(&event).is_empty());
}

#[test]
fn rebroadcasts_keep_to_twenty_a_minute_and_drain_later() {
    let mut fx = Fx::on();
    for i in 0..25 {
        fx.rendezvous(&remote(&format!("busy {i}")));
    }
    let first = fx.drain();
    assert_eq!(broadcasts(&first).len(), 20);
    assert!(first.iter().any(|a| matches!(a, Action::DrainAfter(d) if d.as_secs() >= 59)));
    fx.now += 61_000;
    assert_eq!(broadcasts(&fx.drain()).len(), 5);
}

mod radio;
