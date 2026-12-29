//! How a private message to each peer would travel right now, as iOS
//! `resolveAvailability`: a live Bluetooth link, the mesh through others,
//! Nostr relays, or nothing yet. The worker decides; the window only draws.

use crate::mesh_worker::Worker;
use crate::ui_event::UiEvent;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// A Bluetooth link to them is up now (iOS `bluetoothConnected`).
    Bluetooth,
    /// Heard over the mesh lately, through another device (iOS `meshReachable`).
    Mesh,
    /// Their Nostr key is known and a relay is connected (iOS `nostrAvailable`).
    Nostr,
    /// Their Nostr key is known, but no relay is connected (iOS `nostrQueued`).
    NostrWaiting,
    Offline,
}

/// iOS order: a direct link beats the mesh, the mesh beats Nostr.
pub fn reach(linked: bool, heard: bool, has_npub: bool, relay_up: bool) -> Reach {
    match (linked, heard, has_npub, relay_up) {
        (true, ..) => Reach::Bluetooth,
        (false, true, ..) => Reach::Mesh,
        (false, false, true, true) => Reach::Nostr,
        (false, false, true, false) => Reach::NostrWaiting,
        _ => Reach::Offline,
    }
}

impl Worker {
    /// Tell the window each peer's route when any changed.
    pub(crate) async fn push_reach(&mut self) {
        let relay_up = self.nostr.relay_up().await;
        let linked: HashSet<String> = self.out.links().snapshot().into_values().collect();
        // By peer id only: `NostrLink::contact` also matches nicknames.
        let npub: HashSet<String> = self.nostr.contact_peer_ids().collect();
        let mut routes = BTreeMap::new();
        for peer in self.router.peers.list() {
            let hex = peer.id.hex;
            let route = reach(linked.contains(&hex), peer.connected, npub.contains(&hex), relay_up);
            routes.insert(hex, route);
        }
        for id in npub {
            routes.entry(id).or_insert(if relay_up { Reach::Nostr } else { Reach::NostrWaiting });
        }
        if routes != self.reach_sent {
            self.reach_sent = routes.clone();
            crate::mesh_worker::send(&self.evt_tx, UiEvent::Reach(routes));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_beats_the_mesh_and_the_mesh_beats_nostr() {
        for heard in [false, true] {
            for npub in [false, true] {
                for up in [false, true] {
                    assert_eq!(reach(true, heard, npub, up), Reach::Bluetooth);
                    assert_eq!(reach(false, true, npub, up), Reach::Mesh);
                }
            }
        }
        assert_eq!(reach(false, false, true, true), Reach::Nostr);
        assert_eq!(reach(false, false, true, false), Reach::NostrWaiting);
        assert_eq!(reach(false, false, false, true), Reach::Offline);
        assert_eq!(reach(false, false, false, false), Reach::Offline);
    }
}
