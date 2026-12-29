//! Applying worker events to GUI state.

use super::actions::mentions;
use super::App;
use crate::inbox::{Conversation, Media};
use crate::mesh_worker::{Command, UiEvent};
use crate::roster::Presence;
use crate::social::Social;
use crate::ui_event::Delivery;
use std::collections::BTreeSet;
use std::time::Instant;
use witchat_core::ChatLine;
use witchat_protocol::packet::now_millis;

impl App {
    pub(super) fn apply(&mut self, event: UiEvent) {
        match event {
            UiEvent::Status(s) => {
                if s.contains("BLE scan started") {
                    self.radio_ready = true;
                    self.bluetooth_off = false;
                }
                self.error = None;
                self.status = s;
            }
            UiEvent::Radio { advertising, retrying } => {
                self.advertising = Some(advertising);
                self.advertise_retry = retrying;
            }
            UiEvent::NeedsReset(hint) => {
                self.reset_offer.offer(&hint);
                self.set_error(hint);
            }
            UiEvent::Relaunch => self.relaunching = true,
            UiEvent::Me { id, nick, fingerprint, npub } => {
                self.peer_id = id;
                self.nick_draft = nick.clone();
                self.nickname = nick;
                self.fingerprint = fingerprint;
                self.npub = npub;
                self.panel.verify.forget_mine();
            }
            UiEvent::MyQr(url) => self.on_my_qr(url),
            UiEvent::QrRequested { id, .. } => self.panel.verify.waiting_for(self.display_name(&id)),
            UiEvent::QrRejected(err) => self.panel.verify.rejected(err),
            UiEvent::QrVerified { id, fingerprint, npub } => {
                if self.social.set_verified(&fingerprint, true, now_millis()) {
                    self.save_social();
                    self.send(Command::Verified(self.social.verified_list()));
                }
                if npub.is_some() {
                    self.sync_contact(&id, &fingerprint, npub);
                }
                self.offer_route(&id);
                let name = self.display_name(&id);
                let note = format!("you verified {name} by QR");
                self.panel.verify.done(note.clone());
                self.status = note.clone();
                self.inbox.push_notice(&Conversation::Dm(id), note, &self.selected);
            }
            UiEvent::Tor(health) => self.panel.tor.health = Some(health),
            UiEvent::Diagnostic { id, text } => self.on_diagnostic(&id, text),
            UiEvent::Reach(routes) => self.reach = routes,
            UiEvent::Health { nearby, relays_online } => self.background.show_status(nearby, relays_online),
            UiEvent::Diag(snapshot) => self.panel.debug.snapshot = Some(snapshot),
            UiEvent::DiagReport(report) => {
                self.status = "diagnostics report copied to the clipboard".into();
                self.panel.debug.report_ready(report);
            }
            UiEvent::QrMismatch(id) => {
                let name = self.display_name(&id);
                let note =
                    format!("{name} could not prove it owns that QR: NOT verified. the code may be forged or swapped");
                self.panel.verify.rejected(note.clone());
                self.inbox.push_notice(&Conversation::Dm(id), note, &self.selected);
            }
            UiEvent::QrChallenged { id, fingerprint } => {
                let name = self.display_name(&id);
                let note = if fingerprint.is_some_and(|fp| self.social.is_verified(&fp)) {
                    format!("{name} scanned your QR and checked your identity; you verified them too")
                } else {
                    format!("{name} scanned your QR and checked your identity")
                };
                self.panel.verify.done(note.clone());
                self.status = note.clone();
                self.inbox.push_notice(&Conversation::Dm(id), note, &self.selected);
            }
            UiEvent::Peer { id, nick } => {
                self.linking.retain(|(p, _)| p != &id);
                if self.roster.online(&id, &nick) != Presence::Unchanged {
                    let name = self.display_name(&id);
                    self.inbox.push_system(&Conversation::Mesh, format!("{name} connected"));
                    if self.reset_offer.phone_connected(self.error.as_deref()) {
                        self.error = None;
                        self.status = format!("{name} connected; no Bluetooth reset needed");
                    }
                }
            }
            UiEvent::Known { id, nick } => self.roster.known(&id, &nick),
            UiEvent::PeerLost(id) => {
                self.linking.retain(|(p, _)| p != &id);
                self.talking.remove(&id);
                self.mesh_talking.remove(&id);
                if self.roster.offline(&id) {
                    let name = self.display_name(&id);
                    self.inbox.push_system(&Conversation::Mesh, format!("{name} disconnected"));
                }
            }
            UiEvent::Fingerprint { id, fingerprint } => {
                self.roster.set_fingerprint(&id, fingerprint.clone());
                self.roster.drop_stale(&fingerprint, &id);
                if self.social.contacts.contains_key(&fingerprint) {
                    self.sync_contact(&id, &fingerprint, None);
                }
            }
            UiEvent::Authenticated { id, ok } => {
                self.roster.set_authenticated(&id, ok);
                if ok {
                    self.offer_route(&id);
                } else {
                    let name = self.display_name(&id);
                    self.inbox.push_system(
                        &Conversation::Dm(id),
                        format!("! {name} sent a signing key that does not match its announce"),
                    );
                }
            }
            UiEvent::Favorite { id, fingerprint, on } => {
                let fingerprint = fingerprint.or_else(|| self.fingerprint_of(&id));
                if let Some(fp) = &fingerprint {
                    self.sync_contact(&id, fp, None);
                }
                self.remember(fingerprint, |s| &mut s.favorites, on);
                if on {
                    self.offer_route(&id);
                }
                let name = self.display_name(&id);
                let verb = if on { "added" } else { "removed" };
                self.inbox.push_system(&Conversation::Dm(id), format!("{verb} {name} as a favorite"));
            }
            UiEvent::NostrRoute { id, fingerprint, npub } => self.on_nostr_route(id, fingerprint, npub),
            UiEvent::FavoritedBy { id, fingerprint, on, npub } => {
                let fingerprint = fingerprint.or_else(|| self.fingerprint_of(&id));
                if let Some(fp) = &fingerprint {
                    self.sync_contact(&id, fp, npub);
                }
                self.remember(fingerprint, |s| &mut s.favorited_by, on);
                let name = self.display_name(&id);
                let verb = if on { "favorited" } else { "unfavorited" };
                self.inbox.push_system(&Conversation::Dm(id), format!("{name} {verb} you"));
            }
            UiEvent::Linking { id, .. } => {
                if !self.linking.iter().any(|(p, _)| p == &id) {
                    self.linking.push((id, Instant::now()));
                }
            }
            UiEvent::LinkDown(id) => self.linking.retain(|(p, _)| p != &id),
            UiEvent::LinkUp { id, .. } => self.linking.retain(|(p, _)| p != &id),
            UiEvent::Line(line) => self.on_line(line, None),
            event @ (UiEvent::Groups { .. }
            | UiEvent::GroupLine { .. }
            | UiEvent::GroupCreated { .. }
            | UiEvent::GroupJoined { .. }
            | UiEvent::GroupRemoved { .. }
            | UiEvent::GroupNotice { .. }) => self.apply_group(event),
            UiEvent::File { line, path, kind } => {
                if let Some(peer) = &line.peer_id {
                    // The finalized note replaces the live burst.
                    let talking = if line.is_private { &mut self.talking } else { &mut self.mesh_talking };
                    talking.remove(&peer.hex);
                }
                // Never auto-play: witchat does not decode the live stream, so
                // voice (including push-to-talk) plays only on click.
                self.on_line(line, Some(Media::load(path, kind)));
            }
            UiEvent::Progress { id, percent } => self.inbox.set_sending(id, percent),
            UiEvent::FileQueued { id, queued } => self.inbox.set_queued(id, queued),
            UiEvent::Talking { id, on, public } => {
                let talking = if public { &mut self.mesh_talking } else { &mut self.talking };
                super::files::track_talker(talking, id, on, !self.social.live_voice_off);
            }
            UiEvent::GeoLine { geohash, line } => self.on_geo_line(geohash, line),
            UiEvent::GeoNotice { geohash, text } => self.inbox.push_system(&Conversation::Geo(geohash), text),
            UiEvent::Unshow(id) => self.inbox.remove_where(|e| e.conv == Conversation::Mesh && e.line.id == id),
            UiEvent::GeoDm { cell, pubkey, line } => self.on_geo_dm(cell, pubkey, line),
            UiEvent::GeoSeen(sighting) => self.location.people.note(sighting),
            UiEvent::GeoJoined(cell) => {
                if self.joined.insert(cell.clone()) {
                    self.inbox.push_system(&Conversation::Geo(cell.clone()), format!("joined #{cell}"));
                }
                if self.social.geohashes.insert(cell) {
                    self.save_social();
                }
            }
            UiEvent::GeoLeft(cell) => {
                self.joined.remove(&cell);
            }
            UiEvent::Session { id, state } => self.roster.set_session(id, state),
            UiEvent::Receipt { message_id, state } => {
                if ack_clears(self.error.as_deref(), state) {
                    self.error = None;
                    self.status.clear();
                }
                self.inbox.set_delivery(message_id, state);
            }
            UiEvent::Notices(posts) => self.notices.set_posts(posts),
            UiEvent::VouchBook(book) => {
                if self.social.vouch != book {
                    self.social.vouch = book;
                    self.save_social();
                }
            }
            UiEvent::NoticeArrived(notice) => self.notices.arrived(notice),
            UiEvent::LocationNotes { cell, notes, loaded } => self.on_location_notes(cell, notes, loaded),
            UiEvent::Error(err) => {
                if err.contains("Bluetooth is off")
                    || err.contains("no Bluetooth adapter")
                    || err.contains("witchat will keep retrying")
                {
                    self.radio_ready = false;
                    self.bluetooth_off = err.contains("Bluetooth is off");
                    self.linking.clear();
                    self.roster.all_offline();
                }
                self.set_error(err);
            }
        }
    }

    fn on_line(&mut self, mut line: ChatLine, media: Option<Media>) {
        if line.is_private {
            super::remote_media::hide_remote_media(&mut line);
        }
        if !line.is_self {
            let blocked = line
                .peer_id
                .as_ref()
                .and_then(|p| self.fingerprint_of(&p.hex))
                .is_some_and(|fp| self.social.is_blocked(&fp));
            if blocked {
                return;
            }
        }
        let mention = !line.is_self && mentions(&line.content, &self.mention_name());
        if !line.is_self && (line.is_private || mention) {
            let name = self.sender_name(&line);
            match (&line.peer_id, line.is_private) {
                (Some(peer), true) => {
                    self.alert(Conversation::Dm(peer.hex.clone()), format!("private message from {name}"))
                }
                _ => self.alert(Conversation::Mesh, format!("{name} mentioned you in #mesh")),
            }
        }
        let dm_peer = line.peer_id.as_ref().filter(|_| line.is_private).map(|p| p.hex.clone());
        match media {
            Some(media) => self.inbox.push_media(line, media, &self.selected),
            None => self.inbox.push(line, &self.selected),
        };
        // A line can make the chat mutual: iOS waits for the next session,
        // but the worker sends at most once per connection, so try now.
        if let Some(peer) = dm_peer {
            self.offer_route(&peer);
        }
    }

    fn on_geo_line(&mut self, geohash: String, line: ChatLine) {
        if !line.is_self && self.social.blocked_geo.contains(&line.id) {
            return;
        }
        let mention = !line.is_self && mentions(&line.content, &self.mention_name());
        if mention {
            self.alert(Conversation::Geo(geohash.clone()), format!("{} mentioned you in #{geohash}", line.from));
        }
        self.inbox.push_in(Conversation::Geo(geohash), line, &self.selected);
    }

    /// Location DMs are keyed by the sender's cell key; a block there is the
    /// same location-channel block (iOS keys geo blocks on the pubkey too).
    fn on_geo_dm(&mut self, cell: String, pubkey: String, mut line: ChatLine) {
        if !line.is_self {
            if self.social.blocked_geo.contains(&pubkey) {
                return;
            }
            if let Some(name) = self.location.people.name_of(&cell, &pubkey) {
                line.from = name;
            }
            let conv = Conversation::GeoDm { cell: cell.clone(), pubkey: pubkey.clone() };
            self.alert(conv, format!("private message from {} in #{cell}", line.from));
        }
        self.inbox.push_in(Conversation::GeoDm { cell, pubkey }, line, &self.selected);
    }

    /// Record the mesh id, nick and (optionally) npub for a fingerprint, and
    /// refresh the worker's Nostr contacts when anything changed.
    pub(super) fn sync_contact(&mut self, id: &str, fingerprint: &str, npub: Option<String>) {
        let nick = self
            .roster
            .get(id)
            .map(|p| p.nick.clone())
            .or_else(|| self.social.contacts.get(fingerprint).map(|c| c.nick.clone()))
            .unwrap_or_default();
        if self.social.upsert_contact(fingerprint, &nick, id, npub) {
            self.save_social();
            self.push_contacts();
        }
    }

    fn remember(
        &mut self,
        fingerprint: Option<String>,
        set: impl FnOnce(&mut Social) -> &mut BTreeSet<String>,
        on: bool,
    ) {
        let Some(fp) = fingerprint else {
            self.set_error("peer fingerprint unknown; favorite not saved".into());
            return;
        };
        if Social::set(set(&mut self.social), &fp, on) {
            self.save_social();
            self.push_contacts();
        }
    }
}

/// A receipt proves a line got through, by Bluetooth or Nostr, so a notice
/// that a send missed the radio no longer stands. Other errors stay.
fn ack_clears(error: Option<&str>, state: Delivery) -> bool {
    matches!(state, Delivery::Delivered | Delivery::Read)
        && matches!(error, Some(e) if e == crate::outbound::PARTLY_SENT || e == crate::outbound::NOT_SENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outbound::{NOT_SENT, PARTLY_SENT};

    #[test]
    fn only_a_delivery_or_read_receipt_clears_only_a_missed_send_notice() {
        for notice in [NOT_SENT, PARTLY_SENT] {
            assert!(ack_clears(Some(notice), Delivery::Delivered));
            assert!(ack_clears(Some(notice), Delivery::Read));
            assert!(!ack_clears(Some(notice), Delivery::Queued));
            assert!(!ack_clears(Some(notice), Delivery::Failed));
        }
        assert!(!ack_clears(Some("Bluetooth is off"), Delivery::Delivered));
        assert!(!ack_clears(None, Delivery::Delivered));
    }
}
