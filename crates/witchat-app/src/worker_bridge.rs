//! Worker side of the mesh bridge (iOS `ChatViewModelBootstrapper.configureBridge`):
//! the "share internet with the mesh" switch also bridges, our `#mesh` lines
//! get a rendezvous copy, rendezvous lines from other islands show in
//! `#mesh`, and the policy in [`witchat_nostr::bridge`] decides the rest.

use crate::mesh_worker::{send, UiEvent, Worker};
use crate::worker_gateway::GatewayIn;
use rand::Rng;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use witchat_core::ChatLine;
use witchat_nostr::bridge::{mesh_message_id, Action, Bridge, BridgedMessage, Context, CELL_PRECISION};
use witchat_nostr::Event;
use witchat_protocol::packet::now_millis;
use witchat_protocol::PeerId;

/// Marks a `#mesh` line that came across a bridge (iOS draws a globe).
pub(crate) const BRIDGED_MARK: &str = " ↔";

/// The bridge's state in the worker.
pub(crate) struct BridgeLink {
    pub(crate) policy: Bridge,
    /// Our neighborhood from the last location fix.
    location: Option<String>,
    /// Back into the worker loop, for the drain timer.
    tx: UnboundedSender<GatewayIn>,
}

impl BridgeLink {
    pub(crate) fn new(tx: UnboundedSender<GatewayIn>, seed: [u8; 32]) -> Self {
        Self { policy: Bridge::new(seed), location: None, tx }
    }
}

impl Worker {
    /// Run `f` on the bridge with what the worker knows right now.
    fn with_bridge(&mut self, f: impl FnOnce(&mut Bridge, Context) -> Vec<Action>) {
        let advertised = self.router.advertised_bridge_cell();
        let ctx = Context {
            now_ms: now_millis(),
            relays_up: self.group_relay_up,
            location: self.bridge.location.as_deref(),
            advertised: advertised.as_deref(),
        };
        let actions = f(&mut self.bridge.policy, ctx);
        self.apply_bridge(actions);
    }

    /// One switch, as iOS: sharing internet also bridges.
    pub(crate) fn set_bridge(&mut self, on: bool) {
        self.with_bridge(|b, ctx| b.set_enabled(on, ctx));
        self.set_courier(on);
    }

    /// The located cells changed; the bridge takes the neighborhood.
    pub(crate) fn set_bridge_location(&mut self, cells: &[String]) {
        self.bridge.location = neighborhood(cells);
        self.with_bridge(Bridge::refresh);
    }

    /// Every 15 s with the switch on: follow the cell, heartbeat, and
    /// publish deposits held while relays were down.
    pub(crate) fn tick_bridge(&mut self) {
        self.with_bridge(|b, ctx| {
            let mut actions = b.tick(ctx);
            actions.extend(b.flush_queued_uplinks(ctx));
            actions
        });
    }

    pub(crate) fn on_bridge_carrier(&mut self, from: &PeerId, payload: &[u8], directed: bool) {
        self.with_bridge(|b, ctx| b.on_carrier(payload, &from.hex, directed, ctx));
    }

    pub(crate) fn on_bridge_event(&mut self, event: &Event) {
        // A holdoff, so bridges on one island hear each other and send once.
        let jitter = Duration::from_millis(rand::thread_rng().gen_range(200..=1500));
        self.with_bridge(|b, ctx| b.on_rendezvous(event, jitter, ctx));
    }

    pub(crate) fn bridge_drain(&mut self) {
        self.with_bridge(Bridge::drain_timer_fired);
    }

    /// Our `#mesh` line went out on the radio: its bridged copy follows.
    pub(crate) fn bridge_outgoing(&mut self, content: &str, timestamp_ms: u64) {
        let me = self.router.local_peer_id().hex;
        let nickname = self.router.identity.nickname.clone();
        let bridges: Vec<String> = self.router.reachable_bridges().into_iter().map(|p| p.hex).collect();
        self.with_bridge(|b, ctx| b.outgoing(content, &me, timestamp_ms, &nickname, &bridges, ctx));
    }

    /// A signed `#mesh` line from the radio: it replaces a bridged copy.
    pub(crate) fn bridge_radio(&mut self, line: &ChatLine) {
        if let Some(id) = radio_id_of(line) {
            self.with_bridge(|b, _| b.on_radio(&id));
        }
    }

    /// `/nearby`: keep our lines on the radio, or bridge them again.
    pub(crate) fn toggle_nearby_only(&mut self) {
        let policy = &mut self.bridge.policy;
        policy.nearby_only = !policy.nearby_only;
        let text = nearby_notice(policy.nearby_only, policy.is_enabled());
        send(&self.evt_tx, UiEvent::Status(text.into()));
    }

    /// Panic wipe: off, everything forgotten, the rendezvous closed. Call
    /// again once the new identity's location link is in, for its seed.
    pub(crate) fn reset_bridge(&mut self) {
        self.bridge.policy.reset(self.geo.seed());
        self.bridge.location = None;
        self.router.set_bridge(None);
        self.geo.set_rendezvous(None);
    }

    fn apply_bridge(&mut self, actions: Vec<Action>) {
        for action in actions {
            match action {
                Action::Publish { event, cell } => self.geo.publish_bridge(&cell, *event),
                Action::Deposit { peer, payload } => {
                    if let Some(packet) = self.router.build_carrier_uplink(&PeerId::from_hex(peer), payload) {
                        self.out.send(&packet);
                    }
                }
                Action::Broadcast(payload) => {
                    if let Some(packet) = self.router.build_carrier_broadcast(payload) {
                        self.out.send(&packet);
                    }
                }
                Action::Show(message) => send(&self.evt_tx, UiEvent::Line(bridged_line(message))),
                Action::Unshow(id) => send(&self.evt_tx, UiEvent::Unshow(id)),
                Action::Subscribe(cells) => self.geo.set_rendezvous(Some(cells)),
                Action::Unsubscribe => self.geo.set_rendezvous(None),
                Action::Advertise(cell) => {
                    if self.router.bridge_cell() != cell.as_deref() {
                        self.router.set_bridge(cell);
                        self.send_announce();
                    }
                }
                Action::DrainAfter(wait) => {
                    let tx = self.bridge.tx.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(wait).await;
                        let _ = tx.send(GatewayIn::BridgeDrain);
                    });
                }
            }
        }
    }
}

/// The located cell the bridge meets in: the first fine enough to give a
/// neighborhood (the policy trims it to 6 characters).
fn neighborhood(cells: &[String]) -> Option<String> {
    cells.iter().find(|c| c.len() >= CELL_PRECISION).cloned()
}

/// The id a bridge stamps on this radio line; none for a private one.
fn radio_id_of(line: &ChatLine) -> Option<String> {
    let peer = line.peer_id.as_ref().filter(|_| !line.is_private)?;
    Some(mesh_message_id(&peer.hex, line.timestamp_ms, &line.content))
}

/// A `#mesh` row for a bridged line, keyed by its event id so the radio copy
/// can replace it.
fn bridged_line(message: BridgedMessage) -> ChatLine {
    ChatLine {
        id: message.id,
        from: format!("{}{BRIDGED_MARK}", message.sender),
        peer_id: None,
        content: message.content,
        timestamp_ms: message.created_at.saturating_mul(1000),
        is_self: false,
        is_private: false,
    }
}

fn nearby_notice(nearby_only: bool, bridging: bool) -> &'static str {
    match (nearby_only, bridging) {
        (true, _) => "nearby only: your #mesh lines stay in radio range",
        (false, true) => "bridged: your #mesh lines also reach people across the bridge",
        (false, false) => "bridged once you share internet with the mesh",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bridge_meets_in_the_first_neighborhood_fine_cell() {
        let cells = ["u4".to_string(), "u4pru".into(), "u4pruyd".into(), "u4pruy".into()];
        assert_eq!(neighborhood(&cells).as_deref(), Some("u4pruyd"));
        assert_eq!(neighborhood(&cells[..2]), None, "too coarse");
        assert_eq!(neighborhood(&[]), None);
        let exact = ["u4pruy".to_string(), "u4pruyd".into()];
        assert_eq!(neighborhood(&exact).as_deref(), Some("u4pruy"), "six is fine enough");
    }

    #[test]
    fn only_a_public_radio_line_gets_a_bridge_id() {
        let peer = PeerId::from_hex("a1b2c3d4e5f60718");
        let mut line = bridged_line(BridgedMessage {
            id: String::new(),
            radio_hint: None,
            sender: "alice".into(),
            nickname: None,
            pubkey: String::new(),
            content: "hello mesh".into(),
            created_at: 1_750_000_000,
        });
        line.peer_id = Some(peer.clone());
        let want = mesh_message_id(&peer.hex, line.timestamp_ms, "hello mesh");
        assert_eq!(radio_id_of(&line), Some(want));
        line.is_private = true;
        assert_eq!(radio_id_of(&line), None, "a DM never meets a bridged row");
        line.is_private = false;
        line.peer_id = None;
        assert_eq!(radio_id_of(&line), None);
    }

    #[test]
    fn a_bridged_row_is_keyed_by_event_marked_and_in_mesh() {
        let line = bridged_line(BridgedMessage {
            id: "ab".repeat(32),
            radio_hint: None,
            sender: "remote#beef".into(),
            nickname: Some("remote".into()),
            pubkey: "00".repeat(32),
            content: "hi".into(),
            created_at: 1_750_000_000,
        });
        assert_eq!(line.id, "ab".repeat(32));
        assert_eq!(line.from, "remote#beef ↔");
        assert_eq!(line.timestamp_ms, 1_750_000_000_000);
        assert!(line.peer_id.is_none() && !line.is_private && !line.is_self);
        assert!(matches!(crate::inbox::Conversation::of(&line), crate::inbox::Conversation::Mesh));
    }

    #[test]
    fn nearby_only_says_where_lines_go() {
        assert!(nearby_notice(true, true).starts_with("nearby only"));
        assert!(nearby_notice(true, false).starts_with("nearby only"));
        assert!(nearby_notice(false, true).starts_with("bridged:"));
        assert!(nearby_notice(false, false).contains("share internet"));
    }
}
