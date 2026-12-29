//! Command handling for the mesh worker, including the mesh-or-Nostr
//! routing decision for DMs to favorites.

use crate::commands::Command;
use crate::identity_store;
use crate::mesh_worker::{send, GeoSighting, UiEvent, Worker};
use crate::nostr_link::NostrLink;
use witchat_core::{favorite_notice_text, ChatLine, MeshRouter};
use witchat_nostr::Transport;
use witchat_protocol::{private_fits, split_private_content, PeerId};

impl Worker {
    /// True once the radio was reset and a relaunch requested, so the
    /// worker should stop. On failure Bluetooth stays released and the user
    /// is told the manual fix.
    pub(crate) async fn reset_bluetooth(&mut self) -> bool {
        let Some(central) = self.out.central().cloned() else {
            send(&self.evt_tx, UiEvent::Error("no Bluetooth adapter to reset".into()));
            return false;
        };
        send(&self.evt_tx, UiEvent::Status("turning Bluetooth off and on; witchat restarts in a few seconds…".into()));
        let held = central.shutdown().await;
        match witchat_ble::radio::cycle().await {
            Ok(()) => {
                crate::ble_held::save(&[]);
                tracing::info!("Bluetooth turned off and on; relaunching");
                send(&self.evt_tx, UiEvent::Relaunch);
                true
            }
            Err(err) => {
                crate::ble_held::save(&held);
                tracing::warn!(%err, "Bluetooth reset failed");
                send(
                    &self.evt_tx,
                    UiEvent::Error(format!(
                        "could not reset Bluetooth ({err}). Quit witchat, turn Bluetooth off and on in settings, \
                         then start witchat again."
                    )),
                );
                false
            }
        }
    }

    pub(crate) async fn handle_command(&mut self, cmd: Command) {
        match cmd {
            Command::Public(text) => {
                if let Some(packet) = self.router.build_public_message(&text) {
                    self.router.remember_public(&packet);
                    self.out.send_reported(&packet);
                    self.bridge_outgoing(&text, packet.timestamp);
                    self.emit(UiEvent::Line(self_line(&self.router, None, text, false)));
                }
            }
            Command::Private { to, content } => self.send_private(&to, content),
            Command::OpenDm(to) => self.open_dm(&to),
            Command::MarkRead { peer, message_id } => {
                if self.nostr.send_read(&message_id) || self.geo.dms.send_read(&message_id) {
                    return;
                }
                if let Some(peer) = resolve_peer(&self.router, &peer) {
                    if let Some(packet) = self.router.build_read_receipt(&peer, &message_id) {
                        self.out.send(&packet);
                    }
                }
            }
            Command::Favorite { to, on } => self.favorite(&to, on),
            Command::Handshake(to) => match resolve_peer(&self.router, &to) {
                Some(peer) => match self.router.begin_handshake(peer.clone()) {
                    Ok(packet) => {
                        self.emit(UiEvent::Session { id: peer.hex, state: "handshaking".into() });
                        self.out.send_reported(&packet);
                    }
                    Err(err) => self.emit(UiEvent::Error(err)),
                },
                None => self.emit(UiEvent::Error(format!("unknown peer {to}"))),
            },
            Command::Announce => {
                if let Some(packet) = self.announce_packet() {
                    self.out.send_reported(&packet);
                }
            }
            Command::SetNick(nick) => {
                // iOS `validateAndSaveNickname`: a cleared name rolls a new default.
                let nick = match nick.trim() {
                    "" => witchat_crypto::generate_default_nickname(),
                    typed => typed.to_string(),
                };
                self.router.identity.set_nickname(nick.clone());
                if let Err(err) = identity_store::save(&self.router.identity) {
                    self.emit(UiEvent::Error(format!("could not save nickname: {err}")));
                }
                self.emit(UiEvent::Status(format!("nickname {nick}")));
                self.announce_me();
                if let Some(packet) = self.announce_packet() {
                    self.out.send(&packet);
                }
            }
            Command::JoinGeo(cell) => self.geo.join(&cell).await,
            Command::LeaveGeo(cell) => self.geo.leave(&cell),
            Command::SampleGeo(cells) => self.geo.sample(cells),
            Command::PresenceCells(cells) => {
                self.set_bridge_location(&cells);
                self.geo.set_presence_cells(cells);
            }
            Command::NearbyOnly => self.toggle_nearby_only(),
            Command::Tor(transport) => self.set_tor(transport).await,
            Command::Geo { cell, text, teleported } => {
                if self.geo.publish(&cell, &text, &self.router.identity.nickname, teleported) {
                    self.emit(UiEvent::GeoSeen(GeoSighting {
                        geohash: cell.clone(),
                        pubkey: self.geo.my_pubkey(&cell),
                        nickname: None,
                        teleported,
                        mine: true,
                        history_at: None,
                    }));
                    let line = self_line(&self.router, None, text, false);
                    self.emit(UiEvent::GeoLine { geohash: cell, line });
                } else {
                    self.emit(UiEvent::Error(format!("not in #{cell}; join it first")));
                }
            }
            Command::GeoDm { cell, pubkey, text } => {
                let id = uuid::Uuid::new_v4().to_string().to_uppercase();
                if self.geo.dms.send(&cell, &pubkey, &id, &text) {
                    let mut line = self_line(&self.router, None, text, true);
                    line.id = id;
                    line.peer_id = None;
                    self.emit(UiEvent::GeoDm { cell, pubkey, line });
                } else {
                    self.emit(UiEvent::Error(format!("not in #{cell}; join it to message people there")));
                }
            }
            Command::Contacts(contacts) => {
                self.nostr.set_contacts(contacts);
                self.sync_group_contacts();
            }
            Command::RouteExchange(id) => self.offer_route(&id),
            Command::Relays(relays) => self.nostr.set_relays(relays),
            Command::Gateway(on) => self.set_gateway(on),
            Command::StayAwake(on) => {
                self.stay_awake_wanted = on;
                self.update_stay_awake();
            }
            Command::Blocked(fingerprints) => {
                if self.router.set_blocked(fingerprints.iter().cloned()) {
                    crate::gossip_archive::flush(&mut self.router);
                }
                self.blocked = fingerprints.into_iter().collect();
            }
            Command::BlockedGeo(pubkeys) => self.geo.dms.set_blocked(pubkeys),
            Command::CourierFavorites(fingerprints) => self.router.set_courier_favorites(fingerprints),
            Command::Trust { verified, book } => self.router.set_trust(verified, book),
            Command::Verified(verified) => {
                let ingest = self.router.set_verified(verified);
                self.apply_ingest(ingest);
            }
            Command::SendFile { to: None, path, .. } => self.send_public_file(&path),
            Command::SendFile { to: Some(to), path, visible } => match resolve_peer(&self.router, &to) {
                Some(peer) => self.send_private_file(&peer, &path, visible),
                None => self.emit(UiEvent::Error(format!("{to} is not in range; files need a Bluetooth link"))),
            },
            Command::VoiceBurst { to, burst } => self.send_voice_burst(to.as_deref(), &burst),
            Command::MyQr => {
                let npub = self.nostr.npub();
                let qr = self.router.my_verification_qr(Some(&npub), now_secs());
                self.emit(UiEvent::MyQr(qr));
            }
            Command::VerifyQr(text) => self.verify_qr(&text),
            Command::Panic => self.panic().await,
            Command::PostNotice { content, urgent, lifetime } => {
                let sent = self.router.post_board(&content, "", urgent, lifetime);
                self.send_notice(sent);
            }
            Command::DeleteNotice(id) => {
                let sent = witchat_protocol::hexutil::decode(&id)
                    .ok()
                    .and_then(|bytes| <[u8; 16]>::try_from(bytes).ok())
                    .ok_or_else(|| "not a notice id".to_string())
                    .and_then(|id| self.router.delete_board(&id));
                self.send_notice(sent);
            }
            Command::Ping(to) => match resolve_peer(&self.router, &to).and_then(|p| self.router.build_ping(&p)) {
                Some(packet) => self.out.send_reported(&packet),
                None => self
                    .emit(UiEvent::Diagnostic { id: to.clone(), text: format!("cannot ping {to}: not found on mesh") }),
            },
            Command::Trace(to) => match resolve_peer(&self.router, &to) {
                Some(peer) => self.emit(crate::diagnostics::trace(&self.router, &peer)),
                None => self.emit(UiEvent::Diagnostic {
                    id: to.clone(),
                    text: format!("cannot trace {to}: not found on mesh"),
                }),
            },
            Command::Diag(cmd) => self.handle_diag(cmd).await,
            Command::Group(cmd) => self.handle_group(cmd),
            Command::Notes(cmd) => self.handle_notes(cmd),
            Command::Shutdown(_) | Command::ResetBluetooth => {
                tracing::warn!("a stop reached the command handler; the mesh loop handles it")
            }
        }
    }

    fn verify_qr(&mut self, text: &str) {
        let started = witchat_core::check_qr(text, now_secs())
            .and_then(|qr| self.router.begin_qr_verification(&qr).map(|r| (qr.nickname, r)));
        match started {
            Ok((nick, (peer, packets))) => {
                for packet in &packets {
                    self.out.send_reported(packet);
                }
                if !self.router.sessions.is_ready(&peer) {
                    self.emit(UiEvent::Session { id: peer.hex.clone(), state: "handshaking".into() });
                }
                self.emit(UiEvent::QrRequested { id: peer.hex, nick });
            }
            Err(err) => self.emit(UiEvent::QrRejected(err.to_string())),
        }
    }

    fn open_dm(&mut self, to: &str) {
        let Some(peer) = resolve_peer(&self.router, to) else {
            return;
        };
        if self.router.sessions.is_ready(&peer) {
            self.emit(UiEvent::Session { id: peer.hex, state: "secured".into() });
        } else if self.router.peers.is_reachable(&peer) {
            if let Some(packet) = self.router.ensure_session(&peer) {
                self.emit(UiEvent::Session { id: peer.hex.clone(), state: "handshaking".into() });
                self.out.send(&packet);
            }
        }
    }

    /// Mesh when the peer is in range; Nostr for an out-of-range favorite
    /// that gave us its npub; otherwise queue on the mesh and handshake.
    /// Either way the outbox keeps it until acked.
    fn send_private(&mut self, to: &str, content: String) {
        if !private_fits(&content) {
            tracing::warn!(bytes = content.len(), "DM: too long; not sent");
            self.emit(UiEvent::Error(crate::commands::DM_TOO_LONG.into()));
            return;
        }
        let peer = resolve_dm_peer(&self.router, to);
        let in_range = peer.as_ref().is_some_and(|p| self.router.peers.is_reachable(p));
        if !in_range {
            let parts: Vec<(String, String)> = split_private_content(&content)
                .into_iter()
                .map(|text| (uuid::Uuid::new_v4().to_string().to_uppercase(), text))
                .collect();
            if self.nostr.send_private(to, &parts) {
                let (_, contact) = self.nostr.contact(to).expect("contact exists after send");
                let peer = PeerId::from_hex(contact.peer_id.clone());
                tracing::info!(peer = %peer.hex, parts = parts.len(), "DM routed over Nostr");
                self.keep_for_nostr(&peer, &parts);
                for (id, text) in parts {
                    let mut line = self_line(&self.router, Some(peer.clone()), text, true);
                    line.id = id;
                    self.emit(UiEvent::Line(line));
                }
                return;
            }
            if let Some(contact) = self.nostr.pending_without_npub(to) {
                let nick = if contact.nick.is_empty() { to.to_string() } else { contact.nick.clone() };
                tracing::warn!(peer = %contact.peer_id, %nick, "DM: favorite has no Nostr key yet");
                self.emit(UiEvent::Error(format!(
                    "{nick} has no Nostr key yet. meet once over Bluetooth and write to each other here; then DMs work offline"
                )));
                return;
            }
        }
        let Some(peer) = peer else {
            tracing::warn!(%to, "DM: no key for this peer; never heard by this PC");
            self.emit(UiEvent::Error(format!(
                "cannot seal a message to {to} yet: bring it in Bluetooth range once, then it can wait for them or go with couriers"
            )));
            return;
        };
        match self.router.send_private(&peer, &content) {
            Ok(sent) => {
                for packet in &sent.packets {
                    self.out.send_reported(packet);
                }
                self.keep_until_acked(&peer, &sent.parts);
                if sent.queued {
                    self.emit(UiEvent::Session { id: peer.hex.clone(), state: "handshaking".into() });
                }
                if sent.queued || !in_range {
                    self.hand_to_couriers(&peer, &sent.parts);
                }
                for (id, text) in sent.parts {
                    let mut line = self_line(&self.router, Some(peer.clone()), text, true);
                    line.id = id;
                    self.emit(UiEvent::Line(line));
                }
            }
            Err(err) => self.emit(UiEvent::Error(err)),
        }
    }

    /// `[FAVORITED]` carries our npub signed over our mesh keys (iOS
    /// `favoriteAcceptancePayload`, upstream #1936), which iOS 2.x needs
    /// before it binds the npub from the mesh.
    fn favorite_text(&self, on: bool) -> String {
        let identity = &self.router.identity;
        on.then(|| self.nostr.signed_favorited(&identity.noise_public(), &identity.signing_public()))
            .flatten()
            .unwrap_or_else(|| favorite_notice_text(on, Some(&self.nostr.npub())))
    }

    fn favorite(&mut self, to: &str, on: bool) {
        let text = self.favorite_text(on);
        let peer = resolve_peer(&self.router, to);
        if let Some(peer) = peer.filter(|p| self.router.peers.is_reachable(p)) {
            match self.router.send_favorite(&peer, &text) {
                Ok(sent) => {
                    for packet in &sent.packets {
                        self.out.send(packet);
                    }
                    let fingerprint = self.router.peer_fingerprint(&peer);
                    self.emit(UiEvent::Favorite { id: peer.hex, fingerprint, on });
                }
                Err(err) => self.emit(UiEvent::Error(err)),
            }
            return;
        }
        if self.nostr.send_favorite(to, &text) {
            let (_, contact) = self.nostr.contact(to).expect("contact exists after send");
            let (id, fingerprint) = (contact.peer_id.clone(), Some(contact.fingerprint.clone()));
            self.emit(UiEvent::Favorite { id, fingerprint, on });
            return;
        }
        // Out of range and not reachable over Nostr: remember locally; the
        // peer hears about it next time we meet.
        let fingerprint = resolve_peer(&self.router, to).and_then(|p| self.router.peer_fingerprint(&p));
        self.emit(UiEvent::Favorite { id: to.to_string(), fingerprint, on });
    }

    /// Broadcast a signed notice or delete, and show what it changed here.
    pub(crate) fn send_notice(
        &mut self,
        sent: Result<(witchat_protocol::Packet, witchat_core::router::Ingest), String>,
    ) {
        match sent {
            Ok((packet, ingest)) => {
                self.out.send_reported(&packet);
                self.apply_ingest(ingest);
            }
            Err(err) => self.emit(UiEvent::Error(err)),
        }
    }

    /// Emergency wipe: fresh identity, no sessions, no channels, new Nostr keys.
    async fn panic(&mut self) {
        crate::gossip_archive::wipe();
        crate::board_archive::wipe();
        self.geo.leave_all();
        self.blocked.clear();
        self.ledger.clear();
        self.dm_seen.clear();
        self.outbox.clear();
        self.carried.clear();
        self.peer_keys.clear();
        self.prekey_file.clear();
        self.group_file.clear();
        self.route_sent.clear();
        crate::relay_refresh::forget_cache();
        let identity = match identity_store::regenerate() {
            Ok(identity) => identity,
            Err(err) => {
                self.emit(UiEvent::Error(format!("panic wipe could not replace identity: {err}")));
                return;
            }
        };
        self.router = crate::mesh_worker::new_router(identity);
        self.reset_gateway();
        self.diag.contribution = crate::diag::contribution::ContributionState::started();
        self.relays = Default::default();
        self.stay_awake_wanted = false;
        self.update_stay_awake();
        self.prekey_file.load_into(&mut self.router);
        self.load_groups();
        let (nostr, geo) = Worker::links_for(
            &self.router,
            self.transport,
            &self.nostr_in,
            &self.geo_in,
            &self.geo_dm_in,
            &self.dm_seen,
            &self.evt_tx,
        )
        .await;
        self.nostr.shutdown();
        self.nostr = nostr;
        self.geo = geo;
        self.reset_bridge();
        self.relink_courier();
        tracing::warn!("panic wipe: identity replaced");
        self.watch_tor();
        self.announce_me();
        self.emit(UiEvent::Status("wiped: new identity".into()));
        self.send_announce();
    }

    /// Switch every relay connection to the new route. The UI re-sends
    /// contacts and custom relays afterwards.
    async fn set_tor(&mut self, transport: Transport) {
        if transport == self.transport {
            return;
        }
        tracing::info!(tor = transport.is_tor(), "nostr: switching relay route");
        self.transport = transport;
        self.nostr.shutdown();
        let secret = self.router.identity.noise_secret_bytes();
        self.nostr = NostrLink::start(
            &secret,
            self.router.identity.sender_id(),
            transport,
            self.nostr_in.clone(),
            self.dm_seen.clone(),
            self.evt_tx.clone(),
        )
        .await;
        self.relink_courier();
        self.geo.set_transport(transport).await;
        self.relay_refresh.abort();
        self.relay_refresh = crate::relay_refresh::spawn(transport);
        self.watch_tor();
    }

    fn emit(&self, event: UiEvent) {
        send(&self.evt_tx, event);
    }
}

fn self_line(router: &MeshRouter, peer: Option<PeerId>, content: String, is_private: bool) -> ChatLine {
    ChatLine {
        id: "local".into(),
        from: router.identity.nickname.clone(),
        peer_id: peer.or_else(|| Some(router.local_peer_id())),
        content,
        timestamp_ms: witchat_protocol::packet::now_millis(),
        is_self: true,
        is_private,
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The peer a command names: its exact id, or a nickname or id prefix that
/// only one peer has (see [`crate::peer_lookup::pick`]).
pub(crate) fn resolve_peer(router: &MeshRouter, token: &str) -> Option<PeerId> {
    let peers = router.peers.list();
    crate::peer_lookup::pick(peers.iter(), token, |p| p.id.hex.as_str(), |p| p.nickname.as_str(), true)
        .map(|p| p.id.clone())
}

/// Like [`resolve_peer`], plus a peer that left the peer table but whose
/// key we still hold, so its DMs can wait in the outbox and go to couriers.
fn resolve_dm_peer(router: &MeshRouter, token: &str) -> Option<PeerId> {
    resolve_peer(router, token).or_else(|| Some(PeerId::from_hex(token.to_string())).filter(|p| router.can_seal_to(p)))
}

#[cfg(test)]
mod tests {
    use super::resolve_peer;
    use witchat_core::peers::AnnounceTrust;
    use witchat_core::MeshRouter;
    use witchat_crypto::Identity;
    use witchat_protocol::{Announcement, PeerId};

    #[test]
    fn a_peer_named_like_another_peer_id_is_not_that_peer() {
        let mut router = MeshRouter::new(Identity::generate("me"));
        let trust = AnnounceTrust { verified: true, direct: true };
        for (hex, nick) in [("1122334455667788", "bob"), ("aabbccddeeff0011", "1122334455667788")] {
            router.peers.upsert_announce(
                PeerId::from_hex(hex),
                Announcement::new(nick, vec![1; 32], vec![2; 32]),
                trust,
            );
        }
        let named = |token: &str| resolve_peer(&router, token).map(|p| p.hex);
        assert_eq!(named("1122334455667788").as_deref(), Some("1122334455667788"));
        assert_eq!(named("Bob").as_deref(), Some("1122334455667788"));
        assert_eq!(named("aabb").as_deref(), Some("aabbccddeeff0011"));
    }
}
