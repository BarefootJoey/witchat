use crate::events::MeshEvent;
use crate::peers::PeerTable;
use crate::private_chat::DmState;
use crate::session::SessionTable;
use std::collections::{HashSet, VecDeque};
use witchat_crypto::{sign_packet, Identity};
use witchat_protocol::fragment::{FragmentAssembler, FragmentEnvelope};
use witchat_protocol::{split_packet, Announcement, Fragment, MessageType, Packet, PeerId, DEFAULT_TTL};

const DEDUP_CAP: usize = 4096;
const RELAYED_FOR_CAP: usize = 4096;

/// BLE frames for `packet`, fragmented so each fits one write of
/// `link_limit` bytes when the link's MTU is known.
///
/// Only a directed plain file (the legacy `fileTransfer` fallback) keeps
/// Android's 256-piece ceiling; everything else, private media and public
/// files included, goes in link-sized pieces up to the receivers' 10,000, as
/// iOS `BLEService+OutboundTransport`. Forcing 256 made a 157 KB private file
/// and a 139 KB public photo go in pieces over the 524-byte link, and
/// Windows' long writes to the iPhone failed with "too many prepare writes"
/// (lab, 18 Dec 2026).
pub fn frames_for_link(packet: &Packet, link_limit: Option<usize>) -> Vec<Vec<u8>> {
    let len = packet.encode(false).map_or(0, |b| b.len());
    let legacy_directed_file = packet.type_id == MessageType::FileTransfer as u8 && packet.recipient_id.is_some();
    let max_pieces = if legacy_directed_file {
        witchat_protocol::fragment::MAX_FRAGMENTS
    } else {
        witchat_protocol::fragment::MAX_RECEIVED_FRAGMENTS
    };
    let chunk = witchat_protocol::fragment::chunk_for_link(link_limit, len, max_pieces);
    match split_packet(packet, Some(chunk)) {
        Some(parts) => parts.into_iter().filter_map(|p| p.encode(false)).collect(),
        None => packet.encode(false).into_iter().collect(),
    }
}

pub struct MeshRouter {
    pub identity: Identity,
    pub peers: PeerTable,
    pub sessions: SessionTable,
    pub(crate) assembler: FragmentAssembler,
    seen: HashSet<String>,
    seen_order: VecDeque<String>,
    pub(crate) gossip: crate::gossip::Gossip,
    /// Whom we asked for sync, to judge sync replies.
    pub(crate) sync_asks: crate::sync_asks::SyncAsks,
    pub(crate) stats: crate::stats::MeshStats,
    /// Senders we relayed for, only ever shown as a count.
    pub(crate) relayed_for: HashSet<String>,
    /// Debug switch: false stops passing other peers' packets on.
    pub relay_enabled: bool,
    /// Peers with a live link, for the relay TTL caps; the worker keeps it current.
    pub link_degree: usize,
    pub(crate) dm: DmState,
    pub(crate) diag: crate::mesh_diag::MeshDiag,
    pub courier: crate::courier::CourierState,
    pub prekeys: crate::prekeys::PrekeyState,
    pub(crate) board: crate::board::BoardStore,
    pub(crate) vouch: crate::vouch::VouchState,
    pub(crate) groups: crate::group::GroupState,
    pub(crate) carrier: crate::carrier::CarrierState,
}

impl MeshRouter {
    pub fn new(identity: Identity) -> Self {
        Self {
            identity,
            peers: PeerTable::default(),
            sessions: SessionTable::default(),
            assembler: FragmentAssembler::new(),
            seen: HashSet::new(),
            seen_order: VecDeque::new(),
            gossip: Default::default(),
            sync_asks: Default::default(),
            stats: Default::default(),
            relayed_for: HashSet::new(),
            relay_enabled: true,
            link_degree: 0,
            dm: DmState::default(),
            diag: Default::default(),
            courier: Default::default(),
            prekeys: Default::default(),
            board: Default::default(),
            vouch: Default::default(),
            groups: Default::default(),
            carrier: Default::default(),
        }
    }

    pub fn local_peer_id(&self) -> PeerId {
        self.identity.peer_id()
    }

    pub fn build_announce(&self) -> Option<Packet> {
        let mut announcement = Announcement::new(
            self.identity.nickname.clone(),
            self.identity.noise_public().to_vec(),
            self.identity.signing_public().to_vec(),
        );
        announcement.capabilities = Some(self.local_capabilities());
        announcement.bridge_geohash = self.carrier.bridge.clone();
        let neighbors = self.diag.neighbors(std::time::Instant::now());
        announcement.direct_neighbors = (!neighbors.is_empty()).then_some(neighbors);
        let payload = announcement.encode()?;
        let mut packet = Packet::new(MessageType::Announce as u8, self.identity.sender_id(), payload);
        packet.ttl = DEFAULT_TTL;
        sign_packet(&mut packet, self.identity.signing_key());
        Some(packet)
    }

    pub fn build_public_message(&self, content: &str) -> Option<Packet> {
        // Official iOS/Android put the UTF-8 body in the packet payload
        // (`BLEService.sendMessage` / `BluetoothMeshService`). The older
        // `BitchatMessage.toBinaryPayload()` envelope is not on the wire.
        let mut packet =
            Packet::new(MessageType::Message as u8, self.identity.sender_id(), content.as_bytes().to_vec());
        packet.ttl = DEFAULT_TTL;
        sign_packet(&mut packet, self.identity.signing_key());
        Some(packet)
    }

    pub fn outbound_frames(&self, packet: &Packet) -> Vec<Vec<u8>> {
        frames_for_link(packet, None)
    }

    pub fn ingest(&mut self, raw: &[u8]) -> Ingest {
        self.ingest_via(raw, None)
    }

    /// Ingest a frame that arrived over the link bound to `neighbor`. Only
    /// that neighbor is refreshed as live by the frame itself (iOS updates
    /// `lastSeen` for the peer it received from, not the claimed sender);
    /// the sender counts as live only through what proves it: a verified
    /// announce or a Noise payload that decrypts.
    pub fn ingest_via(&mut self, raw: &[u8], neighbor: Option<&PeerId>) -> Ingest {
        let Some(packet) = Packet::decode(raw) else {
            tracing::debug!(
                bytes = raw.len(),
                prefix = %hex_prefix(raw, 16),
                "drop: packet decode failed"
            );
            self.drop_packet("undecodable");
            return Ingest::default();
        };
        self.ingest_packet_via(packet, neighbor)
    }

    /// The peer at the other end of a link, when `raw` is its own signed
    /// announce at full TTL (iOS binds links the same way). Checked before
    /// dedup: a phone sends one announce down all its links, and every copy
    /// after the first is dropped as a duplicate.
    pub fn direct_announcer(&self, raw: &[u8]) -> Option<PeerId> {
        if raw.get(1) != Some(&(MessageType::Announce as u8)) {
            return None;
        }
        let packet = Packet::decode(raw)?;
        if packet.is_rsr || packet.ttl < DEFAULT_TTL {
            return None;
        }
        let sender = PeerId::from_routing_bytes(&packet.sender_id)?;
        let ann = Announcement::decode(&packet.payload)?;
        (sender.hex != self.identity.peer_id().hex && self.announce_trust(&sender, &packet, &ann).verified)
            .then_some(sender)
    }

    pub fn ingest_packet(&mut self, packet: Packet) -> Ingest {
        self.ingest_packet_via(packet, None)
    }

    fn ingest_packet_via(&mut self, packet: Packet, neighbor: Option<&PeerId>) -> Ingest {
        let mut out = Ingest::default();
        let type_name = MessageType::from_u8(packet.type_id).map(|t| t.as_str()).unwrap_or("unknown");
        tracing::debug!(
            ty = type_name,
            type_id = packet.type_id,
            ver = packet.version,
            sender = %hex_id(&packet.sender_id),
            recipient = %packet.recipient_id.map(|r| hex_id(&r)).unwrap_or_else(|| "-".into()),
            payload = packet.payload.len(),
            ttl = packet.ttl,
            "ingest packet"
        );
        if !self.sync_reply_accepted(&packet, neighbor) || !self.clock_accepted(&packet) {
            return out;
        }
        if !self.mark_seen(&packet, &mut out.duplicate) {
            tracing::trace!(ty = type_name, "drop: duplicate");
            self.drop_packet("duplicate");
            return out;
        }
        if let Some(neighbor) = neighbor {
            self.peers.touch(neighbor);
        }

        if packet.type_id == MessageType::Fragment as u8 {
            match Fragment::decode(&packet.payload) {
                Some(frag) => {
                    tracing::debug!(
                        index = frag.index,
                        total = frag.total,
                        original = frag.original_type,
                        chunk = frag.data.len(),
                        "fragment"
                    );
                    // As iOS `BLEFragmentHandler` (upstream #2105): never a
                    // fragment inside a fragment, and REQUEST_SYNC is
                    // link-local, so a relayed or replayed piece of one is
                    // dropped before it is stored or assembled.
                    let request_sync = frag.original_type == MessageType::RequestSync as u8;
                    if frag.original_type == MessageType::Fragment as u8
                        || (request_sync && (packet.ttl != 0 || packet.is_rsr))
                    {
                        self.drop_packet("fragment not allowed");
                        return out;
                    }
                    if !request_sync {
                        self.remember_public(&packet);
                    }
                    // Sync hands our own pieces back; keep them for gossip,
                    // but there is nothing of ours to reassemble.
                    if packet.sender_id == self.identity.sender_id() {
                        return out;
                    }
                    let envelope = FragmentEnvelope {
                        sender: packet.sender_id,
                        broadcast: crate::gossip::Gossip::broadcast(&packet),
                        rsr: packet.is_rsr,
                    };
                    // The whole packet is judged again, as iOS: a sync
                    // reply must be one sync serves, from the peer we asked.
                    if let Some(reassembled) = self.assembler.ingest(envelope, frag) {
                        return self.ingest_packet_via(reassembled, neighbor);
                    }
                }
                None => {
                    tracing::debug!("drop: fragment payload decode failed");
                    self.drop_packet("fragment undecodable");
                }
            }
            return out;
        }

        let sender = match PeerId::from_routing_bytes(&packet.sender_id) {
            Some(id) => id,
            None => {
                tracing::debug!("drop: bad sender id");
                self.drop_packet("bad sender id");
                return out;
            }
        };
        if sender.hex == self.identity.peer_id().hex {
            self.drop_packet("own packet echoed");
            return out;
        }
        self.count_received(type_name);
        let sender_hex = sender.hex.clone();
        self.dispatch(sender, packet, &mut out);
        if out.relay.is_some() {
            self.stats.relayed += 1;
            *self.stats.relayed_by_type.entry(type_name).or_default() += 1;
            if self.relayed_for.len() < RELAYED_FOR_CAP {
                self.relayed_for.insert(sender_hex);
            }
        }
        self.assembler.gc(crate::gossip::FRAGMENT_LIFETIME);
        out
    }

    /// iOS ignores an unverified announce outright ("no backward
    /// compatibility"): no peer entry, topology, sync record or relay. Keeping
    /// one would let a stranger plant keys under an id or fingerprint that
    /// signature checks, vouches, invites and relay drops later trust.
    fn drop_unverified_announce(&mut self, sender: &PeerId) {
        tracing::debug!(sender = %sender.hex, "drop: unverified announce");
        self.drop_packet("announce unverified");
    }

    fn dispatch(&mut self, sender: PeerId, packet: Packet, out: &mut Ingest) {
        match MessageType::from_u8(packet.type_id) {
            Some(MessageType::Announce) if packet.is_rsr => match Announcement::decode(&packet.payload) {
                Some(ann) => {
                    tracing::debug!(nick = %ann.nickname, sender = %sender.hex, "announce replayed by sync; not marking reachable");
                    if !self.announce_trust(&sender, &packet, &ann).verified {
                        self.drop_unverified_announce(&sender);
                        return;
                    }
                    self.remember_public(&packet);
                    let nick = ann.nickname.clone();
                    let before = self.peers.get(&sender).map(|p| p.nickname.clone());
                    let new = self.peers.learn_announce(sender.clone(), ann, true);
                    // A verified replay renames a known peer (iOS takes the
                    // nickname from any verified announce); tell the UI too.
                    let renamed = self.peers.get(&sender).is_some_and(|p| before.is_some_and(|b| b != p.nickname));
                    if new || renamed {
                        out.events.push(MeshEvent::PeerKnown(sender.clone(), nick));
                    }
                    self.drain_prekey_bundle(&sender);
                }
                None => {
                    tracing::debug!(sender = %sender.hex, "drop: replayed announce TLV decode failed");
                    self.drop_packet("announce undecodable");
                }
            },
            Some(MessageType::Announce) => {
                if let Some(ann) = Announcement::decode(&packet.payload) {
                    let neighbors = ann
                        .direct_neighbors
                        .as_ref()
                        .map(|hops| hops.iter().map(|h| hex_id(h)).collect::<Vec<_>>())
                        .unwrap_or_default();
                    tracing::debug!(
                        nick = %ann.nickname,
                        sender = %sender.hex,
                        neighbors = ?neighbors,
                        "announce"
                    );
                    let trust = self.announce_trust(&sender, &packet, &ann);
                    if !trust.verified {
                        self.drop_unverified_announce(&sender);
                        return;
                    }
                    self.learn_topology(&packet, &ann);
                    self.remember_public(&packet);
                    let direct = trust.direct;
                    let peer = self.peers.upsert_announce(sender.clone(), ann, trust);
                    self.drain_prekey_bundle(&sender);
                    self.attempt_vouch(&sender, out);
                    if direct {
                        out.outbox.extend(self.maybe_request_sync(&sender));
                        out.outbox.extend(self.maybe_request_prekey_sync(&sender));
                        out.outbox.extend(self.maybe_request_fragment_sync(&sender));
                        out.outbox.extend(self.maybe_request_board_sync(&sender));
                    }
                    self.courier_encounter(&sender, out);
                    out.events.push(MeshEvent::PeerDiscovered(peer.id, peer.nickname));
                } else {
                    tracing::debug!(
                        sender = %sender.hex,
                        payload = packet.payload.len(),
                        "drop: announce TLV decode failed"
                    );
                    self.drop_packet("announce undecodable");
                }
                out.relay = self.maybe_relay(&packet);
            }
            Some(MessageType::Leave) => self.handle_leave(sender, &packet, out),
            Some(MessageType::Message) => self.handle_public_message(&sender, &packet, out),
            Some(MessageType::NoiseHandshake) => self.handle_handshake(&sender, &packet, out),
            Some(MessageType::NoiseEncrypted) => self.handle_encrypted(&sender, &packet, out),
            Some(MessageType::RequestSync) => self.handle_request_sync(&sender, &packet, out),
            Some(MessageType::FileTransfer) => self.handle_file(&sender, &packet, out),
            Some(MessageType::VoiceFrame) => self.handle_public_voice(&sender, &packet, out),
            Some(MessageType::Ping) => self.on_ping(&sender, &packet, out),
            Some(MessageType::Pong) => self.on_pong(&sender, &packet, out),
            Some(MessageType::CourierEnvelope) => self.handle_courier(&sender, &packet, out),
            Some(MessageType::PrekeyBundle) => self.handle_prekey_bundle(&sender, &packet, out),
            Some(MessageType::BoardPost) => self.handle_board(&sender, &packet, out),
            Some(MessageType::GroupMessage) => self.handle_group_message(&sender, &packet, out),
            Some(MessageType::NostrCarrier) => self.handle_carrier(&sender, &packet, out),
            // `AnnounceV2`: parsed and ignored but relayed, as iOS.
            Some(other) => {
                tracing::debug!(ty = other.as_str(), "unhandled type (relay if ttl allows)");
                out.relay = self.maybe_relay(&packet);
            }
            // iOS `case .none`: an unknown type is unauthenticated bytes up
            // to the payload limit, so it is dropped, not relayed.
            None => {
                tracing::debug!(type_id = packet.type_id, "drop: unknown type");
                self.drop_packet("unknown type");
            }
        }
    }

    pub(crate) fn is_for_us(&self, packet: &Packet) -> bool {
        packet
            .recipient_id
            .and_then(|id| PeerId::from_routing_bytes(&id))
            .is_some_and(|id| id.hex == self.identity.peer_id().hex)
    }

    pub(crate) fn maybe_relay(&self, packet: &Packet) -> Option<Packet> {
        if !self.relay_enabled {
            return None;
        }
        let ttl = crate::relay_policy::relay_ttl(packet, self.link_degree)?;
        let mut relay = packet.clone();
        relay.ttl = ttl;
        Some(relay)
    }

    /// Identifies a packet across hops (TTL is not part of it).
    pub fn dedup_key(packet: &Packet) -> String {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        packet.payload.hash(&mut hasher);
        format!("{:02x}:{}:{}:{:016x}", packet.type_id, hex_id(&packet.sender_id), packet.timestamp, hasher.finish())
    }

    /// False for a duplicate, whose key is then left in `duplicate`.
    fn mark_seen(&mut self, packet: &Packet, duplicate: &mut Option<String>) -> bool {
        let key = Self::dedup_key(packet);
        if !self.seen.insert(key.clone()) {
            if crate::relay_policy::cancels_on_duplicate(packet) {
                *duplicate = Some(key);
            }
            return false;
        }
        self.seen_order.push_back(key);
        if self.seen_order.len() > DEDUP_CAP {
            if let Some(old) = self.seen_order.pop_front() {
                self.seen.remove(&old);
            }
        }
        true
    }
}

#[derive(Default)]
pub struct Ingest {
    pub events: Vec<MeshEvent>,
    pub relay: Option<Packet>,
    pub outbox: Vec<Packet>,
    /// A copy we already had arrived (its [`MeshRouter::dedup_key`]); a relay
    /// of it still waiting can be dropped.
    pub duplicate: Option<String>,
    /// Group packets for the app to gift-wrap and publish over Nostr.
    pub nostr: Vec<crate::group::NostrSend>,
}

fn hex_id(bytes: &[u8]) -> String {
    witchat_protocol::hexutil::encode(bytes)
}

fn hex_prefix(bytes: &[u8], n: usize) -> String {
    witchat_protocol::hexutil::encode(&bytes[..bytes.len().min(n)])
}

#[cfg(test)]
#[path = "router_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "router_fragment_tests.rs"]
mod fragment_tests;

#[cfg(test)]
#[path = "router_liveness_tests.rs"]
mod liveness_tests;

#[cfg(test)]
#[path = "router_bounds_tests.rs"]
mod bounds_tests;
