//! Right-click menus on sidebar rows (iOS `.contextMenu` on its lists),
//! floating at the pointer ([`super::float_menu`]). Every action here
//! already exists elsewhere in witchat; the menu only saves the clicks.
//! A step that cannot be undone asks first, in the menu itself, as iOS
//! asks in an alert.

use super::{cards, float_menu, App, Message};
use crate::inbox::Conversation;
use crate::social_local::group_key;
use crate::theme;
use iced::widget::{container, text};
use iced::{Element, Point, Size, Task};

/// The row a menu belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Target {
    /// A person, by peer id.
    Person(String),
    /// A private group, by id.
    Group(String),
    /// A location channel, by geohash.
    Channel(String),
}

/// One menu entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Message,
    Fingerprint,
    Pin,
    Unpin,
    MarkUnread,
    MarkRead,
    Mute,
    Unmute,
    Block,
    Unblock,
    Open,
    Leave,
    CopyInvite,
    Bookmark,
    Unbookmark,
    LeaveChannel,
}

#[derive(Debug, Clone)]
pub(super) enum MenuMsg {
    /// Any right-press, where it happened in the window.
    Pointer(Point),
    /// A right-click on a row: open its menu at the last pointer.
    Open(Target),
    Close,
    /// An entry was picked: done at once, or asked about first.
    Pick(Target, Action),
    /// The question's yes.
    Confirm(Target, Action),
}

/// The open menu: whose it is, where it was asked for, and the step
/// waiting for a yes, if any.
#[derive(Debug, Clone)]
pub(super) struct OpenMenu {
    target: Target,
    at: Point,
    asking: Option<Action>,
}

/// What the menu knows about a person.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct PersonState {
    /// The fingerprint is known (the peer has announced).
    pub known: bool,
    pub pinned: bool,
    /// Unread lines, or marked unread by hand.
    pub unread: bool,
    pub muted: bool,
    pub blocked: bool,
}

/// A person's menu: iOS v2.2.2 `MeshPeerList` (direct message, show
/// fingerprint, block or unblock) with its inbox's pin and mute, in the
/// inbox's order, and its mark read or unread; mute keys on the same
/// fingerprint as the contact card's. Fingerprint, pin, mute and block
/// need the fingerprint, which a peer only has once it has announced.
pub(super) fn person_actions(state: PersonState) -> Vec<Action> {
    let mark = mark_action(state.unread);
    if !state.known {
        return vec![Action::Message, mark];
    }
    let mut actions = vec![Action::Message, Action::Fingerprint];
    actions.push(if state.pinned { Action::Unpin } else { Action::Pin });
    actions.push(mark);
    actions.push(if state.muted { Action::Unmute } else { Action::Mute });
    actions.push(if state.blocked { Action::Unblock } else { Action::Block });
    actions
}

/// What the menu knows about a group: pinned, unread, muted.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct GroupState {
    pub pinned: bool,
    pub unread: bool,
    pub muted: bool,
}

/// A group's menu: open it, pin, mark, mute, or leave (iOS v2.2.2
/// `ChatsInboxView` "Pin", "Mark as Unread", "Mute" and "Leave Group").
pub(super) fn group_actions(state: GroupState) -> Vec<Action> {
    let pin = if state.pinned { Action::Unpin } else { Action::Pin };
    let mute = if state.muted { Action::Unmute } else { Action::Mute };
    vec![Action::Open, pin, mark_action(state.unread), mute, Action::Leave]
}

/// iOS shows "Mark as Read" on an unread chat, else "Mark as Unread".
fn mark_action(unread: bool) -> Action {
    if unread {
        Action::MarkRead
    } else {
        Action::MarkUnread
    }
}

/// A location channel's menu: open it, iOS's "share channel" (here a
/// copied invite), and witchat's own bookmark and leave.
pub(super) fn channel_actions(bookmarked: bool) -> Vec<Action> {
    let bookmark = if bookmarked { Action::Unbookmark } else { Action::Bookmark };
    vec![Action::Open, Action::CopyInvite, bookmark, Action::LeaveChannel]
}

/// iOS `ChannelShare.precisionWarningMinimumLength`: a neighborhood cell
/// (6 characters) or finer is a small area.
const PRECISE_CELL: usize = 6;

/// iOS `ChannelShare.appStoreURL`, which its invite carries.
const APP_STORE_URL: &str = "https://apps.apple.com/us/app/bitchat-mesh/id6748219622";

/// iOS `ChannelShare.payload`: an invite to the channel, never "I am here".
fn invite(cell: &str) -> String {
    let cell = cell.to_lowercase();
    format!(
        "join the #{cell} channel on bitchat: bitchat://geohash/{cell} — new to bitchat? get it at {APP_STORE_URL} then type #{cell} under location channels."
    )
}

/// Steps iOS confirms first: block, leaving a group ("Leave this
/// group?"), and sharing a small area ("Share a precise location
/// channel?").
fn asks_first(action: Action, target: &Target) -> bool {
    match (action, target) {
        (Action::Block | Action::Leave, _) => true,
        (Action::CopyInvite, Target::Channel(cell)) => cell.chars().count() >= PRECISE_CELL,
        _ => false,
    }
}

/// Shown in red, as iOS gives block and leave the destructive role.
fn is_danger(action: Action) -> bool {
    matches!(action, Action::Block | Action::Leave)
}

fn label(action: Action) -> &'static str {
    match action {
        Action::Message => "message",
        Action::Fingerprint => "fingerprint",
        Action::Pin => "pin",
        Action::Unpin => "unpin",
        Action::MarkUnread => "mark as unread",
        Action::MarkRead => "mark as read",
        Action::Mute => "mute notifications",
        Action::Unmute => "unmute notifications",
        Action::Block => "block…",
        Action::Unblock => "unblock",
        Action::Open => "open",
        Action::Leave => "leave group…",
        Action::CopyInvite => "copy invite",
        Action::Bookmark => "bookmark",
        Action::Unbookmark => "remove bookmark",
        Action::LeaveChannel => "leave channel",
    }
}

/// The question and its yes, for a step that asks first.
fn question(action: Action, name: &str) -> (String, &'static str) {
    match action {
        Action::Leave => (format!("leave {name}?"), "leave"),
        Action::CopyInvite => {
            (format!("{name} is a small area: an invite shows interest in that place. copy it?"), "copy anyway")
        }
        _ => (format!("block {name}?"), "block"),
    }
}

/// What an action does once its row is open (it always opens the row's
/// chat first).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Effect {
    /// Opening the chat is all.
    Nothing,
    /// Open the contact card with the fingerprints unfolded.
    Fingerprints,
    /// Pin or unpin the row.
    TogglePin,
    /// Mark the chat unread (`true`) or read.
    Mark(bool),
    /// Mute or unmute the chat's notifications.
    ToggleMute,
    /// Block (`true`) or unblock the person.
    Block(bool),
    /// `/group leave` on the group.
    LeaveGroup,
    /// Put the channel's invite on the clipboard.
    CopyInvite,
    /// Bookmark or unbookmark the channel.
    ToggleBookmark,
    /// Leave the channel and forget it.
    LeaveChannel,
}

/// Whether the action opens the row's chat first. Pinning, marking (opening
/// would mark it read), muting, and copying, bookmarking and leaving a
/// channel, leave the open chat alone.
fn opens_chat(effect: Effect) -> bool {
    matches!(effect, Effect::Nothing | Effect::Fingerprints | Effect::Block(_) | Effect::LeaveGroup)
}

fn effect(action: Action) -> Effect {
    match action {
        Action::Fingerprint => Effect::Fingerprints,
        Action::Pin | Action::Unpin => Effect::TogglePin,
        Action::MarkUnread => Effect::Mark(true),
        Action::MarkRead => Effect::Mark(false),
        Action::Mute | Action::Unmute => Effect::ToggleMute,
        Action::Block => Effect::Block(true),
        Action::Unblock => Effect::Block(false),
        Action::Leave => Effect::LeaveGroup,
        Action::CopyInvite => Effect::CopyInvite,
        Action::Bookmark | Action::Unbookmark => Effect::ToggleBookmark,
        Action::LeaveChannel => Effect::LeaveChannel,
        Action::Message | Action::Open => Effect::Nothing,
    }
}

/// The key a row's pin and mute are kept under: a person by
/// `fingerprint`, a group by [`group_key`]; a channel has neither.
fn chat_key_for(target: &Target, fingerprint: Option<String>) -> Option<String> {
    match target {
        Target::Person(_) => fingerprint,
        Target::Group(id) => Some(group_key(id)),
        Target::Channel(_) => None,
    }
}

/// The chat a row opens.
fn conversation(target: &Target) -> Conversation {
    match target {
        Target::Person(id) => Conversation::Dm(id.clone()),
        Target::Group(id) => Conversation::Group(id.clone()),
        Target::Channel(cell) => Conversation::Geo(cell.clone()),
    }
}

/// What a pick does: ask first, or act now.
fn on_pick(action: Action, target: &Target) -> Option<Action> {
    asks_first(action, target).then_some(action)
}

impl App {
    pub(super) fn on_side_menu(&mut self, msg: MenuMsg) -> Task<Message> {
        match msg {
            MenuMsg::Pointer(at) => self.pointer = at,
            MenuMsg::Open(target) => self.side_menu = Some(OpenMenu { target, at: self.pointer, asking: None }),
            MenuMsg::Close => self.side_menu = None,
            MenuMsg::Pick(target, action) => match (on_pick(action, &target), self.side_menu.as_mut()) {
                (Some(ask), Some(open)) => open.asking = Some(ask),
                _ => return self.act(target, action),
            },
            MenuMsg::Confirm(target, action) => return self.act(target, action),
        }
        Task::none()
    }

    fn act(&mut self, target: Target, action: Action) -> Task<Message> {
        self.side_menu = None;
        let effect = effect(action);
        let key = self.chat_key(&target);
        let conv = conversation(&target);
        if opens_chat(effect) {
            self.select(conv.clone());
        }
        let cell = match target {
            Target::Channel(cell) => cell,
            _ => String::new(),
        };
        match effect {
            Effect::Nothing => {}
            Effect::Fingerprints => self.open_card(true),
            Effect::TogglePin => {
                if let Some(key) = key {
                    self.social.toggle_pinned(&key);
                    self.save_social();
                }
            }
            Effect::ToggleMute => {
                if let Some(key) = key {
                    self.social.toggle_muted(&key);
                    self.save_social();
                }
            }
            Effect::Mark(true) => self.inbox.mark_unread(&conv),
            Effect::Mark(false) => self.inbox.open(&conv),
            Effect::Block(on) => self.block("", on),
            Effect::LeaveGroup => self.run_group("leave"),
            Effect::CopyInvite => {
                self.status = format!("invite to #{cell} copied");
                return iced::clipboard::write(invite(&cell));
            }
            Effect::ToggleBookmark => return self.on_location(super::location::LocMsg::Bookmark(cell)),
            Effect::LeaveChannel => self.leave_geo(&cell),
        }
        Task::none()
    }

    fn actions(&self, target: &Target) -> Vec<Action> {
        match target {
            Target::Person(id) => {
                let fingerprint = self.fingerprint_of(id);
                let fp = fingerprint.as_deref();
                person_actions(PersonState {
                    known: fp.is_some(),
                    pinned: fp.is_some_and(|fp| self.social.is_pinned(fp)),
                    unread: self.inbox.is_unread(&conversation(target)),
                    muted: fp.is_some_and(|fp| self.social.is_muted(fp)),
                    blocked: fp.is_some_and(|fp| self.social.is_blocked(fp)),
                })
            }
            Target::Group(id) => {
                let key = group_key(id);
                group_actions(GroupState {
                    pinned: self.social.is_pinned(&key),
                    unread: self.inbox.is_unread(&conversation(target)),
                    muted: self.social.is_muted(&key),
                })
            }
            Target::Channel(cell) => channel_actions(self.social.bookmarks.contains(cell)),
        }
    }

    /// The row's key in `Social::pinned` and `Social::muted`; a channel
    /// has none, and a person none until announced.
    fn chat_key(&self, target: &Target) -> Option<String> {
        let fingerprint = match target {
            Target::Person(id) => self.fingerprint_of(id),
            _ => None,
        };
        chat_key_for(target, fingerprint)
    }

    fn target_name(&self, target: &Target) -> String {
        match target {
            Target::Person(id) => self.display_name(id),
            Target::Group(id) => self.group_name(id),
            Target::Channel(cell) => format!("#{cell}"),
        }
    }

    /// The menu's rows: its entries, or the question and its answers.
    fn menu_rows(&self, open: &OpenMenu) -> Vec<Element<'_, Message>> {
        let target = &open.target;
        if let Some(action) = open.asking {
            let (ask, yes) = question(action, &self.target_name(target));
            return vec![
                container(text(ask).size(13).color(theme::p().alert)).padding([6, 8]).into(),
                cards::action_row(yes, true, Message::SideMenu(MenuMsg::Confirm(target.clone(), action))),
                cards::action_row("cancel", false, Message::SideMenu(MenuMsg::Close)),
            ];
        }
        self.actions(target)
            .into_iter()
            .map(|action| {
                let press = Message::SideMenu(MenuMsg::Pick(target.clone(), action));
                cards::action_row(label(action), is_danger(action), press)
            })
            .collect()
    }

    /// `base` with the open menu floating over it, if one is open.
    pub(super) fn with_side_menu<'a>(&'a self, base: Element<'a, Message>, window: Size) -> Element<'a, Message> {
        let Some(open) = &self.side_menu else { return base };
        let rows = self.menu_rows(open);
        let corner = float_menu::place(open.at, window, rows.len());
        float_menu::layer(base, rows, corner, Message::SideMenu(MenuMsg::Close))
    }
}

#[cfg(test)]
#[path = "side_menu_tests.rs"]
mod tests;
