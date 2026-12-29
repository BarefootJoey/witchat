//! Freshness and hop limits of the mesh map, and the router's diagnostics
//! surface with an injected past.

use super::*;
use witchat_crypto::Identity;

fn id(n: u8) -> RoutingId {
    [n; 8]
}

fn edge(a: &str, b: &str) -> Edge {
    Edge { a: a.into(), b: b.into(), confirmed: true, claimed_by: None }
}

#[test]
fn links_go_stale_exactly_at_the_freshness_threshold() {
    let mut diag = MeshDiag::default();
    let now = Instant::now();
    diag.learn(id(1), &[id(2)], true, now);
    let edge_of_fresh = now + TOPOLOGY_FRESH - Duration::from_nanos(1);
    assert!(diag.is_direct(&id(1), edge_of_fresh) && diag.fresh_claims(&id(1), edge_of_fresh).is_some());
    let stale = now + TOPOLOGY_FRESH;
    assert!(!diag.is_direct(&id(1), stale));
    assert!(diag.fresh_claims(&id(1), stale).is_none());
}

#[test]
fn a_trace_spans_at_most_ten_intermediate_hops() {
    let mut diag = MeshDiag::default();
    let now = Instant::now();
    diag.learn(id(1), &[id(2)], true, now);
    for n in 2..=12u8 {
        diag.learn(id(n), &[id(n - 1), id(n + 1)], false, now);
    }
    let ten: Vec<RoutingId> = (1..=10).map(id).collect();
    assert_eq!(diag.path(id(11), now), Some(ten));
    assert_eq!(diag.path(id(12), now), None, "eleven hops in between is too far");
}

#[test]
fn neighbors_count_whichever_end_we_are() {
    let topology = Topology { me: "00".into(), edges: vec![edge("00", "11"), edge("00", "22"), edge("11", "22")] };
    assert_eq!(topology.neighbor_count(), 2);
    let topology = Topology { me: "55".into(), edges: vec![edge("11", "55"), edge("55", "77")] };
    assert_eq!(topology.neighbor_count(), 2);
}

#[test]
fn the_router_traces_through_learned_links() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let now = Instant::now();
    alice.diag.learn(id(0x11), &[id(0x22)], true, now);
    alice.diag.learn(id(0x22), &[id(0x11)], false, now);
    let bob = PeerId::from_routing_bytes(&id(0x11)).unwrap();
    let carol = PeerId::from_routing_bytes(&id(0x22)).unwrap();
    assert_eq!(alice.trace(&bob), Some(vec![]));
    assert_eq!(alice.trace(&carol).map(|p| p.into_iter().map(|p| p.hex).collect::<Vec<_>>()), Some(vec![bob.hex]));
    assert_eq!(alice.trace(&PeerId::from_routing_bytes(&id(0x33)).unwrap()), None);
}

#[test]
fn a_one_sided_claim_by_a_neighbor_is_unconfirmed() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    alice.diag.learn(id(0x11), &[id(0x22)], true, Instant::now());
    let map = alice.topology();
    let far = map.edges.iter().find(|e| e.b == "2222222222222222").expect("the claimed link");
    assert!(!far.confirmed);
    assert_eq!(far.claimed_by.as_deref(), Some("1111111111111111"));
}

#[test]
fn an_unanswered_ping_times_out_once() {
    let mut alice = MeshRouter::new(Identity::generate("alice"));
    let bob = PeerId::from_routing_bytes(&id(0x11)).unwrap();
    assert!(alice.build_ping(&bob).is_some());
    assert!(alice.expire_pings().is_empty(), "still within the timeout");
    let sent = Instant::now().checked_sub(PING_TIMEOUT).expect("the clock is past ten seconds");
    alice.diag.pending.values_mut().for_each(|(_, at)| *at = sent);
    let timed_out = alice.expire_pings();
    assert!(matches!(&timed_out[..], [MeshEvent::PingTimeout(p)] if p.hex == bob.hex));
    assert!(alice.expire_pings().is_empty());
}
