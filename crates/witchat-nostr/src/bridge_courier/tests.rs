use super::*;
use base64::Engine as _;
use witchat_protocol::courier::{epoch_day, recipient_tag, MAX_CIPHERTEXT};

const NOW: u64 = 1_765_000_000_000;
const BOB: [u8; 32] = [7; 32];

fn envelope_for(key: &[u8; 32], body: u8) -> CourierEnvelope {
    CourierEnvelope::new(recipient_tag(key, epoch_day(NOW)), NOW + MAX_LIFETIME_MS, vec![body; 64], 1)
}

fn on() -> BridgeCourier {
    let mut c = BridgeCourier::default();
    c.set_enabled(true);
    c
}

fn publish_of(actions: &[Action]) -> (Event, Ticket) {
    match actions {
        [Action::Publish { event, ticket }] => (*event.clone(), ticket.clone()),
        other => panic!("expected one publish, got {other:?}"),
    }
}

fn deposit(c: &mut BridgeCourier, id: &str, key: &[u8; 32], relays_up: bool) -> Vec<Action> {
    c.deposit(id, key, NOW, relays_up, || Some(envelope_for(key, 1)))
}

fn tags_hex(key: &[u8; 32]) -> Vec<String> {
    candidate_tags(key, NOW).iter().map(|t| hexutil::encode(t)).collect()
}

/// A drop carrying an envelope for `key`, labeled for `label` (else `key`).
fn drop_for(key: &[u8; 32], label: Option<[u8; 32]>) -> Event {
    let content = base64::engine::general_purpose::STANDARD.encode(envelope_for(key, 9).encode().unwrap());
    let x = Tag::custom("x", [hexutil::encode(&recipient_tag(&label.unwrap_or(*key), epoch_day(NOW)))]);
    EventBuilder::new(Kind::Custom(DROP_KIND), content).tags([x]).finalize(&Keys::generate()).unwrap()
}

#[test]
fn a_drop_is_kind_1401_tagged_with_its_recipient_and_expiry() {
    let env = envelope_for(&BOB, 1);
    let event = drop_event(&Keys::generate(), &env.encode().unwrap(), &env).unwrap();
    assert_eq!(event.kind, Kind::Custom(1401));
    let tag = |name: &str| event.tags.iter().map(|t| t.as_slice().to_vec()).find(|t| t[0] == name).unwrap()[1].clone();
    assert_eq!(tag("x"), hexutil::encode(&env.recipient_tag));
    assert_eq!(tag("expiration"), ((NOW + MAX_LIFETIME_MS) / 1000).to_string());
    let content = base64::engine::general_purpose::STANDARD.decode(event.content.as_bytes()).unwrap();
    assert_eq!(content, env.encode().unwrap());
    assert!(event.verify().is_ok());

    let json = drop_filter(&tags_hex(&BOB), 5).as_json();
    for part in ["\"kinds\":[1401]", "\"#x\":[", "\"since\":5", "\"limit\":100"] {
        assert!(json.contains(part), "{json} lacks {part}");
    }
}

#[test]
fn the_sender_key_is_scoped_to_message_and_recipient() {
    let key = sender_drop_key("m1", &BOB);
    assert_eq!(key, sender_drop_key("m1", &BOB));
    assert!(key.starts_with("v2:") && key.len() == 3 + 64);
    assert_ne!(key, sender_drop_key("m2", &BOB));
    assert_ne!(key, sender_drop_key("m1", &[8; 32]));
    // Length prefixes keep the fields apart.
    assert_ne!(sender_drop_key("ab", b"c"), sender_drop_key("a", b"bc"));
}

#[test]
fn a_dm_drop_is_carried_once_a_relay_accepts_it() {
    let mut c = BridgeCourier::default();
    assert!(c.deposit("m1", &BOB, NOW, true, || panic!("sealed while off")).is_empty());
    c.set_enabled(true);
    let (first, ticket) = publish_of(&deposit(&mut c, "m1", &BOB, true));
    // In flight: no second seal.
    assert!(c.deposit("m1", &BOB, NOW, true, || panic!("sealed twice")).is_empty());
    assert!(!c.take_dirty());
    let carried = c.published(ticket.clone(), true, NOW);
    assert_eq!(carried, vec![Action::Carried { message_id: "m1".into(), forward_secret: false }]);
    assert!(c.take_dirty());
    // A duplicate answer does nothing.
    assert!(c.published(ticket, true, NOW).is_empty());
    assert!(c.deposit("m1", &BOB, NOW, true, || panic!("sealed after acceptance")).is_empty());
    // Another recipient with the same id is its own drop, under a fresh key.
    let (other, _) = publish_of(&deposit(&mut c, "m1", &[8; 32], true));
    assert_ne!(first.pubkey, other.pubkey);
}

#[test]
fn a_prekey_sealed_drop_is_carried_forward_secret() {
    let mut c = on();
    let mut env = envelope_for(&BOB, 1);
    env.prekey_id = Some(4);
    let (_, ticket) = publish_of(&c.deposit("m1", &BOB, NOW, true, || Some(env)));
    assert_eq!(c.published(ticket, true, NOW), vec![Action::Carried { message_id: "m1".into(), forward_secret: true }]);
}

#[test]
fn a_refused_drop_can_be_tried_again() {
    let mut c = on();
    let (_, ticket) = publish_of(&deposit(&mut c, "m1", &BOB, true));
    assert!(c.published(ticket, false, NOW).is_empty());
    assert!(!c.take_dirty());
    publish_of(&deposit(&mut c, "m1", &BOB, true));
}

#[test]
fn a_wipe_forgets_drops_and_voids_answers_in_flight() {
    let mut c = on();
    let (_, accepted) = publish_of(&deposit(&mut c, "m1", &BOB, true));
    c.published(accepted, true, NOW);
    let (_, in_flight) = publish_of(&deposit(&mut c, "m2", &BOB, true));
    c.wipe();
    assert!(c.take_dirty());
    assert!(c.published(in_flight, true, NOW).is_empty());
    publish_of(&deposit(&mut c, "m1", &BOB, true));
    assert_eq!(c.snapshot(), Snapshot::default());
}

#[test]
fn an_oversize_envelope_is_refused_without_sealing_again() {
    let mut c = on();
    let big = CourierEnvelope { ciphertext: vec![0; MAX_CIPHERTEXT + 1], ..envelope_for(&BOB, 1) };
    assert!(c.deposit("m1", &BOB, NOW, true, || Some(big)).is_empty());
    assert!(c.deposit("m1", &BOB, NOW, true, || panic!("sealed an oversize DM twice")).is_empty());
    let full = CourierEnvelope { ciphertext: vec![0; MAX_CIPHERTEXT], ..envelope_for(&BOB, 1) };
    publish_of(&c.deposit("m2", &BOB, NOW, true, || Some(full)));
}

#[test]
fn a_fetched_drop_over_the_cap_is_ignored() {
    let mut c = on();
    c.refresh(NOW, true, Some(&BOB), &[]);
    let env = envelope_for(&BOB, 9);
    let x = Tag::custom("x", [hexutil::encode(&env.recipient_tag)]);
    // An unknown TLV entry pads the envelope; it still decodes.
    let padded = |total: usize| {
        let mut bytes = env.encode().unwrap();
        let pad = total - bytes.len() - 3;
        bytes.push(0xEE);
        bytes.extend_from_slice(&(pad as u16).to_be_bytes());
        bytes.resize(total, 0);
        bytes
    };
    let event_of = |bytes: &[u8]| {
        let content = base64::engine::general_purpose::STANDARD.encode(bytes);
        EventBuilder::new(Kind::Custom(DROP_KIND), content).tags([x.clone()]).finalize(&Keys::generate()).unwrap()
    };
    let mut opened = false;
    c.on_drop(
        &event_of(&padded(MAX_DROP_ENVELOPE_BYTES)),
        NOW,
        |_| {
            opened = true;
            true
        },
        |_, _| panic!(),
    );
    assert!(opened, "a drop at the cap opens");
    c.on_drop(&event_of(&padded(MAX_DROP_ENVELOPE_BYTES + 1)), NOW, |_| panic!("over the cap"), |_, _| panic!());
}

#[test]
fn an_expired_envelope_is_not_published() {
    let mut c = on();
    let stale = CourierEnvelope { expiry_ms: NOW, ..envelope_for(&BOB, 1) };
    assert!(c.deposit("m1", &BOB, NOW, true, || Some(stale)).is_empty());
    publish_of(&deposit(&mut c, "m1", &BOB, true));
}

#[test]
fn drops_wait_for_relays_and_the_oldest_give_way() {
    let mut c = on();
    for i in 0..=MAX_PENDING_DROPS {
        assert!(deposit(&mut c, &format!("m{i}"), &BOB, false).is_empty());
    }
    // m0 was evicted, so it may queue again; m1 is still waiting.
    assert!(c.deposit("m1", &BOB, NOW, false, || panic!("queued twice")).is_empty());
    assert!(c.flush_pending(NOW, false).is_empty());
    let actions = c.refresh(NOW, true, Some(&[1; 32]), &[]);
    let publishes = actions.iter().filter(|a| matches!(a, Action::Publish { .. })).count();
    assert_eq!(publishes, MAX_PENDING_DROPS);
    assert!(deposit(&mut c, "m0", &BOB, false).is_empty());
    assert_eq!(c.flush_pending(NOW, true).len(), 1);
}

#[test]
fn turning_the_switch_off_drops_the_queue() {
    let mut c = on();
    deposit(&mut c, "m1", &BOB, false);
    c.set_enabled(false);
    c.refresh(NOW, true, Some(&[1; 32]), &[]);
    c.set_enabled(true);
    assert!(c.flush_pending(NOW, true).is_empty());
}

#[test]
fn carried_mail_is_published_once_in_flight() {
    let mut c = on();
    let held = vec![envelope_for(&BOB, 1), envelope_for(&BOB, 2)];
    assert!(c.publish_held(held.clone(), NOW, false).is_empty());
    let actions = c.publish_held(held.clone(), NOW, true);
    assert_eq!(actions.len(), 2);
    assert!(c.publish_held(held.clone(), NOW, true).is_empty());
    let tickets: Vec<Ticket> = actions
        .into_iter()
        .map(|a| match a {
            Action::Publish { ticket, .. } => ticket,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(c.published(tickets[0].clone(), true, NOW), vec![Action::HeldPublished(vec![1; 64])]);
    assert!(c.published(tickets[1].clone(), false, NOW).is_empty());
    // Both are free for another attempt; the store's cooldown decides.
    assert_eq!(c.publish_held(held, NOW, true).len(), 2);
    let mut off = BridgeCourier::default();
    assert!(off.publish_held(vec![envelope_for(&BOB, 1)], NOW, true).is_empty());
}

#[test]
fn the_subscription_follows_our_tags_and_verified_peers() {
    let mut c = BridgeCourier::default();
    assert!(c.refresh(NOW, true, Some(&[1; 32]), &[]).is_empty());
    c.set_enabled(true);
    let mut mine = tags_hex(&[1; 32]);
    mine.sort();
    assert_eq!(c.refresh(NOW, true, Some(&[1; 32]), &[]), vec![Action::Subscribe(mine.clone())]);
    assert!(c.refresh(NOW, true, Some(&[1; 32]), &[]).is_empty());
    let peers = [("bob".to_string(), BOB)];
    let Action::Subscribe(both) = &c.refresh(NOW, true, Some(&[1; 32]), &peers)[0] else { panic!() };
    assert_eq!(both.len(), 6);
    assert!(both.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(c.refresh(NOW, false, Some(&[1; 32]), &peers), vec![Action::Unsubscribe]);
    assert!(c.refresh(NOW, false, Some(&[1; 32]), &peers).is_empty());
    assert_eq!(c.refresh(NOW, true, None, &[]), Vec::new());
    assert!(matches!(&c.refresh(NOW, true, None, &peers)[..], [Action::Subscribe(t)] if t.len() == 3));
    assert_eq!(c.refresh(NOW, true, None, &[]), vec![Action::Unsubscribe]);
    c.refresh(NOW, true, None, &peers);
    c.set_enabled(false);
    assert_eq!(c.refresh(NOW, true, None, &peers), vec![Action::Unsubscribe]);
}

#[test]
fn at_most_sixteen_peers_are_watched() {
    let mut c = on();
    let peers: Vec<(String, [u8; 32])> = (0..20u8).map(|i| (format!("p{i}"), [i + 10; 32])).collect();
    let Action::Subscribe(tags) = &c.refresh(NOW, true, None, &peers)[0] else { panic!() };
    assert_eq!(tags.len(), MAX_WATCHED_PEERS * 3);
}

#[test]
fn a_drop_for_us_opens_once() {
    let mut c = on();
    c.refresh(NOW, true, Some(&BOB), &[]);
    let event = drop_for(&BOB, None);
    let mut opened = 0;
    c.on_drop(&event, NOW, |_| false, |_, _| panic!());
    assert!(!c.take_dirty());
    c.on_drop(
        &event,
        NOW,
        |env| {
            opened += 1;
            env.recipient_tag == recipient_tag(&BOB, epoch_day(NOW))
        },
        |_, _| panic!(),
    );
    assert_eq!(opened, 1);
    assert!(c.take_dirty());
    c.on_drop(&event, NOW, |_| panic!("opened twice"), |_, _| panic!());
    assert!(c.snapshot().seen.contains_key(&event.id.to_hex()));
}

#[test]
fn a_drop_for_a_watched_peer_is_handed_over() {
    let mut c = on();
    c.refresh(NOW, true, Some(&[1; 32]), &[("bob".into(), BOB)]);
    let event = drop_for(&BOB, None);
    c.on_drop(&event, NOW, |_| panic!("opened"), |_, peer| peer == "carol");
    let mut to = None;
    c.on_drop(
        &event,
        NOW,
        |_| panic!("opened"),
        |_, peer| {
            to = Some(peer.to_string());
            true
        },
    );
    assert_eq!(to.as_deref(), Some("bob"));
    c.on_drop(&event, NOW, |_| panic!(), |_, _| panic!("handed twice"));
}

#[test]
fn foreign_mislabeled_and_off_drops_are_ignored() {
    let mut c = on();
    c.refresh(NOW, true, Some(&BOB), &[]);
    c.on_drop(&drop_for(&[3; 32], None), NOW, |_| panic!(), |_, _| panic!());
    // Labeled for us, but the envelope inside is for someone else.
    c.on_drop(&drop_for(&[3; 32], Some(BOB)), NOW, |_| panic!("mislabeled"), |_, _| panic!());
    let late = drop_for(&BOB, None);
    c.on_drop(&late, NOW + MAX_LIFETIME_MS, |_| panic!("expired"), |_, _| panic!());
    c.set_enabled(false);
    c.on_drop(&late, NOW, |_| panic!("off"), |_, _| panic!());
}

#[test]
fn announces_refresh_at_most_once_a_minute_with_a_trailing_one() {
    let mut c = BridgeCourier::default();
    assert!(!c.verified_announce(NOW));
    c.set_enabled(true);
    c.refresh(NOW, true, None, &[]);
    assert!(c.verified_announce(NOW));
    assert!(!c.verified_announce(NOW + 10_000));
    assert!(!c.take_refresh_due(NOW + ANNOUNCE_DEBOUNCE_MS - 1));
    assert!(c.take_refresh_due(NOW + ANNOUNCE_DEBOUNCE_MS));
    assert!(!c.take_refresh_due(NOW + ANNOUNCE_DEBOUNCE_MS + 1));
    assert!(c.verified_announce(NOW + 2 * ANNOUNCE_DEBOUNCE_MS));
    // The periodic refresh, for day rollover.
    assert!(!c.take_refresh_due(NOW + REFRESH_EVERY_MS - 1));
    assert!(c.take_refresh_due(NOW + REFRESH_EVERY_MS));
    c.set_enabled(false);
    assert!(!c.take_refresh_due(NOW + REFRESH_EVERY_MS));
}

#[test]
fn the_record_survives_a_restart_for_a_day() {
    let mut c = on();
    let (_, ticket) = publish_of(&deposit(&mut c, "m1", &BOB, true));
    c.published(ticket, true, NOW);
    let mut restored = BridgeCourier::restore(c.snapshot(), NOW + 1000);
    restored.set_enabled(true);
    assert!(restored.deposit("m1", &BOB, NOW, true, || panic!("published again after a restart")).is_empty());
    let mut later = BridgeCourier::restore(c.snapshot(), NOW + MAX_LIFETIME_MS + 1);
    later.set_enabled(true);
    publish_of(&deposit(&mut later, "m1", &BOB, true));
}

#[test]
fn expiring_ids_age_out_and_keep_the_newest() {
    let mut ids = ExpiringIds::new(2, 100);
    assert!(ids.insert("a", 0));
    assert!(!ids.insert("a", 50));
    assert!(ids.contains("a", 100));
    assert!(!ids.contains("a", 101));
    ids.insert("b", 10);
    ids.insert("c", 20);
    assert!(!ids.contains("a", 20) && ids.contains("b", 20) && ids.contains("c", 20));
    assert!(ids.insert("a", 200));
    assert_eq!(ids.entries().len(), 1);
}

#[test]
fn an_older_attempts_answer_does_not_complete_a_newer_one() {
    let mut c = on();
    let (_, first) = publish_of(&deposit(&mut c, "m1", &BOB, true));
    c.published(first.clone(), false, NOW);
    let (_, second) = publish_of(&deposit(&mut c, "m1", &BOB, true));
    assert!(c.published(first, true, NOW).is_empty(), "a late answer for the first attempt");
    assert_eq!(c.published(second, true, NOW).len(), 1);
}

#[test]
fn a_wipe_voids_carried_mail_in_flight_and_resets_every_record() {
    let mut c = on();
    c.refresh(NOW, true, Some(&BOB), &[]);
    let (_, held) = publish_of(&c.publish_held(vec![envelope_for(&[3; 32], 1)], NOW, true));
    let big = CourierEnvelope { ciphertext: vec![0; MAX_CIPHERTEXT + 1], ..envelope_for(&BOB, 1) };
    c.deposit("big", &BOB, NOW, true, || Some(big));
    c.on_drop(&drop_for(&BOB, None), NOW, |_| true, |_, _| panic!());
    assert!(c.take_dirty());
    c.wipe();
    assert!(c.take_dirty(), "the cleared record is saved");
    assert!(c.published(held, true, NOW).is_empty());
    assert_eq!(c.snapshot(), Snapshot::default());
    let mut sealed = false;
    c.deposit("big", &BOB, NOW, true, || {
        sealed = true;
        None
    });
    assert!(sealed, "the oversize refusal is forgotten too");
}

#[test]
fn queued_drops_stay_put_while_the_switch_is_off() {
    let mut c = on();
    deposit(&mut c, "m1", &BOB, false);
    c.set_enabled(false);
    assert!(c.flush_pending(NOW, true).is_empty());
    c.set_enabled(true);
    assert_eq!(c.flush_pending(NOW, true).len(), 1);
}

#[test]
fn only_kind_1401_with_an_x_label_is_a_drop() {
    let mut c = on();
    c.refresh(NOW, true, Some(&[1; 32]), &[("bob".into(), BOB), ("three".into(), [3; 32])]);
    let content = base64::engine::general_purpose::STANDARD.encode(envelope_for(&BOB, 9).encode().unwrap());
    let tag = hexutil::encode(&recipient_tag(&BOB, epoch_day(NOW)));
    let event = |kind: u16, name: &str| {
        EventBuilder::new(Kind::Custom(kind), content.clone())
            .tags([Tag::custom(name, [tag.clone()])])
            .finalize(&Keys::generate())
            .unwrap()
    };
    c.on_drop(&event(1400, "x"), NOW, |_| panic!(), |_, _| panic!("another kind"));
    c.on_drop(&event(DROP_KIND, "y"), NOW, |_| panic!(), |_, _| panic!("another label"));
    // Bob's label on mail for a peer we also watch: still mislabeled.
    c.on_drop(&drop_for(&[3; 32], Some(BOB)), NOW, |_| panic!(), |_, _| panic!("mislabeled"));
    let mut handed = false;
    c.on_drop(
        &event(DROP_KIND, "x"),
        NOW,
        |_| panic!(),
        |_, _| {
            handed = true;
            true
        },
    );
    assert!(handed);
}

#[test]
fn the_switch_and_ios_limits() {
    let mut c = BridgeCourier::default();
    assert!(!c.is_enabled());
    c.set_enabled(true);
    assert!(c.is_enabled());
    assert_eq!((HELD_PUBLISH_COOLDOWN_MS, REFRESH_EVERY_MS), (1_800_000, 1_800_000));
    assert_eq!(MAX_DROP_ENVELOPE_BYTES, 20_480);
}
