//! Worker side of courier mail over the bridge (iOS `configureBridgeCourier`
//! and `MessageRouter.retryBridgeCourierDeposits`): on the "share internet
//! with the mesh" switch, a DM for someone out of reach is also parked on
//! the DM relays, drops for us and for verified neighbors are fetched, and
//! the policy in [`witchat_nostr::bridge_courier`] decides the rest.

use crate::drop_link::DropLink;
use crate::drop_record::DropRecordFile;
use crate::mesh_worker::{send, Delivery, UiEvent, Worker};
use crate::worker_gateway::GatewayIn;
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use witchat_core::router::Ingest;
use witchat_nostr::bridge_courier::{Action, BridgeCourier, Ticket, HELD_PUBLISH_COOLDOWN_MS};
use witchat_nostr::{Event, Mailbox};
use witchat_protocol::packet::now_millis;
use witchat_protocol::{Packet, PeerId};

/// iOS `startBridgeDepositSweep(interval:)`.
const SWEEP_EVERY_MS: u64 = 120_000;
const CARRIED_CAP: usize = 512;

pub(crate) struct CourierLink {
    policy: BridgeCourier,
    file: DropRecordFile,
    link: DropLink,
    /// Our DMs a relay holds as drops, so a missed ack does not show them
    /// as merely queued.
    carried: CarriedIds,
    last_sweep_ms: u64,
}

/// Bounded; the oldest id goes first.
#[derive(Default)]
struct CarriedIds {
    ids: HashSet<String>,
    order: VecDeque<String>,
}

impl CarriedIds {
    fn insert(&mut self, id: String) {
        if self.ids.insert(id.clone()) {
            self.order.push_back(id);
            if self.order.len() > CARRIED_CAP {
                if let Some(old) = self.order.pop_front() {
                    self.ids.remove(&old);
                }
            }
        }
    }

    fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    /// Acked: the order entry ages out on its own.
    fn remove(&mut self, id: &str) {
        self.ids.remove(id);
    }

    fn clear(&mut self) {
        self.ids.clear();
        self.order.clear();
    }
}

impl CourierLink {
    pub(crate) fn new(mailbox: Arc<Mailbox>, tx: UnboundedSender<GatewayIn>) -> Self {
        let file = DropRecordFile::open_default();
        let policy = BridgeCourier::restore(file.load(), now_millis());
        let link = DropLink::new(mailbox, tx);
        Self { policy, file, link, carried: CarriedIds::default(), last_sweep_ms: 0 }
    }
}

/// A waiting DM goes to the relays when nothing nearby can take it now and
/// it is not waiting on a Nostr gift wrap instead.
fn wants_drop(recipient_reachable: bool, holding_for_nostr: bool) -> bool {
    !recipient_reachable && !holding_for_nostr
}

impl Worker {
    /// One switch, as iOS: the bridge courier rides the bridge.
    pub(crate) fn set_courier(&mut self, on: bool) {
        self.courier.policy.set_enabled(on);
        self.courier_refresh();
    }

    /// Recompute the watched tags, then offer the mail we carry.
    pub(crate) fn courier_refresh(&mut self) {
        let (now, up) = (now_millis(), self.group_relay_up);
        let mine = self.router.identity.noise_public();
        let peers = self.router.bridge_watch_peers();
        let mut actions = self.courier.policy.refresh(now, up, Some(&mine), &peers);
        let held = self.router.courier.store.bridge_candidates(now, HELD_PUBLISH_COOLDOWN_MS);
        actions.extend(self.courier.policy.publish_held(held, now, up));
        self.apply_courier(actions);
    }

    /// Every 15 s: the periodic or trailing refresh, the deposit sweep,
    /// and the record when it changed.
    pub(crate) fn tick_courier(&mut self) {
        let now = now_millis();
        if self.courier.policy.take_refresh_due(now) {
            self.courier_refresh();
        }
        if self.courier.policy.is_enabled() && now.saturating_sub(self.courier.last_sweep_ms) >= SWEEP_EVERY_MS {
            self.courier.last_sweep_ms = now;
            self.sweep_drops();
        }
        if self.courier.policy.take_dirty() {
            self.courier.file.save(&self.courier.policy.snapshot());
        }
    }

    /// A verified peer announced: watch its drops soon.
    pub(crate) fn courier_announce(&mut self, peer: &PeerId) {
        let verified = self.router.peers.get(peer).is_some_and(|p| p.verified);
        if verified && self.courier.policy.verified_announce(now_millis()) {
            self.courier_refresh();
        }
    }

    /// Park a sealed copy of a waiting DM on the relays; once per message.
    pub(crate) fn bridge_drop(&mut self, peer: &PeerId, id: &str, text: &str) {
        let Some(key) = self.router.noise_key_for(peer) else { return };
        let (router, policy) = (&mut self.router, &mut self.courier.policy);
        let actions =
            policy.deposit(id, &key, now_millis(), self.group_relay_up, || router.seal_for_bridge(&key, id, text));
        self.apply_courier(actions);
    }

    /// iOS retries drops for kept DMs whose peer went out of reach after
    /// the send trusted the mesh; the policy drops repeats.
    fn sweep_drops(&mut self) {
        for (recipient, id, text) in self.outbox.entries() {
            let recipient = PeerId::from_hex(recipient);
            if wants_drop(self.router.peers.is_reachable(&recipient), self.outbox.holding_couriers(&id)) {
                self.bridge_drop(&recipient, &id, &text);
            }
        }
    }

    pub(crate) fn on_drop(&mut self, event: &Event) {
        let mut ingest = Ingest::default();
        let mut handed: Option<Packet> = None;
        // Only one of the two steps runs for a drop.
        let router = std::cell::RefCell::new(&mut self.router);
        self.courier.policy.on_drop(
            event,
            now_millis(),
            |env| router.borrow_mut().open_bridged(env, &mut ingest),
            |env, peer| {
                handed = router.borrow().deliver_bridged(env, &PeerId::from_hex(peer.to_string()));
                handed.is_some()
            },
        );
        if let Some(packet) = handed {
            tracing::info!("bridge courier: handed a fetched drop to its recipient nearby");
            self.out.send(&packet);
        }
        self.apply_ingest(ingest);
    }

    pub(crate) fn on_drop_published(&mut self, ticket: Ticket, accepted: bool) {
        let actions = self.courier.policy.published(ticket, accepted, now_millis());
        self.apply_courier(actions);
    }

    /// True while a courier or a relay drop holds this DM of ours.
    pub(crate) fn is_carried(&self, id: &str) -> bool {
        self.router.is_couriered(id) || self.courier.carried.contains(id)
    }

    pub(crate) fn courier_acked(&mut self, id: &str) {
        self.courier.carried.remove(id);
    }

    /// Panic wipe: off, the record gone, the subscription closed.
    pub(crate) fn reset_courier(&mut self) {
        self.courier.policy.wipe();
        self.courier.policy.take_dirty();
        self.courier.file.clear();
        self.courier.carried.clear();
        self.set_courier(false);
    }

    /// The DM relays were reconnected: the drop subscription moves along.
    pub(crate) fn relink_courier(&mut self) {
        self.courier.link.relink(self.nostr.mailbox());
    }

    fn apply_courier(&mut self, actions: Vec<Action>) {
        for action in actions {
            match action {
                Action::Publish { event, ticket } => self.courier.link.publish(*event, ticket),
                Action::Subscribe(tags) => self.courier.link.set(Some(tags)),
                Action::Unsubscribe => self.courier.link.set(None),
                Action::Carried { message_id, forward_secret } => {
                    if !self.outbox.holds(&message_id) {
                        continue;
                    }
                    tracing::info!(id = %message_id, "bridge courier: a relay holds our DM as a drop");
                    self.courier.carried.insert(message_id.clone());
                    send(&self.evt_tx, UiEvent::Receipt { message_id, state: Delivery::Couriered { forward_secret } });
                }
                Action::HeldPublished(ciphertext) => {
                    self.router.courier.store.mark_bridge_published(&ciphertext, now_millis());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unreachable_dm_not_waiting_on_nostr_is_dropped() {
        assert!(wants_drop(false, false));
        assert!(!wants_drop(true, false));
        assert!(!wants_drop(false, true));
    }

    #[test]
    fn the_carried_set_keeps_the_newest() {
        let mut carried = CarriedIds::default();
        for i in 0..=CARRIED_CAP {
            carried.insert(format!("m{i}"));
        }
        carried.insert("m5".into());
        assert_eq!((carried.ids.len(), carried.order.len()), (CARRIED_CAP, CARRIED_CAP));
        assert!(!carried.contains("m0") && carried.contains("m1"));
        carried.remove("m1");
        assert!(!carried.contains("m1"));
    }
}
