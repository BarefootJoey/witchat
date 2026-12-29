use std::collections::HashMap;
use std::time::{Duration, Instant};
use witchat_protocol::{Announcement, PeerCapabilities, PeerId};

#[derive(Debug, Clone)]
pub struct Peer {
    pub id: PeerId,
    pub nickname: String,
    pub noise_public_key: Vec<u8>,
    pub signing_public_key: Vec<u8>,
    pub capabilities: Option<PeerCapabilities>,
    /// The rendezvous cell it bridges, sent with the bridge bit (iOS
    /// `bridgeGeohash`): lets a node with no location fix join the island's cell.
    pub bridge_geohash: Option<String>,
    pub last_seen: Instant,
    pub connected: bool,
    /// The last live announce was signed by its own signing key, derived to
    /// this peer id, and kept the first signing key we saw for it.
    pub verified: bool,
    /// The last live announce reached us at full TTL: a neighbor.
    pub direct: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AnnounceTrust {
    pub verified: bool,
    pub direct: bool,
}

#[derive(Default)]
pub struct PeerTable {
    peers: HashMap<String, Peer>,
}

impl PeerTable {
    /// A live announce. Only a verified one proves the sender is out there
    /// now (iOS upserts verified announces only); an unverified one is kept
    /// for its name but leaves reachability and expiry as they were.
    pub fn upsert_announce(&mut self, sender: PeerId, announcement: Announcement, trust: AnnounceTrust) -> Peer {
        let held = self.get(&sender).map(|p| (p.connected, p.last_seen));
        let (connected, last_seen) = match held {
            Some((connected, seen)) if !trust.verified => (connected, seen),
            _ => (trust.verified, Instant::now()),
        };
        let peer = Peer {
            id: sender.clone(),
            nickname: announcement.nickname,
            noise_public_key: announcement.noise_public_key,
            signing_public_key: announcement.signing_public_key,
            capabilities: announcement.capabilities,
            bridge_geohash: announcement.bridge_geohash,
            last_seen,
            connected,
            verified: trust.verified,
            direct: trust.direct,
        };
        self.peers.insert(sender.hex.clone(), peer.clone());
        peer
    }

    /// Record identity from a gossip-sync replayed announce (`is_rsr`). The
    /// replay proves the peer existed, not that it is reachable now, so a
    /// new entry starts disconnected and an existing one keeps its liveness.
    /// An unverified replay never rewrites a known peer.
    /// Returns true when this is a peer we had never seen.
    pub fn learn_announce(&mut self, sender: PeerId, announcement: Announcement, verified: bool) -> bool {
        match self.peers.get_mut(&sender.hex) {
            Some(peer) => {
                if verified {
                    peer.nickname = announcement.nickname;
                    peer.noise_public_key = announcement.noise_public_key;
                    peer.signing_public_key = announcement.signing_public_key;
                    peer.capabilities = announcement.capabilities;
                    peer.bridge_geohash = announcement.bridge_geohash;
                    peer.verified = true;
                }
                false
            }
            None => {
                self.peers.insert(
                    sender.hex.clone(),
                    Peer {
                        id: sender,
                        nickname: announcement.nickname,
                        noise_public_key: announcement.noise_public_key,
                        signing_public_key: announcement.signing_public_key,
                        capabilities: announcement.capabilities,
                        bridge_geohash: announcement.bridge_geohash,
                        last_seen: Instant::now(),
                        connected: false,
                        verified,
                        direct: false,
                    },
                );
                true
            }
        }
    }

    pub fn touch(&mut self, id: &PeerId) {
        if let Some(peer) = self.peers.get_mut(&id.hex) {
            peer.last_seen = Instant::now();
            peer.connected = true;
        }
    }

    /// It said it is leaving (a signed leave). Kept for its keys and name,
    /// but no longer reachable until it is heard again.
    pub fn mark_gone(&mut self, id: &PeerId) {
        if let Some(peer) = self.peers.get_mut(&id.hex) {
            peer.connected = false;
            peer.direct = false;
        }
    }

    /// Out of range (or back), for tests that need a peer gone.
    #[cfg(test)]
    pub(crate) fn set_connected(&mut self, id: &PeerId, connected: bool) {
        if let Some(peer) = self.peers.get_mut(&id.hex) {
            peer.connected = connected;
        }
    }

    pub fn get(&self, id: &PeerId) -> Option<&Peer> {
        self.peers.get(&id.hex)
    }

    /// Heard live over the mesh recently (not just replayed by sync).
    pub fn is_reachable(&self, id: &PeerId) -> bool {
        self.get(id).is_some_and(|p| p.connected)
    }

    pub fn list(&self) -> Vec<Peer> {
        let mut peers: Vec<_> = self.peers.values().cloned().collect();
        peers.sort_by(|a, b| a.nickname.cmp(&b.nickname));
        peers
    }

    pub fn expire(&mut self, max_age: Duration) -> Vec<PeerId> {
        let mut gone = Vec::new();
        self.peers.retain(|_, peer| {
            if peer.last_seen.elapsed() > max_age {
                gone.push(peer.id.clone());
                false
            } else {
                true
            }
        });
        gone
    }

    pub fn drain(&mut self) -> Vec<PeerId> {
        self.peers.drain().map(|(_, peer)| peer.id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> PeerTable {
        let mut peers = PeerTable::default();
        for (hex, nick) in [("0011223344556677", "Alice"), ("8899aabbccddeeff", "bob")] {
            let trust = AnnounceTrust { verified: true, direct: true };
            peers.upsert_announce(PeerId::from_hex(hex), Announcement::new(nick, vec![1; 32], vec![2; 32]), trust);
        }
        peers
    }

    #[test]
    fn drain_hands_back_every_peer_and_empties_the_table() {
        let mut peers = table();
        let mut ids: Vec<String> = peers.drain().into_iter().map(|p| p.hex).collect();
        ids.sort();
        assert_eq!(ids, ["0011223344556677", "8899aabbccddeeff"]);
        assert!(peers.list().is_empty());
    }
}
