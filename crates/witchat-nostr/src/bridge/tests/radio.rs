//! Radio-side paths: rebroadcasts heard over the mesh, deposits, and the
//! loop and budget rules they share with the relay side.

use super::*;

// Radio ingress

#[test]
fn a_rebroadcast_shows_for_a_mesh_only_receiver_without_the_switch() {
    let mut fx = Fx::off();
    let event = remote("carried");
    assert_eq!(shown(&fx.carrier(&event, CarrierDirection::FromBridge, false)).len(), 1);
    assert_eq!(fx.people(), 1);
    assert!(fx.carrier(&event, CarrierDirection::FromBridge, false).is_empty(), "once across mesh paths");
    let ours = remote_with(&crate::geo::derive_geo_keys(&SEED, &format!("bridge|{CELL}")), CELL, "mine", MESH_TS);
    assert!(fx.carrier(&ours, CarrierDirection::FromBridge, false).is_empty(), "our own comes back");
}

#[test]
fn a_mesh_carried_event_is_never_rebroadcast() {
    let mut fx = Fx::on();
    let event = remote("loop rule one");
    fx.carrier(&event, CarrierDirection::FromBridge, false);
    assert!(shown(&fx.rendezvous(&event)).is_empty());
    assert!(broadcasts(&fx.drain()).is_empty());
}

#[test]
fn a_wrong_direction_or_tampered_carrier_is_dropped() {
    let mut fx = Fx::on();
    assert!(fx.carrier(&remote("a"), CarrierDirection::FromBridge, true).is_empty(), "directed FromBridge");
    assert!(fx.carrier(&remote("b"), CarrierDirection::ToBridge, false).is_empty(), "broadcast ToBridge");
    assert!(fx.carrier(&remote("c"), CarrierDirection::FromGateway, false).is_empty(), "the gateway's");
    assert!(fx.carrier(&tampered(&remote("d")), CarrierDirection::FromBridge, false).is_empty());
    let ctx = fx.ctx();
    assert!(fx.b.on_carrier(b"junk", "aabbccdd00112233", false, ctx).is_empty());
}

// Deposits

#[test]
fn a_deposit_is_published_with_relays_up_and_never_shown() {
    let mut fx = Fx::on();
    let event = remote("deposit");
    let actions = fx.carrier(&event, CarrierDirection::ToBridge, true);
    assert_eq!(published(&actions).iter().map(|(e, c)| (e.id, c.as_str())).collect::<Vec<_>>(), [(event.id, CELL)]);
    assert!(shown(&actions).is_empty());
    assert!(fx.carrier(&event, CarrierDirection::ToBridge, true).is_empty(), "published once");
}

#[test]
fn a_deposit_waits_for_a_relay_and_needs_the_switch() {
    let mut fx = Fx::on();
    fx.relays = false;
    let event = remote("queued");
    assert!(fx.carrier(&event, CarrierDirection::ToBridge, true).is_empty());
    assert_eq!(fx.b.engine().queued_uplinks().len(), 1);
    assert!(fx.b.flush_queued_uplinks(fx.ctx()).is_empty(), "still down");
    fx.relays = true;
    assert_eq!(published(&fx.b.flush_queued_uplinks(fx.ctx()))[0].0.id, event.id);
    assert!(fx.b.engine().queued_uplinks().is_empty());

    let mut off = Fx::off();
    assert!(off.carrier(&remote("x"), CarrierDirection::ToBridge, true).is_empty());
    assert!(off.b.engine().queued_uplinks().is_empty());
    assert!(off.b.flush_queued_uplinks(off.ctx()).is_empty());
}

#[test]
fn deposits_are_rate_limited_per_depositor_and_must_verify() {
    let mut fx = Fx::on();
    let mut count = 0;
    for i in 0..14 {
        count += published(&fx.carrier(&remote(&format!("d{i}")), CarrierDirection::ToBridge, true)).len();
    }
    assert_eq!(count, 10);
    let mut fx = Fx::on();
    assert!(fx.carrier(&tampered(&remote("bad")), CarrierDirection::ToBridge, true).is_empty());
}

#[test]
fn a_deposit_is_never_rebroadcast_back() {
    let mut fx = Fx::on();
    let event = remote("loop rule two");
    fx.carrier(&event, CarrierDirection::ToBridge, true);
    assert!(fx.rendezvous(&event).is_empty());
    assert!(broadcasts(&fx.drain()).is_empty());
}

#[test]
fn the_rendezvous_filter_asks_for_chat_and_presence_on_the_ring() {
    let cells = crate::notes::feed_cells(CELL);
    let json = serde_json::to_value(filter(&cells, 1_000)).unwrap();
    assert_eq!(json["kinds"], serde_json::json!([20000, 20001]));
    assert_eq!(json["#r"].as_array().unwrap().len(), 9);
    assert_eq!((json["since"].as_u64(), json["limit"].as_u64()), (Some(1_000), Some(200)));
}

// Found by the mutation check

#[test]
fn switching_off_again_keeps_people_heard_over_the_radio() {
    let mut fx = Fx::off();
    fx.carrier(&remote("passive"), CarrierDirection::FromBridge, false);
    assert!(fx.b.set_enabled(false, fx.ctx()).is_empty());
    assert_eq!(fx.people(), 1, "the app sends the switch at startup, off or not");
}

#[test]
fn relay_duplicates_do_not_use_up_a_signers_budget() {
    let mut fx = Fx::on();
    let keys = Keys::generate();
    let mut count = 0;
    for i in 0..70u64 {
        let event = remote_with(&keys, CELL, &format!("dup {i}"), MESH_TS + i);
        count += shown(&fx.rendezvous(&event)).len();
        assert!(fx.rendezvous(&event).is_empty());
    }
    assert_eq!(count, 70);
}

#[test]
fn our_own_line_deposited_back_is_not_published_again() {
    let mut fx = Fx::on();
    let ours = published(&fx.b.outgoing("mine", MESH_SENDER, MESH_TS, "t", &[], fx.ctx())).pop().unwrap().0;
    assert!(fx.carrier(&ours, CarrierDirection::ToBridge, true).is_empty());
}

#[test]
fn a_rebroadcast_of_a_line_the_radio_brought_is_not_shown() {
    let mut fx = Fx::off();
    fx.b.on_radio(&radio_id("heard"));
    assert!(fx.carrier(&remote("heard"), CarrierDirection::FromBridge, false).is_empty());
}

#[test]
fn a_carrier_for_another_cell_or_a_blank_line_is_refused() {
    let mut fx = Fx::off();
    let neighbor = crate::notes::feed_cells(CELL)[1].clone();
    let elsewhere = remote_with(&Keys::generate(), &neighbor, "tagged next door", MESH_TS);
    assert!(fx.carrier(&elsewhere, CarrierDirection::FromBridge, false).is_empty(), "carrier says CELL");
    let mut on = Fx::on();
    assert!(on.rendezvous(&remote(" \n ")).is_empty());
}

#[test]
fn accepted_events_are_capped_at_six_hundred_a_minute() {
    let mut fx = Fx::on();
    let mut count = 0;
    for i in 0..610 {
        count += shown(&fx.rendezvous(&remote(&format!("crowd {i}")))).len();
    }
    assert_eq!(count, 600);
}

#[test]
fn one_holdoff_timer_covers_a_burst() {
    let mut fx = Fx::on();
    let first = fx.rendezvous(&remote("one"));
    let second = fx.rendezvous(&remote("two"));
    assert!(first.iter().any(|a| matches!(a, Action::DrainAfter(_))));
    assert!(!second.iter().any(|a| matches!(a, Action::DrainAfter(_))), "already armed");
    assert_eq!(broadcasts(&fx.drain()).len(), 2);
}

#[test]
fn the_signature_budget_and_signer_cap_hold_on_the_radio_paths() {
    let mut fx = Fx::on();
    let junk = tampered(&remote("junk"));
    for _ in 0..720 {
        assert!(fx.carrier(&junk, CarrierDirection::FromBridge, false).is_empty());
    }
    assert!(fx.carrier(&remote("dep"), CarrierDirection::ToBridge, true).is_empty(), "deposit: budget spent");
    assert!(fx.carrier(&remote("mesh"), CarrierDirection::FromBridge, false).is_empty(), "rebroadcast: budget spent");

    let mut fx = Fx::off();
    let keys = Keys::generate();
    let mut count = 0;
    for i in 0..125u64 {
        let event = remote_with(&keys, CELL, &format!("loud {i}"), MESH_TS + i);
        count += shown(&fx.carrier(&event, CarrierDirection::FromBridge, false)).len();
    }
    assert_eq!(count, 120);
}
