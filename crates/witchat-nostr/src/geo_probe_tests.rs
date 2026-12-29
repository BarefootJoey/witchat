//! One relay probed end to end on a local relay, a relay that is not
//! there, and a whole cell behind a proxy that is not there.

use super::*;
use crate::live_relay::{mock, send_all};
use tokio::sync::mpsc;

const CELL: &str = "u4pru";

async fn lines(mut rx: mpsc::UnboundedReceiver<ProbeLine>) -> Vec<ProbeLine> {
    let mut all = Vec::new();
    while let Some(line) = rx.recv().await {
        all.push(line);
    }
    all
}

#[tokio::test]
async fn a_live_relay_connects_takes_our_heartbeat_and_shows_who_it_fans_out() {
    let (_relay, url) = mock().await;
    let me = Keys::generate();
    let other = Keys::generate();
    let (tx, rx) = mpsc::unbounded_channel();
    let probing = tokio::spawn(probe_relay(
        url.to_string(),
        CELL.into(),
        me.clone(),
        Transport::Direct,
        true,
        Duration::from_millis(800),
        tx,
    ));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let theirs =
        EventBuilder::new(Kind::Custom(PRESENCE_KIND), "").tags([Tag::custom("g", [CELL])]).finalize(&other).unwrap();
    send_all(std::slice::from_ref(&url), &[&theirs]).await;
    probing.await.unwrap();

    let all = lines(rx).await;
    assert!(matches!(&all[0], ProbeLine::Connected { result: Ok(()), .. }), "{all:?}");
    assert!(matches!(&all[1], ProbeLine::Heartbeat { result: Ok(()), .. }), "{all:?}");
    let seen: Vec<(String, bool)> = all[2..]
        .iter()
        .map(|l| match l {
            ProbeLine::Seen { message, mine, .. } => (message.pubkey.clone(), *mine),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(seen, [(me.public_key().to_hex(), true), (other.public_key().to_hex(), false)]);
}

#[tokio::test]
async fn a_relay_that_is_not_there_is_one_failed_line() {
    let (tx, rx) = mpsc::unbounded_channel();
    probe_relay("ws://127.0.0.1:9".into(), CELL.into(), Keys::generate(), Transport::Direct, true, Duration::ZERO, tx)
        .await;
    let all = lines(rx).await;
    assert!(matches!(all.as_slice(), [ProbeLine::Connected { result: Err(_), .. }]), "{all:?}");
}

#[tokio::test]
async fn a_cell_probe_reports_every_relay() {
    let (tx, rx) = mpsc::unbounded_channel();
    let dead_proxy = Transport::Tor("127.0.0.1:9".parse().unwrap());
    probe(CELL, Keys::generate(), dead_proxy, false, Duration::ZERO, tx).await;
    let mut relays: Vec<String> = lines(rx)
        .await
        .into_iter()
        .map(|l| match l {
            ProbeLine::Connected { relay, result: Err(_) } => relay,
            other => panic!("{other:?}"),
        })
        .collect();
    relays.sort();
    let mut want = ios_relays_for(CELL);
    want.sort();
    assert_eq!(relays, want);
}
