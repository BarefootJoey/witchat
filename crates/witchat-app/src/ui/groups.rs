//! Private groups in the GUI: the sidebar section, the open group's members,
//! `/group` (as iOS: create and list anywhere; invite, remove and leave in
//! the open group), and the worker's group events.

use super::{App, Message};
use crate::commands::GroupCommand;
use crate::inbox::Conversation;
use crate::mesh_worker::{Command, UiEvent};
use crate::theme;
use crate::worker_groups::{member_by_nickname, GroupSummary};
use iced::widget::text;
use iced::Element;
use witchat_core::ChatLine;
use witchat_protocol::group::MAX_MEMBERS;

const NO_KEYSTORE: &str = "groups need an OS keystore to keep their keys (Windows DPAPI or a session keyring)";
const USAGE: &str = "usage: /group create <name> | invite <nick> | remove <nick> | leave | list";

#[derive(Default)]
pub(super) struct GroupsState {
    /// False until the worker says groups are on (never without a keystore).
    pub enabled: bool,
    pub list: Vec<GroupSummary>,
}

impl App {
    pub(super) fn group(&self, id: &str) -> Option<&GroupSummary> {
        self.groups.list.iter().find(|g| g.id == id)
    }

    /// The group's name, or a short id for a group we no longer hold.
    pub(super) fn group_name(&self, id: &str) -> String {
        self.group(id).map_or_else(|| format!("group {}", id.get(..8).unwrap_or(id)), |g| g.name.clone())
    }

    /// One row per group, for the sidebar.
    pub(super) fn group_convs(&self) -> Vec<Conversation> {
        self.groups.list.iter().map(|g| Conversation::Group(g.id.clone())).collect()
    }

    /// The open group's roster, under its sidebar row.
    pub(super) fn group_member_rows(&self, id: &str) -> Vec<Element<'_, Message>> {
        let Some(group) = self.group(id) else { return Vec::new() };
        group
            .members
            .iter()
            .map(|m| {
                let me = m.fingerprint == self.fingerprint;
                let role = match (m.creator, m.admin) {
                    (true, _) => " · creator",
                    (false, true) => " · admin",
                    _ => "",
                };
                let name = if me { format!("  {} (you){role}", m.nickname) } else { format!("  {}{role}", m.nickname) };
                let color = if me { theme::p().orange } else { theme::peer_color(&m.fingerprint) };
                text(name).size(12).color(color).into()
            })
            .collect()
    }

    /// `private group · 3/64 members`, for the thread header.
    pub(super) fn group_kind(&self, id: &str) -> String {
        match self.group(id) {
            Some(g) => format!("private group · {}/{MAX_MEMBERS} members · bluetooth mesh", g.members.len()),
            None => "private group · you are no longer a member".into(),
        }
    }

    /// `/group …`. Replies land in the open conversation.
    pub(super) fn run_group(&mut self, arg: &str) {
        let open = self.open_group();
        match plan(arg, self.groups.enabled, open.as_ref()) {
            Ok(Plan::List) => {
                let conv = self.selected.clone();
                let text = list_text(&self.groups.list, self.groups.enabled);
                self.inbox.push_system(&conv, text);
            }
            Ok(Plan::Send(cmd)) => {
                if let (GroupCommand::Leave(id), Some(group)) = (&cmd, &open) {
                    self.forget_group(id, format!("left {}", group.name));
                }
                self.send(Command::Group(cmd));
            }
            Err(err) => self.set_error(err),
        }
    }

    pub(super) fn open_group(&self) -> Option<GroupSummary> {
        match &self.selected {
            Conversation::Group(id) => self.group(id).cloned(),
            _ => None,
        }
    }

    /// Drop the thread, and leave it if it is open. iOS closes the chat.
    fn forget_group(&mut self, id: &str, note: String) {
        let conv = Conversation::Group(id.to_string());
        self.inbox.clear(&conv);
        if self.selected == conv {
            self.select(Conversation::Mesh);
        }
        self.status = note;
    }

    /// Group events from the worker.
    pub(super) fn apply_group(&mut self, event: UiEvent) {
        match event {
            UiEvent::Groups { enabled, list } => {
                self.groups = GroupsState { enabled, list };
            }
            UiEvent::GroupLine { group, line } => self.on_group_line(group, line),
            UiEvent::GroupCreated { group, name } => {
                let conv = Conversation::Group(group);
                self.inbox.push_system(&conv, format!("created {name}; add people in range with /group invite <nick>"));
                self.select(conv);
            }
            UiEvent::GroupJoined { group, name, inviter } => {
                let conv = Conversation::Group(group);
                let note = format!("{inviter} added you to {name}");
                self.alert(conv.clone(), note.clone());
                self.inbox.push_notice(&conv, note, &self.selected);
            }
            UiEvent::GroupRemoved { group, name } => self.forget_group(&group, format!("removed from {name}")),
            UiEvent::GroupNotice { group: Some(group), text } => {
                self.inbox.push_system(&Conversation::Group(group), text)
            }
            UiEvent::GroupNotice { group: None, text } => self.set_error(text),
            other => tracing::debug!(?other, "groups: not a group event"),
        }
    }

    fn on_group_line(&mut self, group: String, mut line: ChatLine) {
        super::remote_media::hide_remote_media(&mut line);
        let name = self.group_name(&group);
        let conv = Conversation::Group(group);
        if !line.is_self {
            self.alert(conv.clone(), format!("{} in {name}", line.from));
        }
        self.inbox.push_in(conv, line, &self.selected);
    }
}

enum Plan {
    List,
    Send(GroupCommand),
}

/// What `/group <arg>` does, given whether groups are on and the open group.
fn plan(arg: &str, enabled: bool, open: Option<&GroupSummary>) -> Result<Plan, String> {
    let arg = arg.trim();
    let (sub, rest) = arg.split_once(' ').map_or((arg, ""), |(s, r)| (s, r.trim()));
    if sub == "list" || sub.is_empty() {
        return Ok(Plan::List);
    }
    if !enabled {
        return Err(NO_KEYSTORE.into());
    }
    if sub == "create" {
        if rest.is_empty() {
            return Err("usage: /group create <name>".into());
        }
        return Ok(Plan::Send(GroupCommand::Create(rest.into())));
    }
    if !matches!(sub, "invite" | "remove" | "leave") {
        return Err(USAGE.into());
    }
    let Some(group) = open else {
        return Err(format!("/group {sub} works inside a group; open one first"));
    };
    let cmd = match sub {
        "leave" => GroupCommand::Leave(group.id.clone()),
        _ if rest.is_empty() => return Err(format!("usage: /group {sub} <nick>")),
        "invite" => GroupCommand::Invite { group: group.id.clone(), who: rest.into() },
        _ => {
            let m =
                member_by_nickname(group, rest).ok_or_else(|| format!("nobody called {rest} is in {}", group.name))?;
            GroupCommand::Remove {
                group: group.id.clone(),
                fingerprint: m.fingerprint.clone(),
                who: m.nickname.clone(),
            }
        }
    };
    Ok(Plan::Send(cmd))
}

/// iOS `listGroups`: `#name (creator) — 3/64`.
fn list_text(list: &[GroupSummary], enabled: bool) -> String {
    if !enabled {
        return NO_KEYSTORE.into();
    }
    if list.is_empty() {
        return "you are in no groups; start one with /group create <name>".into();
    }
    let lines: Vec<String> = list
        .iter()
        .map(|g| {
            let role = if g.mine { " (creator)" } else { "" };
            format!("#{}{role} — {}/{MAX_MEMBERS}", g.name, g.members.len())
        })
        .collect();
    format!("your groups:\n{}", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(name: &str, mine: bool, members: usize) -> GroupSummary {
        let member = |i: usize| crate::worker_groups::MemberSummary {
            nickname: format!("m{i}"),
            fingerprint: format!("{i:02}"),
            creator: i == 0,
            admin: i == 0,
        };
        GroupSummary {
            id: name.into(),
            name: name.into(),
            members: (0..members).map(member).collect(),
            mine,
            admin: mine,
        }
    }

    fn sent(arg: &str, open: Option<&GroupSummary>) -> GroupCommand {
        match plan(arg, true, open) {
            Ok(Plan::Send(cmd)) => cmd,
            Ok(Plan::List) => panic!("{arg}: listed"),
            Err(err) => panic!("{arg}: {err}"),
        }
    }

    fn refused(arg: &str, enabled: bool, open: Option<&GroupSummary>) -> String {
        match plan(arg, enabled, open) {
            Err(err) => err,
            Ok(_) => panic!("{arg}: accepted"),
        }
    }

    #[test]
    fn group_commands_plan_like_ios() {
        let crew = group("crew", true, 2);
        assert!(matches!(plan("", false, None), Ok(Plan::List)), "list works without a keystore");
        assert!(matches!(plan("list", true, None), Ok(Plan::List)));
        assert!(matches!(sent("create  the band ", None), GroupCommand::Create(n) if n == "the band"));
        assert_eq!(refused("create the band", false, None), NO_KEYSTORE);
        assert_eq!(refused("create", true, None), "usage: /group create <name>");
        assert!(
            matches!(sent("invite @bob", Some(&crew)), GroupCommand::Invite { group, who } if group == "crew" && who == "@bob")
        );
        assert!(refused("invite bob", true, None).contains("open one first"));
        assert_eq!(refused("invite", true, Some(&crew)), "usage: /group invite <nick>");
        assert!(
            matches!(sent("remove M1", Some(&crew)), GroupCommand::Remove { fingerprint, who, .. } if fingerprint == "01" && who == "m1")
        );
        assert_eq!(refused("remove carol", true, Some(&crew)), "nobody called carol is in crew");
        assert_eq!(refused("remove", true, Some(&crew)), "usage: /group remove <nick>");
        assert!(matches!(sent("leave", Some(&crew)), GroupCommand::Leave(id) if id == "crew"));
        assert_eq!(refused("rename x", true, Some(&crew)), USAGE);
    }

    #[test]
    fn the_list_reads_like_ios() {
        let text = list_text(&[group("crew", true, 3), group("band", false, 2)], true);
        assert_eq!(text, "your groups:\n#crew (creator) — 3/64\n#band — 2/64");
        assert!(list_text(&[], true).contains("no groups"));
        assert_eq!(list_text(&[group("crew", true, 1)], false), NO_KEYSTORE, "off without a keystore");
    }
}
