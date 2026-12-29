//! The router's side of gossip sync: what it keeps, when it asks a
//! neighbor, and how it answers one. The store itself is in `gossip`.

use super::*;

impl MeshRouter {
    /// Keep a public message or our own announce for gossip sync.
    pub fn remember_public(&mut self, packet: &Packet) {
        self.gossip.seen(packet, witchat_protocol::packet::now_millis());
    }

    /// Read the on-disk public-message archive back. True when the file
    /// should be rewritten because something in it was dropped.
    pub fn restore_public_messages(&mut self, packets: Vec<Packet>) -> bool {
        self.gossip.restore_public(packets, witchat_protocol::packet::now_millis())
    }

    /// Wire bytes of the public-message store, once it has changed since the last take.
    pub fn take_public_archive(&mut self) -> Option<Vec<Vec<u8>>> {
        self.gossip.take_public_archive()
    }

    pub fn mark_public_dirty(&mut self) {
        self.gossip.mark_public_dirty();
    }

    pub fn build_request_sync(&mut self, peer: &PeerId) -> Option<Packet> {
        let ask = self.gossip.ask(witchat_protocol::packet::now_millis());
        self.sync_packet(peer, ask)
    }

    pub(crate) fn sync_packet(&mut self, peer: &PeerId, ask: RequestSync) -> Option<Packet> {
        let dest = peer.routing_bytes()?;
        let mut packet =
            Packet::new(MessageType::RequestSync as u8, self.identity.sender_id(), ask.encode()).with_recipient(dest);
        packet.ttl = 0;
        // iOS (#1371) answers only a request signed by the key the sender
        // announced, since an answer can replay the whole store.
        if !sign_packet(&mut packet, self.identity.signing_key()) {
            return None;
        }
        self.sync_asks.asked(peer, Instant::now());
        self.stats.sync.asked += 1;
        tracing::debug!(
            peer = %peer.hex,
            types = ?ask.types,
            filter_bytes = ask.data.len(),
            since = ?ask.since,
            "sync: asking"
        );
        Some(packet)
    }

    pub(crate) fn maybe_request_prekey_sync(&mut self, peer: &PeerId) -> Option<Packet> {
        if !due(&mut self.gossip.asked_bundles, &peer.hex, Instant::now(), ASK_BUNDLES_EVERY) {
            return None;
        }
        let ask = self.gossip.ask_bundles(witchat_protocol::packet::now_millis());
        self.sync_packet(peer, ask)
    }

    pub(crate) fn maybe_request_fragment_sync(&mut self, peer: &PeerId) -> Option<Packet> {
        if !due(&mut self.gossip.asked_fragments, &peer.hex, Instant::now(), ASK_FRAGMENTS_EVERY) {
            return None;
        }
        let ask = self.gossip.ask_fragments(witchat_protocol::packet::now_millis(), None);
        self.sync_packet(peer, ask)
    }

    /// Asks every direct neighbor for the pieces of public packets whose
    /// reassembly stalled. Call every few seconds.
    pub fn resync_fragments(&mut self) -> Vec<Packet> {
        self.resync_fragments_at(Instant::now())
    }

    pub(super) fn resync_fragments_at(&mut self, now: Instant) -> Vec<Packet> {
        self.assembler.gc(FRAGMENT_LIFETIME);
        let stalled = self.assembler.stalled_broadcast(FRAGMENT_STALL, FRAGMENT_RETRY, now);
        if stalled.is_empty() {
            return Vec::new();
        }
        let neighbors: Vec<PeerId> =
            self.diag.neighbors(now).iter().filter_map(|id| PeerId::from_routing_bytes(id)).collect();
        tracing::debug!(streams = stalled.len(), neighbors = neighbors.len(), "sync: asking for stalled fragments");
        let now_ms = witchat_protocol::packet::now_millis();
        neighbors
            .iter()
            .filter_map(|peer| {
                let ask = self.gossip.ask_fragments(now_ms, Some(stalled.clone()));
                self.sync_packet(peer, ask)
            })
            .collect()
    }

    pub(crate) fn maybe_request_sync(&mut self, peer: &PeerId) -> Option<Packet> {
        if !due(&mut self.gossip.asked, &peer.hex, Instant::now(), ASK_EVERY) {
            return None;
        }
        self.build_request_sync(peer)
    }

    pub(crate) fn handle_request_sync(&mut self, sender: &PeerId, packet: &Packet, out: &mut Ingest) {
        if packet.recipient_id.is_some() && !self.is_for_us(packet) {
            return;
        }
        if !self.sync_request_is_genuine(sender, packet) {
            return;
        }
        let Some(req) = RequestSync::decode(&packet.payload) else {
            self.drop_packet("sync request undecodable");
            return;
        };
        if !self.gossip.may_answer(&sender.hex, Instant::now()) {
            self.stats.sync.rate_limited += 1;
            tracing::debug!(peer = %sender.hex, "sync: request rate-limited");
            return;
        }
        let now_ms = witchat_protocol::packet::now_millis();
        let mut reply = self.gossip.answer(&req, now_ms);
        if req.wants(MessageType::BoardPost) {
            reply.extend(self.board_replies(&req, now_ms));
        }
        self.stats.sync.answered += 1;
        self.stats.sync.sent += reply.len() as u64;
        tracing::debug!(
            peer = %sender.hex,
            types = ?req.types,
            filter_bytes = req.data.len(),
            since = ?req.since,
            sending = reply.len(),
            "sync: answering"
        );
        out.outbox.extend(reply);
        if let Some(ask) = self.maybe_request_sync(sender) {
            out.outbox.push(ask);
        }
    }

    /// iOS `handleRequestSync`: a request is link-local (TTL 0), so a relayed
    /// one could fan a store replay out of every node it reaches; and it must
    /// verify against the sender's announced key, so no one can make us
    /// replay the store under a neighbor's id.
    fn sync_request_is_genuine(&mut self, sender: &PeerId, packet: &Packet) -> bool {
        if packet.ttl != 0 {
            tracing::debug!(peer = %sender.hex, ttl = packet.ttl, "sync: request with nonzero TTL dropped");
            self.drop_packet("sync request relayed");
            return false;
        }
        let signed = self.peers.get(sender).is_some_and(|p| verify_packet_with(packet, &p.signing_public_key));
        if !signed {
            tracing::debug!(peer = %sender.hex, "sync: request without a verifiable signature dropped");
            self.drop_packet("sync request unsigned");
        }
        signed
    }

    /// iOS: the board store already holds only live posts and tombstones,
    /// so no freshness window applies; they sync until their own expiry.
    pub(super) fn board_replies(&mut self, req: &RequestSync, now_ms: u64) -> Vec<Packet> {
        self.board.prune(now_ms);
        let have = Membership::new(req.p, req.m, &req.data);
        self.board
            .sync_packets()
            .filter(|p| req.since.is_none_or(|s| p.timestamp >= s) && !have.might_contain(&gcs::packet_id(p)))
            .map(|p| {
                let mut reply = p.clone();
                reply.ttl = 0;
                reply.is_rsr = true;
                reply
            })
            .collect()
    }

    pub fn sync_stats(&self) -> SyncStats {
        SyncStats {
            held_boards: self.board.sync_count(),
            held_announces: self.gossip.announces.len(),
            held_messages: self.gossip.messages.len(),
            held_group_messages: self.gossip.group_messages.len(),
            held_bundles: self.gossip.bundles.len(),
            held_fragments: self.gossip.fragments.len(),
            ..self.stats.sync
        }
    }
}
