//! Composer behavior: where a typed line goes, and the suggestion list of
//! slash commands, their arguments or `@` names (Tab or Enter completes,
//! Up/Down pick; with no list, Up/Down jump to the start or end of the line).

use super::files::SlashKey;
use super::slash_args::{self, Slot};
use super::{composer_id, mention, slash, App, Message};
use crate::inbox::Conversation;
use crate::mesh_worker::{self, Command};
use crate::theme;
use iced::widget::{button, column, row, text, text_input, Space};
use iced::{Alignment, Element, Length, Task};

impl App {
    pub(super) fn command_for(&self, line: &str) -> Option<Command> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        if line.starts_with('/') {
            return mesh_worker::parse_command_line(line);
        }
        match &self.selected {
            Conversation::Mesh => Some(Command::Public(line.into())),
            Conversation::Dm(id) => Some(Command::Private { to: id.clone(), content: line.into() }),
            Conversation::Geo(cell) => {
                Some(Command::Geo { cell: cell.clone(), text: line.into(), teleported: self.is_teleported(cell) })
            }
            Conversation::GeoDm { cell, pubkey } => {
                Some(Command::GeoDm { cell: cell.clone(), pubkey: pubkey.clone(), text: line.into() })
            }
            Conversation::Group(group) => {
                Some(Command::Group(crate::commands::GroupCommand::Send { group: group.clone(), text: line.into() }))
            }
        }
    }

    pub(super) fn slash_suggestions(&self) -> Vec<&'static slash::SlashCommand> {
        slash::suggestions(&self.draft, &self.selected)
    }

    /// Picks `(shown, inserted)` for the command argument being typed; none
    /// while commands are listed.
    pub(super) fn arg_suggestions(&self) -> Vec<(String, String)> {
        if !self.slash_suggestions().is_empty() {
            return Vec::new();
        }
        let Some(typing) = slash_args::typing(&self.draft) else { return Vec::new() };
        let candidates = match typing.slot {
            Slot::Choice(choices) => choices.iter().map(|c| (c.to_string(), c.to_string())).collect(),
            Slot::Person => self.people_picks(&[]),
            Slot::NonMember => {
                let members: Vec<String> = self
                    .open_group()
                    .map(|g| g.members.into_iter().map(|m| m.fingerprint).collect())
                    .unwrap_or_default();
                self.people_picks(&members)
            }
            Slot::Member => self
                .open_group()
                .map(|g| g.members)
                .unwrap_or_default()
                .into_iter()
                .filter(|m| m.fingerprint != self.fingerprint)
                .map(|m| (m.nickname.clone(), m.nickname))
                .collect(),
            Slot::Free => Vec::new(),
        };
        slash_args::picks(typing.word, candidates)
    }

    /// People in range, as the people list names them, minus the blocked and
    /// those whose fingerprint is in `skip`.
    fn people_picks(&self, skip: &[String]) -> Vec<(String, String)> {
        self.roster
            .online_peers()
            .filter(|peer| !self.is_blocked(peer))
            .filter(|peer| peer.fingerprint.as_ref().is_none_or(|fp| !skip.contains(fp)))
            .map(|peer| {
                let shown = self.roster.display_name(&peer.id, &self.peer_id, &self.nickname);
                let insert = slash_args::insert_for(&shown, &peer.id);
                (shown, insert)
            })
            .collect()
    }

    /// `@name` picks for the name being typed; none while commands or their
    /// arguments are listed.
    pub(super) fn mention_suggestions(&self) -> Vec<String> {
        match mention::typed(&self.draft) {
            Some((_, prefix)) if self.slash_suggestions().is_empty() && self.arg_suggestions().is_empty() => {
                mention::suggestions(&prefix, self.mention_candidates())
            }
            _ => Vec::new(),
        }
    }

    /// Whom a mention can name here, as the people list shows them: everyone
    /// nearby on the mesh, or who posted lately in a location channel; never
    /// us, never someone blocked (iOS `autocompleteCandidates`).
    fn mention_candidates(&self) -> Vec<String> {
        match &self.selected {
            Conversation::Geo(cell) | Conversation::GeoDm { cell, .. } => {
                self.location.people.named(cell, &self.social.blocked_geo)
            }
            _ => self
                .roster
                .online_peers()
                .filter(|peer| !self.is_blocked(peer))
                .map(|peer| self.roster.display_name(&peer.id, &self.peer_id, &self.nickname))
                .collect(),
        }
    }

    fn suggestion_count(&self) -> usize {
        [self.slash_suggestions().len(), self.arg_suggestions().len(), self.mention_suggestions().len()]
            .into_iter()
            .find(|n| *n > 0)
            .unwrap_or(0)
    }

    /// Put suggestion `index` in the draft. Returns true when the draft is
    /// not finished: a command that takes arguments, or a name.
    pub(super) fn accept_suggestion(&mut self, index: usize) -> bool {
        if let Some(command) = self.slash_suggestions().get(index).copied() {
            self.draft = slash::complete(command);
            self.slash_pick = 0;
            return !command.args.is_empty();
        }
        if let (Some(typing), Some((_, insert))) =
            (slash_args::typing(&self.draft), self.arg_suggestions().get(index).cloned())
        {
            self.draft = slash_args::complete(&self.draft, typing.start, &insert);
            self.slash_pick = 0;
            return true;
        }
        let (Some((at, _)), Some(pick)) = (mention::typed(&self.draft), self.mention_suggestions().get(index).cloned())
        else {
            return false;
        };
        self.draft = mention::complete(&self.draft, at, &pick);
        self.slash_pick = 0;
        true
    }

    /// Above the composer (Telegram-style): commands matching the draft; or,
    /// while a command's arguments are typed, its usage and the picks for the
    /// word being typed; or else the names an `@` being typed can take.
    pub(super) fn suggestion_list(&self) -> Element<'_, Message> {
        if let Some(typing) = slash_args::typing(&self.draft).filter(|_| self.slash_suggestions().is_empty()) {
            let usage = text(slash_args::usage(&typing)).size(12).color(theme::p().gray);
            let mut list = column![row![Space::with_width(10), usage]].spacing(1);
            for (i, (shown, _)) in self.arg_suggestions().into_iter().enumerate() {
                list = list.push(
                    button(text(shown).size(14).color(theme::p().green))
                        .on_press(Message::SlashChosen(i))
                        .padding([3, 10])
                        .width(Length::Fill)
                        .style(theme::conv_button(i == self.slash_pick)),
                );
            }
            return list.into();
        }
        let names = self.mention_suggestions();
        if !names.is_empty() {
            let rows = names.into_iter().enumerate().map(|(i, name)| {
                button(text(name).size(14).color(theme::p().green))
                    .on_press(Message::SlashChosen(i))
                    .padding([3, 10])
                    .width(Length::Fill)
                    .style(theme::conv_button(i == self.slash_pick))
                    .into()
            });
            return column(rows).spacing(1).into();
        }
        let rows: Vec<Element<'_, Message>> = self
            .slash_suggestions()
            .into_iter()
            .enumerate()
            .map(|(i, cmd)| {
                let line = row![
                    text(cmd.name).size(14).color(theme::p().green),
                    text(cmd.args).size(13).color(theme::p().green_dim),
                    Space::with_width(Length::Fill),
                    text(cmd.about).size(12).color(theme::p().gray),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                button(line)
                    .on_press(Message::SlashChosen(i))
                    .padding([3, 10])
                    .width(Length::Fill)
                    .style(theme::conv_button(i == self.slash_pick))
                    .into()
            })
            .collect();
        column(rows).spacing(1).into()
    }

    pub(super) fn on_slash_key(&mut self, key: SlashKey) -> Task<Message> {
        let count = self.suggestion_count();
        if count == 0 {
            return match caret_for(key) {
                Some(Caret::Front) => text_input::move_cursor_to_front(composer_id()),
                Some(Caret::End) => text_input::move_cursor_to_end(composer_id()),
                None => Task::none(),
            };
        }
        match key {
            SlashKey::Up => self.slash_pick = (self.slash_pick + count - 1) % count,
            SlashKey::Down => self.slash_pick = (self.slash_pick + 1) % count,
            SlashKey::Complete => {
                self.accept_suggestion(self.slash_pick);
                return focus_composer();
            }
        }
        Task::none()
    }
}

/// Keep typing after a completion: focus the composer, cursor at the end.
pub(super) fn focus_composer() -> Task<Message> {
    Task::batch([text_input::focus(composer_id()), text_input::move_cursor_to_end(composer_id())])
}

#[derive(Debug, PartialEq, Eq)]
enum Caret {
    Front,
    End,
}

/// A one-line field has no line above or below, so Up and Down go to the
/// start and end of it, as in browsers and Apple text fields.
fn caret_for(key: SlashKey) -> Option<Caret> {
    match key {
        SlashKey::Up => Some(Caret::Front),
        SlashKey::Down => Some(Caret::End),
        SlashKey::Complete => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn up_goes_to_the_start_down_to_the_end_and_tab_stays() {
        assert_eq!(caret_for(SlashKey::Up), Some(Caret::Front));
        assert_eq!(caret_for(SlashKey::Down), Some(Caret::End));
        assert_eq!(caret_for(SlashKey::Complete), None);
    }
}
