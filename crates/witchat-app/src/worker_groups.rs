//! Groups in the worker: `/group` commands from the GUI, and the core's
//! group events turned into GUI events. The book is sealed to disk on every
//! change (see `group_file`).

use crate::commands::GroupCommand;
use crate::mesh_worker::{UiEvent, Worker};
use crate::nostr_link::GroupResult;
use witchat_core::group::{GroupBook, GroupError};
use witchat_core::router::Ingest;
use witchat_core::{MeshEvent, MeshRouter};
use witchat_nostr::embedded::Carried;
use witchat_nostr::InboundDm;
use witchat_protocol::group::GroupId;
use witchat_protocol::hexutil;

/// What the GUI shows of one group: no keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupSummary {
    /// Group id, hex.
    pub id: String,
    pub name: String,
    pub members: Vec<MemberSummary>,
    /// We created it.
    pub mine: bool,
    /// We may invite and remove.
    pub admin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberSummary {
    pub nickname: String,
    /// Noise fingerprint, hex.
    pub fingerprint: String,
    pub creator: bool,
    pub admin: bool,
}

/// `me` is our Noise fingerprint in hex.
pub fn summaries(book: &GroupBook, me: &str) -> Vec<GroupSummary> {
    let mut list: Vec<GroupSummary> = book
        .groups()
        .iter()
        .map(|g| {
            let admins = g.all_admins();
            let members = g
                .members
                .iter()
                .map(|m| MemberSummary {
                    nickname: m.nickname.clone(),
                    fingerprint: hexutil::encode(&m.fingerprint),
                    creator: m.fingerprint == g.creator,
                    admin: admins.contains(&m.fingerprint),
                })
                .collect::<Vec<_>>();
            let admin = members.iter().any(|m| m.admin && m.fingerprint == me);
            GroupSummary {
                id: hexutil::encode(&g.group_id),
                name: g.name.clone(),
                mine: hexutil::encode(&g.creator) == me,
                admin,
                members,
            }
        })
        .collect();
    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
    list
}

/// iOS `removeMember`: the roster nickname, case ignored; the first match.
pub fn member_by_nickname<'a>(group: &'a GroupSummary, nickname: &str) -> Option<&'a MemberSummary> {
    let nickname = nickname.trim().trim_start_matches('@');
    group.members.iter().find(|m| m.nickname.to_lowercase() == nickname.to_lowercase())
}

/// The Nostr half of our group binding: the key Nostr DMs use, derived
/// from the identity, signed for our group signing key.
fn binding_half(router: &MeshRouter) -> ([u8; 32], [u8; 64]) {
    let secret = zeroize::Zeroizing::new(router.identity.noise_secret_bytes());
    let keys = witchat_nostr::derive_keys(&secret);
    let signing = router.identity.signing_public();
    witchat_nostr::group_binding_half(&keys, |pubkey| witchat_crypto::group_nostr::schnorr_digest(&signing, pubkey))
}

fn group_id(hex: &str) -> Result<GroupId, GroupError> {
    hexutil::decode(hex).ok().and_then(|b| b.try_into().ok()).ok_or(GroupError::UnknownGroup)
}

impl Worker {
    /// Load the sealed book (groups stay off without a keystore) and show it.
    /// With groups on, our messages carry our Nostr key from here on, and
    /// our roster entries take it (saved when that changed the book).
    pub(crate) fn load_groups(&mut self) {
        self.group_file.load_into(&mut self.router);
        if self.router.groups_enabled() {
            let (pubkey, signature) = binding_half(&self.router);
            match self.router.set_group_nostr(pubkey, signature) {
                Ok(out) => out.events.into_iter().for_each(|e| {
                    self.on_group_event(e);
                }),
                Err(err) => tracing::warn!(%err, "groups: our Nostr binding was refused"),
            }
        }
        self.show_groups(&self.router.group_book().clone());
    }

    fn show_groups(&self, book: &GroupBook) {
        let list = summaries(book, &self.router.local_fingerprint());
        crate::mesh_worker::send(&self.evt_tx, UiEvent::Groups { enabled: self.router.groups_enabled(), list });
    }

    /// The core's group events. Returns the event back when it is not one.
    pub(crate) fn on_group_event(&mut self, event: MeshEvent) -> Option<MeshEvent> {
        let ui = match event {
            MeshEvent::Groups(book) => {
                self.group_file.save(&book);
                self.show_groups(&book);
                return None;
            }
            MeshEvent::GroupMessage { group_id, line } => {
                UiEvent::GroupLine { group: hexutil::encode(&group_id), line }
            }
            MeshEvent::GroupJoined { group_id, name, inviter } => {
                tracing::info!(group = %short(&group_id), "groups: added to a group");
                UiEvent::GroupJoined { group: hexutil::encode(&group_id), name, inviter }
            }
            MeshEvent::GroupRemoved { group_id, name } => {
                tracing::info!(group = %short(&group_id), "groups: removed from a group");
                UiEvent::GroupRemoved { group: hexutil::encode(&group_id), name }
            }
            MeshEvent::GroupUndelivered { group_id, .. } => {
                tracing::info!(group = %short(&group_id), "groups: a message reached nobody");
                let text = "a message was not delivered: nobody was in range and no relay took it".into();
                UiEvent::GroupNotice { group: Some(hexutil::encode(&group_id)), text }
            }
            other => return Some(other),
        };
        crate::mesh_worker::send(&self.evt_tx, ui);
        None
    }

    pub(crate) fn handle_group(&mut self, cmd: GroupCommand) {
        let group = cmd.group().map(str::to_string);
        match self.run_group(cmd) {
            Ok(()) => self.flush_groups(),
            Err(err) => crate::mesh_worker::send(&self.evt_tx, UiEvent::GroupNotice { group, text: err }),
        }
    }

    /// Send what groups owe, over the mesh and (with a relay up) Nostr.
    pub(crate) fn flush_groups(&mut self) {
        let out = self.router.flush_group_nostr(self.group_relay_up);
        self.apply_ingest(out);
    }

    /// Every 15 s: learn whether a relay is up, then flush groups and the
    /// gateway's held deposits (iOS flushes on relay reconnect; here that
    /// waits for the next tick).
    pub(crate) async fn tick_relays(&mut self) {
        let gateway = self.gateway.policy.is_enabled();
        if !self.router.groups_enabled() && !gateway {
            return;
        }
        let was_up = std::mem::replace(&mut self.group_relay_up, self.nostr.relay_up().await);
        if was_up != self.group_relay_up {
            self.courier_refresh();
        }
        if self.router.groups_enabled() {
            self.flush_groups();
        }
        if gateway {
            self.flush_gateway();
        }
    }

    pub(crate) fn on_group_result(&mut self, result: GroupResult) {
        self.group_relay_up = result.relay_up;
        let out = self.router.group_nostr_result(result.receipt, result.accepted, result.relay_up);
        self.apply_ingest(out);
    }

    /// A gift wrap from the DM relays: group traffic goes to the core (from
    /// anyone; the core checks rosters), DMs to the Nostr link. Returns the
    /// id a DM receipt acknowledges.
    pub(crate) fn on_nostr_inbound(&mut self, dm: InboundDm) -> Option<String> {
        let Carried::Group(packet) = &dm.payload else {
            return self.nostr.on_inbound(dm);
        };
        let sender = hexutil::decode(&dm.sender_hex).ok().and_then(|b| <[u8; 32]>::try_from(b).ok())?;
        let out = self.router.ingest_group_nostr(sender, packet);
        self.apply_ingest(out);
        None
    }

    /// Favorites' Nostr keys route group sends and name Nostr senders.
    pub(crate) fn sync_group_contacts(&mut self) {
        self.router.set_group_nostr_contacts(self.nostr.group_contacts());
    }

    fn run_group(&mut self, cmd: GroupCommand) -> Result<(), String> {
        match cmd {
            GroupCommand::Create(name) => {
                let (gid, ingest) = self.router.create_group(&name).map_err(|e| e.to_string())?;
                self.apply_ingest(ingest);
                let name = self.router.group_book().group(&gid).map(|g| g.name.clone()).unwrap_or(name);
                crate::mesh_worker::send(&self.evt_tx, UiEvent::GroupCreated { group: hexutil::encode(&gid), name });
            }
            GroupCommand::Invite { group, who } => {
                let peer = crate::worker_commands::resolve_peer(&self.router, who.trim().trim_start_matches('@'))
                    .ok_or_else(|| {
                        format!("{who} names nobody in range, or more than one person: use name#abcd from the people list, or their peer id")
                    })?;
                let ingest = self.router.invite_to_group(&group_id(&group).map_err(|e| e.to_string())?, &peer);
                let fingerprint = self.router.peer_fingerprint(&peer);
                let nickname = self.router.peers.get(&peer).map(|p| p.nickname.as_str());
                let name = invitee_name(nickname, &who);
                self.applied(&group, ingest, invited_notice(&name, fingerprint.as_deref()))?;
            }
            GroupCommand::Remove { group, fingerprint, who } => {
                let fp = hexutil::decode(&fingerprint)
                    .ok()
                    .and_then(|b| b.try_into().ok())
                    .ok_or_else(|| format!("{who} is not in this group"))?;
                let ingest = self.router.remove_from_group(&group_id(&group).map_err(|e| e.to_string())?, &fp);
                self.applied(&group, ingest, format!("removed {who}"))?;
            }
            GroupCommand::Leave(group) => {
                let ingest = self.router.leave_group(&group_id(&group).map_err(|e| e.to_string())?);
                self.apply_ingest(ingest.map_err(|e| e.to_string())?);
            }
            GroupCommand::Send { group, text } => {
                let gid = group_id(&group).map_err(|e| e.to_string())?;
                let (packet, line) = self.router.send_group_message(&gid, &text).map_err(|e| e.to_string())?;
                self.out.send_reported(&packet);
                crate::mesh_worker::send(&self.evt_tx, UiEvent::GroupLine { group, line });
            }
        }
        Ok(())
    }

    fn applied(&mut self, group: &str, ingest: Result<Ingest, GroupError>, done: String) -> Result<(), String> {
        self.apply_ingest(ingest.map_err(|e| e.to_string())?);
        crate::mesh_worker::send(&self.evt_tx, UiEvent::GroupNotice { group: Some(group.to_string()), text: done });
        Ok(())
    }
}

/// First 4 bytes of a group id, for logs.
fn short(id: &GroupId) -> String {
    hexutil::encode(&id[..4])
}

/// The invite notice names the start of the fingerprint the token resolved
/// to, so a nickname that matched the wrong person shows at once (scan
/// finding F6). The invite itself pins that fingerprint, as on iOS.
/// Who the notice names: the nickname the invited peer announces (trimmed),
/// not the token typed, which may be a peer id or carry an `@`; the token
/// only when the peer has no usable nickname.
fn invitee_name(nickname: Option<&str>, typed: &str) -> String {
    match nickname.map(str::trim).filter(|n| !n.is_empty()) {
        Some(nick) => nick.to_string(),
        None => typed.trim().trim_start_matches('@').to_string(),
    }
}

fn invited_notice(who: &str, fingerprint: Option<&str>) -> String {
    match fingerprint.map(witchat_protocol::format_fingerprint).and_then(|f| f.get(..9).map(str::to_string)) {
        Some(short) => format!("invited {who} ({short}…)"),
        None => format!("invited {who}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use witchat_crypto::Identity;

    #[test]
    fn our_binding_names_the_dm_key_and_the_core_accepts_it() {
        let mut router = MeshRouter::new(Identity::generate("me"));
        router.enable_groups(GroupBook::default());
        let gid = router.create_group("crew").unwrap().0;
        let (pubkey, signature) = binding_half(&router);
        let dm_key = witchat_nostr::derive_keys(&router.identity.noise_secret_bytes()).public_key().to_bytes();
        assert_eq!(pubkey, dm_key);
        assert!(router.set_group_nostr(pubkey, signature).is_ok());
        let me = router.group_book().group(&gid).unwrap().members[0].nostr_pubkey;
        assert_eq!(me, Some(pubkey));
    }

    #[test]
    fn the_invite_notice_names_the_peer_it_matched_not_the_token() {
        assert_eq!(invitee_name(Some("anon "), "9ca97508810e5b13"), "anon");
        assert_eq!(invitee_name(Some("bob"), "@bob#1122"), "bob");
        assert_eq!(invitee_name(Some("  "), " @bob "), "bob", "no usable nickname");
        assert_eq!(invitee_name(None, "@bob"), "bob");
    }

    #[test]
    fn the_invite_notice_shows_the_start_of_the_fingerprint() {
        let fp = "ab12cd34".to_string() + &"0".repeat(56);
        assert_eq!(invited_notice("bob", Some(&fp)), "invited bob (AB12 CD34…)");
        assert_eq!(invited_notice("bob", Some("ab12")), "invited bob", "too short to be one");
        assert_eq!(invited_notice("bob", None), "invited bob");
    }

    #[test]
    fn summaries_mark_our_role_and_sort_by_name() {
        let mut router = MeshRouter::new(Identity::generate("me"));
        router.enable_groups(GroupBook::default());
        router.create_group("zeta").unwrap();
        router.create_group("Alpha").unwrap();
        let me = router.local_fingerprint();
        let list = summaries(router.group_book(), &me);
        assert_eq!(list.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Alpha", "zeta"]);
        assert!(list[0].mine && list[0].admin);
        assert_eq!(list[0].members.len(), 1);
        assert!(list[0].members[0].creator && list[0].members[0].fingerprint == me);
        let other = summaries(router.group_book(), &"00".repeat(32));
        assert!(!other[0].mine && !other[0].admin, "someone else's view");
    }

    #[test]
    fn a_co_admin_member_sees_the_creator_and_its_own_role() {
        use witchat_core::group::Group;
        use witchat_protocol::group::GroupMember;
        let member = |seed: u8, nick: &str| GroupMember {
            fingerprint: [seed; 32],
            signing_key: [seed; 32],
            nickname: nick.into(),
            nostr_pubkey: None,
        };
        let (alice, bob, carol) = (member(1, "alice"), member(2, "bob"), member(3, "carol"));
        let group =
            Group::new([9; 16], "crew".into(), 3, vec![alice, bob, carol], [1; 32], vec![[1; 32], [2; 32]], false);
        let mut book = GroupBook::default();
        assert!(book.upsert(group, [7; 32]));
        let bob_view = &summaries(&book, &"02".repeat(32))[0];
        let roles: Vec<(bool, bool)> = bob_view.members.iter().map(|m| (m.creator, m.admin)).collect();
        assert_eq!(roles, [(true, true), (false, true), (false, false)]);
        assert!(bob_view.admin && !bob_view.mine, "a co-admin, not the creator");
        assert!(!summaries(&book, &"03".repeat(32))[0].admin, "carol is a plain member");
    }

    #[test]
    fn removal_finds_a_member_by_nickname_case_ignored() {
        let member = |nick: &str, fp: &str| MemberSummary {
            nickname: nick.into(),
            fingerprint: fp.into(),
            creator: false,
            admin: false,
        };
        let group = GroupSummary {
            id: "00".into(),
            name: "crew".into(),
            members: vec![member("Bob", "b1"), member("bob", "b2")],
            mine: true,
            admin: true,
        };
        assert_eq!(member_by_nickname(&group, "@BOB").map(|m| m.fingerprint.as_str()), Some("b1"));
        assert!(member_by_nickname(&group, "carol").is_none());
    }
}
