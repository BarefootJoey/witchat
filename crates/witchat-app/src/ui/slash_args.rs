//! Help while a command's arguments are typed: its usage stays above the
//! composer, and the word being typed completes from a fixed set of choices
//! or from the people the command can name (Tab or Enter, as for commands).

use super::slash::{SlashCommand, COMMANDS};

/// How many picks to show, as for `@` names.
const SHOWN: usize = 6;

const GROUP_SUBS: &[&str] = &["create", "invite", "remove", "leave", "list"];
const ON_OFF: &[&str] = &["on", "off"];
/// Commands whose first argument names someone nearby.
const PERSON_FIRST: &[&str] = &["/msg", "/fav", "/unfav", "/hug", "/slap", "/ping", "/trace", "/block", "/unblock"];

/// What the word being typed can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Slot {
    Choice(&'static [&'static str]),
    /// Someone in range.
    Person,
    /// Someone in range who is not in the open group.
    NonMember,
    /// Someone in the open group other than us.
    Member,
    Free,
}

/// The argument being typed.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Typing<'a> {
    pub command: &'static SlashCommand,
    pub slot: Slot,
    /// Byte offset of the word being typed.
    pub start: usize,
    pub word: &'a str,
    /// The first argument, once complete (the `/group` subcommand).
    sub: Option<&'a str>,
}

/// The command whose arguments are being typed: a known command word, then
/// a space. The last word (empty after a space) is the one being typed.
pub(super) fn typing(draft: &str) -> Option<Typing<'_>> {
    let lead = draft.len() - draft.trim_start().len();
    let (name, _) = draft[lead..].split_once(char::is_whitespace)?;
    let command = COMMANDS.iter().find(|c| c.name.eq_ignore_ascii_case(name))?;
    let start = draft.rfind(char::is_whitespace).map_or(draft.len(), |i| i + 1);
    let done: Vec<&str> = draft[lead + name.len()..start].split_whitespace().collect();
    let sub = done.first().copied();
    let slot = slot_for(command.name, done.len(), sub);
    Some(Typing { command, slot, start, word: &draft[start..], sub })
}

fn slot_for(name: &str, index: usize, sub: Option<&str>) -> Slot {
    match (name, index) {
        ("/group", 0) => Slot::Choice(GROUP_SUBS),
        ("/group", 1) => match sub.map(str::to_ascii_lowercase).as_deref() {
            Some("invite") => Slot::NonMember,
            Some("remove") => Slot::Member,
            _ => Slot::Free,
        },
        ("/history", 0) => Slot::Choice(ON_OFF),
        (name, 0) if PERSON_FIRST.contains(&name) => Slot::Person,
        _ => Slot::Free,
    }
}

/// The usage line kept above the composer: a `/group` subcommand's own
/// arguments once it is typed, else the command's.
pub(super) fn usage(typing: &Typing<'_>) -> String {
    let cmd = typing.command;
    let sub_args = match typing.sub.map(str::to_ascii_lowercase).as_deref() {
        _ if cmd.name != "/group" => None,
        Some("create") => Some("create <name>"),
        Some("invite") => Some("invite <nick>"),
        Some("remove") => Some("remove <nick>"),
        Some("leave") => Some("leave"),
        Some("list") => Some("list"),
        _ => None,
    };
    format!("{} {} — {}", cmd.name, sub_args.unwrap_or(cmd.args), cmd.about)
}

/// Candidates `(shown, inserted)` whose shown name starts with the typed
/// word (any case, a leading `@` ignored), sorted, without repeats. A word
/// typed in full with nothing longer to offer lists nothing, so Enter sends.
pub(super) fn picks(word: &str, candidates: Vec<(String, String)>) -> Vec<(String, String)> {
    let prefix = word.trim_start_matches('@').to_lowercase();
    let mut found: Vec<(String, String)> =
        candidates.into_iter().filter(|(shown, _)| shown.to_lowercase().starts_with(&prefix)).collect();
    found.sort();
    found.dedup();
    if let [(only, _)] = found.as_slice() {
        if only.to_lowercase() == prefix {
            return Vec::new();
        }
    }
    found.truncate(SHOWN);
    found
}

/// What a picked name puts in the draft: the name, or the peer id when the
/// name holds a space, which a command cannot carry (a phone named `anon `).
pub(super) fn insert_for(name: &str, id: &str) -> String {
    if name.contains(char::is_whitespace) || name.is_empty() {
        id.to_string()
    } else {
        name.to_string()
    }
}

/// The draft with the word at `start` replaced by `insert`, ready for more.
pub(super) fn complete(draft: &str, start: usize, insert: &str) -> String {
    format!("{}{insert} ", draft.get(..start).unwrap_or(draft))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(draft: &str) -> Option<Slot> {
        typing(draft).map(|t| t.slot)
    }

    fn pairs(names: &[&str]) -> Vec<(String, String)> {
        names.iter().map(|n| (n.to_string(), n.to_string())).collect()
    }

    #[test]
    fn arguments_count_only_after_a_known_command_and_a_space() {
        assert_eq!(slot("/group"), None, "still typing the command");
        assert_eq!(slot("/nope x"), None);
        assert_eq!(slot("hello /group x"), None);
        assert_eq!(slot("/group "), Some(Slot::Choice(GROUP_SUBS)));
        assert_eq!(slot("  /GROUP lea"), Some(Slot::Choice(GROUP_SUBS)));
    }

    #[test]
    fn each_slot_follows_the_command_and_its_subcommand() {
        assert_eq!(slot("/group invite "), Some(Slot::NonMember));
        assert_eq!(slot("/group Remove bo"), Some(Slot::Member));
        assert_eq!(slot("/group create cr"), Some(Slot::Free));
        assert_eq!(slot("/group invite bob "), Some(Slot::Free), "a third word");
        assert_eq!(slot("/history o"), Some(Slot::Choice(ON_OFF)));
        assert_eq!(slot("/msg b"), Some(Slot::Person));
        assert_eq!(slot("/unblock "), Some(Slot::Person));
        assert_eq!(slot("/msg bob hi"), Some(Slot::Free), "the text");
        assert_eq!(slot("/send C:\\x"), Some(Slot::Free));
    }

    #[test]
    fn the_word_being_typed_and_where_it_starts() {
        let t = typing("/group invite bo").unwrap();
        assert_eq!((t.start, t.word), (14, "bo"));
        let t = typing("/group ").unwrap();
        assert_eq!((t.start, t.word), (7, ""));
    }

    #[test]
    fn usage_names_the_subcommand_once_typed() {
        assert_eq!(
            usage(&typing("/group ").unwrap()),
            "/group create|invite|remove|leave|list — private groups; invite, remove, leave in the open one"
        );
        assert!(usage(&typing("/group invite b").unwrap()).starts_with("/group invite <nick> — "));
        assert!(usage(&typing("/group create ").unwrap()).starts_with("/group create <name> — "));
        assert!(usage(&typing("/group remove ").unwrap()).starts_with("/group remove <nick> — "));
        assert!(usage(&typing("/group leave ").unwrap()).starts_with("/group leave — "));
        assert!(usage(&typing("/group list ").unwrap()).starts_with("/group list — "));
        assert!(usage(&typing("/group what ").unwrap()).starts_with("/group create|invite"));
        assert!(usage(&typing("/msg bob ").unwrap()).starts_with("/msg <nick> <text> — "));
        assert!(usage(&typing("/msg list ").unwrap()).starts_with("/msg <nick>"), "only /group has subcommands");
    }

    #[test]
    fn picks_filter_by_prefix_sort_and_stop_at_an_exact_lone_match() {
        assert_eq!(picks("lea", pairs(GROUP_SUBS)), pairs(&["leave"]));
        assert_eq!(picks("", pairs(&["bob", "alice", "bob"])), pairs(&["alice", "bob"]));
        assert_eq!(picks("@AL", pairs(&["alice", "bob"])), pairs(&["alice"]));
        assert_eq!(picks("leave", pairs(GROUP_SUBS)), Vec::new(), "typed in full");
        assert_eq!(picks("bo", pairs(&["bob", "bobby"])), pairs(&["bob", "bobby"]));
        let many: Vec<String> = (0..9).map(|i| format!("p{i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(picks("p", pairs(&many)).len(), SHOWN);
    }

    #[test]
    fn a_name_a_command_cannot_carry_inserts_the_peer_id() {
        assert_eq!(insert_for("bob", "0011"), "bob");
        assert_eq!(insert_for("anon ", "0011"), "0011");
        assert_eq!(insert_for("", "0011"), "0011");
        assert_eq!(complete("/group invite bo", 14, "bob"), "/group invite bob ");
        assert_eq!(complete("/group ", 7, "invite"), "/group invite ");
    }
}
