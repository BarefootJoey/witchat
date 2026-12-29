//! Worker side of gateway mode (iOS `ChatViewModelBootstrapper.configureGateway`):
//! carriers from the router and events from joined cells go through the
//! policy in [`witchat_nostr::gateway`], and its actions come back out here.

use crate::mesh_worker::{send, UiEvent, Worker};
use std::collections::HashSet;
use tokio::sync::mpsc::UnboundedSender;
use witchat_nostr::gateway::{is_chat, Action};
use witchat_nostr::Event;
use witchat_protocol::packet::now_millis;
use witchat_protocol::PeerId;

/// Work for the gateway that arrives outside the router.
#[derive(Debug)]
pub(crate) enum GatewayIn {
    /// An event a joined cell's relays delivered: a downlink candidate.
    Relay { cell: String, event: Box<Event> },
    /// Our own post that no relay took: hand it to a gateway peer.
    Unsent { cell: String, event: Box<Event>, error: String },
    /// The downlink drain timer fired.
    Drain,
    /// An event the bridge's rendezvous subscription delivered.
    BridgeEvent(Box<Event>),
    /// The bridge's rebroadcast timer fired.
    BridgeDrain,
    /// A courier drop the DM relays delivered.
    Drop(Box<Event>),
    /// The DM relays' answer for one of our drops.
    DropPublished { ticket: witchat_nostr::bridge_courier::Ticket, accepted: bool },
}

/// The gateway's state in the worker.
pub(crate) struct GatewayLink {
    pub(crate) policy: witchat_nostr::gateway::Gateway,
    /// Back into the worker loop, for the drain timer.
    tx: UnboundedSender<GatewayIn>,
    /// Cells told "sent via mesh gateway" this run, as iOS says it once.
    told: HashSet<String>,
}

impl GatewayLink {
    pub(crate) fn new(tx: UnboundedSender<GatewayIn>) -> Self {
        Self { policy: Default::default(), tx, told: HashSet::new() }
    }
}

impl Worker {
    /// The "share internet with the mesh" switch: the gateway bit follows it,
    /// and peers hear it in a fresh announce. The bridge rides the same
    /// switch, as iOS.
    pub(crate) fn set_gateway(&mut self, on: bool) {
        let changed = self.gateway.policy.set_enabled(on);
        self.router.set_gateway(on);
        if changed {
            tracing::info!(on, "gateway: sharing internet with the mesh");
            self.send_announce();
        }
        self.set_bridge(on);
    }

    /// Panic wipe: off, queues and loop caches gone, the bridge too.
    pub(crate) fn reset_gateway(&mut self) {
        self.gateway.policy.reset();
        self.gateway.told.clear();
        self.router.set_gateway(false);
        self.reset_bridge();
        self.reset_courier();
    }

    /// Each policy takes its own directions and ignores the other's.
    pub(crate) fn on_carrier(&mut self, from: &PeerId, payload: &[u8], directed: bool) {
        let actions = self.gateway.policy.on_carrier(payload, &from.hex, directed, self.group_relay_up, now_millis());
        self.apply_gateway(actions);
        self.on_bridge_carrier(from, payload, directed);
    }

    pub(crate) fn on_gateway_in(&mut self, input: GatewayIn) {
        let actions = match input {
            GatewayIn::Relay { cell, event } => self.gateway.policy.rebroadcast(&event, &cell, false, now_millis()),
            GatewayIn::Drain => self.gateway.policy.drain_timer_fired(now_millis()),
            GatewayIn::Unsent { cell, event, error } => {
                self.uplink(&cell, &event, error);
                return;
            }
            GatewayIn::BridgeEvent(event) => return self.on_bridge_event(&event),
            GatewayIn::BridgeDrain => return self.bridge_drain(),
            GatewayIn::Drop(event) => return self.on_drop(&event),
            GatewayIn::DropPublished { ticket, accepted } => return self.on_drop_published(ticket, accepted),
        };
        self.apply_gateway(actions);
    }

    /// A relay came back: publish deposits held while it was down. The
    /// bridge also follows its cell and sends its heartbeat here.
    pub(crate) fn flush_gateway(&mut self) {
        let actions = self.gateway.policy.flush_queued_uplinks(self.group_relay_up);
        self.apply_gateway(actions);
        self.tick_bridge();
    }

    /// Our post found no relay: a gateway peer in range publishes it for us.
    fn uplink(&mut self, cell: &str, event: &Event, error: String) {
        let gateways: Vec<String> = self.router.reachable_gateways().into_iter().map(|p| p.hex).collect();
        let sent = self
            .gateway
            .policy
            .uplink(event, cell, false, &gateways)
            .and_then(|(to, payload)| {
                let packet = self.router.build_carrier_uplink(&PeerId::from_hex(to), payload)?;
                self.out.send(&packet);
                Some(())
            })
            .is_some();
        if let Some(event) = uplink_notice(sent, &mut self.gateway.told, cell, &error) {
            send(&self.evt_tx, event);
        }
    }

    fn apply_gateway(&mut self, actions: Vec<Action>) {
        for action in actions {
            match action {
                Action::Publish { event, geohash } => self.geo.publish_carried(&geohash, *event),
                Action::Broadcast(payload) => {
                    if let Some(packet) = self.router.build_carrier_broadcast(payload) {
                        self.out.send(&packet);
                    }
                }
                // Live chat shows only in a cell we joined (iOS: the one in
                // view). Carried notes and reactions wait for the notes tab.
                Action::Deliver { event, geohash } if is_chat(&event) => {
                    if let Some(msg) = self.geo.carried(&geohash, &event) {
                        self.on_geo(msg);
                    }
                }
                Action::Deliver { .. } => {}
                Action::DrainAfter(wait) => {
                    let tx = self.gateway.tx.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(wait).await;
                        let _ = tx.send(GatewayIn::Drain);
                    });
                }
            }
        }
    }
}

/// What the user hears after an unsent post: the relay error when no gateway
/// took it, else "sent via mesh gateway" once per cell, as iOS.
fn uplink_notice(sent: bool, told: &mut HashSet<String>, cell: &str, error: &str) -> Option<UiEvent> {
    if !sent {
        return Some(UiEvent::Error(format!("location post failed: {error}")));
    }
    told.insert(cell.to_string())
        .then(|| UiEvent::GeoNotice { geohash: cell.to_string(), text: "sent via mesh gateway".into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unsent_post_reports_the_error_or_the_gateway_once_per_cell() {
        let mut told = HashSet::new();
        let failed = uplink_notice(false, &mut told, "u4pruyd", "no relay");
        assert!(matches!(failed, Some(UiEvent::Error(e)) if e.contains("no relay")));
        assert!(told.is_empty(), "a failure is not remembered as told");
        let first = uplink_notice(true, &mut told, "u4pruyd", "no relay");
        assert!(matches!(first, Some(UiEvent::GeoNotice { geohash, .. }) if geohash == "u4pruyd"));
        assert!(uplink_notice(true, &mut told, "u4pruyd", "no relay").is_none(), "once");
        assert!(uplink_notice(true, &mut told, "u4pru", "no relay").is_some(), "per cell");
    }
}
