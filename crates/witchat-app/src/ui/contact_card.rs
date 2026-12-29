//! The contact card, a details pane right of a private chat (iOS 2.2.2
//! `ContactDetailSheet`, as a Windows side pane so the chat stays in
//! view): who they are and how to reach them, their Nostr key, the
//! fingerprint check, and clear and block, in iOS's grouped cards.
//! Everything on it stays on this PC; nothing here is sent to them.

use super::panel::{PanelMsg, Tab};
use super::view::{BOLD, SYMBOL};
use super::{cards, route_mark, App, Message};
use crate::inbox::Conversation;
use crate::reach::Reach;
use crate::theme;
use iced::widget::{button, column, container, row, scrollable, text, text_input, tooltip, Space};
use iced::{Alignment, Element, Length, Task};
use witchat_protocol::format_fingerprint;

/// A step that cannot be undone, waiting for a second click (iOS asks in
/// an alert first).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Danger {
    Clear,
    Block,
}

#[derive(Debug, Clone)]
pub(super) enum CardMsg {
    Toggle,
    /// The pane's ✕ or Esc.
    Close,
    /// Fold or unfold the fingerprints (iOS folds verification away).
    ToggleFingerprints,
    Ask(Danger),
    Cancel,
    /// Do what `Ask` armed; nothing when nothing is armed.
    Confirm,
    Unblock,
    CopyNpub(String),
    /// iOS "Mute Notifications" for this person.
    ToggleMute,
    AliasDraft(String),
    /// Enter in the alias field (iOS `onSubmit`).
    AliasCommit,
}

#[derive(Debug, Default)]
pub(super) struct CardState {
    pub open: bool,
    confirm: Option<Danger>,
    alias_draft: String,
    show_fingerprints: bool,
}

/// The pane's width: room for a fingerprint line and a 13 px row label.
const PANE_WIDTH: f32 = 380.0;

impl App {
    pub(super) fn on_card(&mut self, msg: CardMsg) -> Task<Message> {
        match msg {
            CardMsg::Toggle => {
                // Closing keeps a typed alias, as iOS commits on dismiss.
                self.commit_alias();
                self.card = CardState {
                    open: !self.card.open,
                    alias_draft: self.selected_alias().unwrap_or_default(),
                    ..CardState::default()
                };
            }
            CardMsg::Close => {
                self.commit_alias();
                self.card = CardState::default();
            }
            CardMsg::ToggleFingerprints => self.card.show_fingerprints = !self.card.show_fingerprints,
            CardMsg::AliasDraft(value) => self.card.alias_draft = value,
            CardMsg::AliasCommit => {
                self.commit_alias();
                self.card.alias_draft = self.selected_alias().unwrap_or_default();
            }
            CardMsg::Ask(danger) => self.card.confirm = Some(danger),
            CardMsg::Cancel => self.card.confirm = None,
            CardMsg::Confirm => match self.card.confirm.take() {
                Some(Danger::Clear) => self.inbox.clear(&self.selected.clone()),
                Some(Danger::Block) => {
                    // iOS dismisses the sheet once the block is done.
                    self.block("", true);
                    self.card.open = false;
                }
                None => {}
            },
            CardMsg::Unblock => self.block("", false),
            CardMsg::ToggleMute => {
                let Conversation::Dm(id) = &self.selected else { return Task::none() };
                match self.fingerprint_of(id) {
                    Some(fp) => {
                        let on = !self.social.is_muted(&fp);
                        self.social.set_muted(&fp, on);
                        self.save_social();
                    }
                    None => self.set_error("fingerprint unknown until the peer announces".into()),
                }
            }
            CardMsg::CopyNpub(npub) => {
                self.status = "npub copied".into();
                return iced::clipboard::write(npub);
            }
        }
        Task::none()
    }

    /// Open the card on the selected private chat, for a sidebar menu,
    /// with the fingerprints unfolded or folded.
    pub(super) fn open_card(&mut self, show_fingerprints: bool) {
        self.card = CardState {
            open: true,
            alias_draft: self.selected_alias().unwrap_or_default(),
            show_fingerprints,
            ..CardState::default()
        };
    }

    fn selected_alias(&self) -> Option<String> {
        let Conversation::Dm(id) = &self.selected else { return None };
        self.fingerprint_of(id).and_then(|fp| self.social.alias(&fp).map(str::to_string))
    }

    /// Save the alias field for the open private chat, if the card is open.
    pub(super) fn commit_alias(&mut self) {
        if !self.card.open {
            return;
        }
        let Conversation::Dm(id) = &self.selected else { return };
        let Some(fp) = self.fingerprint_of(id) else { return };
        if self.social.set_alias(&fp, &self.card.alias_draft) {
            self.save_social();
        }
    }

    pub(super) fn contact_pane(&self, id: &str) -> Element<'_, Message> {
        let close = super::chrome::tip(
            button(text("✕").size(14).font(SYMBOL))
                .on_press(Message::Card(CardMsg::Close))
                .padding([4, 8])
                .style(theme::close_button),
            "close (Esc)",
            tooltip::Position::Left,
        );
        // iOS `ThemedSheetHeader`: an 18 pt semibold title, close at the right.
        let header = row![text("contact").size(18).font(BOLD), Space::with_width(Length::Fill), close]
            .align_y(Alignment::Center);
        let mut groups = column![header, self.card_profile(id), self.card_controls(id)].spacing(theme::GROUP_SPACING);
        if let Some(npub) = self.fingerprint_of(id).and_then(|fp| self.social.npub_of(&fp).map(str::to_string)) {
            groups = groups.push(cards::group("nostr identity", vec![npub_row(npub)]));
        }
        let groups = groups.push(self.card_security(id)).push(self.card_safety(id));
        container(scrollable(container(groups).padding([14, 18])).style(theme::scrollbar))
            .width(PANE_WIDTH)
            .height(Length::Fill)
            .style(theme::sidebar)
            .into()
    }

    /// iOS profile card: avatar, who, how they are reached, our name for them.
    fn card_profile(&self, id: &str) -> Element<'_, Message> {
        let reach = self.reach_of(id);
        let (name, color) = (self.display_name(id), theme::peer_color(id));
        let avatar =
            container(text(initial(&name)).size(18).font(BOLD).color(color)).center(40).style(theme::avatar(color));
        let who = row![
            avatar,
            column![
                text(name).size(15).font(BOLD).color(color),
                text(format!("● {}", reach_label(reach))).size(12).color(route_mark::color(reach)),
            ]
            .spacing(4),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        cards::card(vec![who.into(), self.alias_field(id)])
    }

    fn alias_field(&self, id: &str) -> Element<'_, Message> {
        let field = if self.fingerprint_of(id).is_some() {
            text_input("local alias", &self.card.alias_draft)
                .on_input(|v| Message::Card(CardMsg::AliasDraft(v)))
                .on_submit(Message::Card(CardMsg::AliasCommit))
        } else {
            text_input("local alias, once they announce", "")
        };
        let claimed = self.roster.get(id).map(|p| p.nick.clone()).unwrap_or_default();
        column![
            field.size(13).padding([5, 8]).style(theme::field),
            text(alias_hint(&claimed)).size(11).color(theme::p().gray),
        ]
        .spacing(4)
        .into()
    }

    /// iOS controls card: Mute Notifications as a switch.
    fn card_controls(&self, id: &str) -> Element<'_, Message> {
        let muted = self.fingerprint_of(id).is_some_and(|fp| self.social.is_muted(&fp));
        let note =
            if self.social.notifications_off { "all notifications are off in settings" } else { mute_note(muted) };
        let switch = cards::switch(muted, Message::Card(CardMsg::ToggleMute));
        cards::group("controls", vec![cards::setting_row("mute notifications", Some(note.into()), switch)])
    }

    /// iOS security card: both fingerprints, mark verified and the QR scan.
    fn card_security(&self, id: &str) -> Element<'_, Message> {
        let theirs = self.fingerprint_of(id);
        let verified = theirs.as_deref().is_some_and(|fp| self.social.is_verified(fp));
        let open = self.card.show_fingerprints;
        let status_color = if verified { theme::p().verified } else { theme::p().gray };
        let head = button(
            row![
                text(if open { "▾" } else { "▸" }).size(13).font(SYMBOL),
                text("compare fingerprints").size(13),
                Space::with_width(Length::Fill),
                text(verify_status(theirs.is_some(), verified)).size(12).color(status_color),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .on_press(Message::Card(CardMsg::ToggleFingerprints))
        .width(Length::Fill)
        .padding([6, 8])
        .style(theme::card_row(false));
        if !open {
            return cards::group("security verification", vec![head.into()]);
        }
        let their_text =
            theirs.as_deref().map(format_fingerprint).unwrap_or_else(|| "unknown until they announce".into());
        let mut theirs_col = column![
            text(format!("{}'s fingerprint", self.display_name(id))).size(11).color(theme::p().gray),
            text(their_text).size(13).color(theme::peer_color(id)),
        ]
        .spacing(4);
        if let Some(line) = theirs.as_deref().and_then(|fp| self.vouched_line(fp)) {
            theirs_col = theirs_col.push(text(line).size(11).color(theme::p().vouched));
        }
        let mine = column![
            text("your fingerprint").size(11).color(theme::p().gray),
            text(format_fingerprint(&self.fingerprint)).size(13).color(theme::p().orange),
        ]
        .spacing(4);
        let verify_label = if verified { "remove verification" } else { "mark verified" };
        let mut rows = vec![
            head.into(),
            theirs_col.into(),
            mine.into(),
            text("compare in person, then").size(11).color(theme::p().gray).into(),
        ];
        if theirs.is_some() {
            rows.push(cards::action_row(verify_label, false, Message::ToggleVerified(id.to_string())));
        }
        rows.push(cards::action_row("scan their QR", false, Message::Panel(PanelMsg::Open(Tab::Settings))));
        cards::group("security verification", rows)
    }

    /// iOS `fingerprint.message.vouched_by`, for a peer we have not verified.
    fn vouched_line(&self, fingerprint: &str) -> Option<String> {
        let now = witchat_protocol::packet::now_millis();
        let verified = self.social.verified_list().into_iter().collect();
        if self.social.verified.contains(fingerprint) {
            return None;
        }
        match self.social.vouch.valid_vouchers(fingerprint, now, &verified).count() {
            0 => None,
            1 => Some("✓ vouched for by 1 person you verified".into()),
            n => Some(format!("✓ vouched for by {n} people you verified")),
        }
    }

    /// iOS safety card: Clear Chat and Block as red rows, each asked twice.
    fn card_safety(&self, id: &str) -> Element<'_, Message> {
        let blocked = self.fingerprint_of(id).is_some_and(|fp| self.social.is_blocked(&fp));
        let has_lines = self.inbox.last(&Conversation::Dm(id.to_string())).is_some();
        let mut rows: Vec<Element<'_, Message>> =
            vec![text("private messages are never saved to disk; they are gone when witchat closes")
                .size(11)
                .color(theme::p().gray)
                .into()];
        if let Some(danger) = self.card.confirm {
            rows.push(text(confirm_question(danger, &self.display_name(id))).size(13).color(theme::p().alert).into());
            rows.push(cards::action_row(confirm_action(danger), true, Message::Card(CardMsg::Confirm)));
            rows.push(cards::action_row("cancel", false, Message::Card(CardMsg::Cancel)));
        } else {
            if has_lines {
                rows.push(cards::action_row("clear chat", true, Message::Card(CardMsg::Ask(Danger::Clear))));
            }
            rows.push(if blocked {
                cards::action_row("unblock", false, Message::Card(CardMsg::Unblock))
            } else {
                cards::action_row("block", true, Message::Card(CardMsg::Ask(Danger::Block)))
            });
        }
        cards::group("safety", rows)
    }
}

/// iOS Nostr identity card: the short npub and a copy button.
fn npub_row<'a>(npub: String) -> Element<'a, Message> {
    let short = abbreviated_npub(&npub);
    cards::setting_row(short, None, cards::small_button("copy", Message::Card(CardMsg::CopyNpub(npub))))
}

/// iOS `reachabilityBadge`: the card says the route in full words.
fn reach_label(reach: Reach) -> &'static str {
    match reach {
        Reach::Bluetooth => "nearby over bluetooth",
        Reach::Mesh => "reachable on mesh",
        Reach::Nostr => "available via nostr",
        Reach::NostrWaiting => "queued for a nostr relay",
        Reach::Offline => "offline",
    }
}

/// The avatar's letter: the name's first letter or digit, else `?`.
fn initial(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map_or_else(|| "?".into(), |c| c.to_uppercase().collect())
}

/// The folded verification row's status word.
fn verify_status(known: bool, verified: bool) -> &'static str {
    match (known, verified) {
        (false, _) => "unknown",
        (true, true) => "verified",
        (true, false) => "not verified",
    }
}

/// iOS `abbreviatedNpub`: the first 12 and last 6 characters.
fn abbreviated_npub(npub: &str) -> String {
    let chars: Vec<char> = npub.chars().collect();
    if chars.len() <= 20 {
        return npub.to_string();
    }
    let head: String = chars[..12].iter().collect();
    let tail: String = chars[chars.len() - 6..].iter().collect();
    format!("{head}…{tail}")
}

/// iOS `fingerprint.local_alias.hint`, naming what they call themselves.
fn alias_hint(claimed: &str) -> String {
    if claimed.is_empty() {
        "only on this PC. leave blank to use their nickname.".into()
    } else {
        format!("only on this PC. leave blank to use their nickname, {claimed}.")
    }
}

fn mute_note(muted: bool) -> &'static str {
    if muted {
        "their private messages arrive without a notification"
    } else {
        "a notification shows when they message you and witchat is in the background"
    }
}

fn confirm_question(danger: Danger, name: &str) -> String {
    match danger {
        Danger::Clear => "clear this chat?".into(),
        Danger::Block => format!("block {name}?"),
    }
}

fn confirm_action(danger: Danger) -> &'static str {
    match danger {
        Danger::Clear => "clear chat",
        Danger::Block => "block",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_npub_keeps_its_ends_and_a_short_one_stays_whole() {
        let npub = "npub1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqzzzzzz";
        assert_eq!(abbreviated_npub(npub), "npub1qqqqqqq…zzzzzz");
        assert_eq!(abbreviated_npub("npub1short"), "npub1short");
        let twenty = "a".repeat(20);
        assert_eq!(abbreviated_npub(&twenty), twenty);
        let twenty_one = format!("{}b", "a".repeat(20));
        assert_eq!(abbreviated_npub(&twenty_one), "aaaaaaaaaaaa…aaaaab");
    }

    #[test]
    fn the_avatar_shows_the_first_letter_or_digit() {
        assert_eq!(initial("anon5379"), "A");
        assert_eq!(initial("@_bob"), "B");
        assert_eq!(initial("7even"), "7");
        assert_eq!(initial("ßeta"), "SS");
        assert_eq!(initial("!!"), "?");
        assert_eq!(initial(""), "?");
    }

    #[test]
    fn the_folded_check_says_where_it_stands() {
        assert_eq!(verify_status(false, false), "unknown");
        assert_eq!(verify_status(false, true), "unknown");
        assert_eq!(verify_status(true, true), "verified");
        assert_eq!(verify_status(true, false), "not verified");
    }

    #[test]
    fn each_route_has_its_own_words() {
        let all = [Reach::Bluetooth, Reach::Mesh, Reach::Nostr, Reach::NostrWaiting, Reach::Offline];
        let labels: std::collections::BTreeSet<_> = all.iter().map(|r| reach_label(*r)).collect();
        assert_eq!(labels.len(), all.len());
        assert_eq!(reach_label(Reach::Nostr), "available via nostr");
    }

    #[test]
    fn the_alias_hint_names_their_own_nickname_when_known() {
        assert!(alias_hint("anon8911").ends_with("their nickname, anon8911."));
        assert!(alias_hint("").ends_with("their nickname."));
    }

    #[test]
    fn the_mute_note_says_what_happens_now() {
        assert!(mute_note(true).contains("without a notification"));
        assert!(!mute_note(false).contains("without"));
    }

    #[test]
    fn the_block_question_names_them_and_clear_does_not() {
        assert_eq!(confirm_question(Danger::Block, "anon8911"), "block anon8911?");
        assert_eq!(confirm_question(Danger::Clear, "anon8911"), "clear this chat?");
        assert_eq!(confirm_action(Danger::Block), "block");
        assert_eq!(confirm_action(Danger::Clear), "clear chat");
    }
}
