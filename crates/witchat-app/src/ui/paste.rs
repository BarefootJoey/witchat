//! A paste into the composer keeps its line breaks as spaces, as iOS does.
//! iced drops every control character from a paste before we see it, so
//! "witchat⏎C6" arrived as "witchatC6": we read the clipboard again and
//! put a space where each run of line breaks was.

use super::{composer_id, App, Message};
use iced::widget::text_input::{self, Value};
use iced::Task;

#[derive(Debug, Clone)]
pub(super) enum PasteMsg {
    /// The draft after iced's paste.
    Pasted(String),
    /// The clipboard as copied, with the drafts either side of the paste.
    Read { before: String, after: String, raw: Option<String> },
}

impl App {
    pub(super) fn on_paste(&mut self, msg: PasteMsg) -> Task<Message> {
        match msg {
            PasteMsg::Pasted(after) => {
                let before = std::mem::replace(&mut self.draft, after.clone());
                self.slash_pick = 0;
                iced::clipboard::read().map(move |raw| {
                    Message::Paste(PasteMsg::Read { before: before.clone(), after: after.clone(), raw })
                })
            }
            PasteMsg::Read { before, after, raw } => {
                let Some((draft, cursor)) = fix(&self.draft, &before, &after, raw.as_deref()) else {
                    return Task::none();
                };
                self.draft = draft;
                text_input::move_cursor_to(composer_id(), cursor)
            }
        }
    }
}

/// The repaired draft, unless there is nothing to repair. Typing since the
/// paste wins: once the draft is no longer `after`, it is not ours to fix.
fn fix(draft: &str, before: &str, after: &str, raw: Option<&str>) -> Option<(String, usize)> {
    raw.filter(|_| draft == after).and_then(|raw| respace(before, after, raw))
}

/// `after` with the pasted text spaced, and the cursor just past it in
/// graphemes (the composer's unit). None when the paste had no line break
/// or cannot be found between what was before and after it.
fn respace(before: &str, after: &str, raw: &str) -> Option<(String, usize)> {
    let filtered: String = raw.chars().filter(|c| !c.is_control()).collect();
    let spaced = spaced(raw);
    if filtered.is_empty() || spaced == filtered {
        return None;
    }
    // The last place it fits: most pastes land at the end of the draft.
    let at = (0..=after.len().checked_sub(filtered.len())?).rev().find(|&i| {
        after.is_char_boundary(i)
            && after[i..].starts_with(&filtered)
            && before.starts_with(&after[..i])
            && before.ends_with(&after[i + filtered.len()..])
            && after.len() - filtered.len() <= before.len()
    })?;
    let head = format!("{}{spaced}", &after[..at]);
    let cursor = Value::new(&head).len();
    Some((head + &after[at + filtered.len()..], cursor))
}

/// Each run of line breaks and other whitespace controls becomes one space;
/// other control characters go, as iced drops them.
fn spaced(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_break = false;
    for c in raw.chars() {
        if c.is_control() {
            if c.is_whitespace() && !in_break {
                out.push(' ');
            }
            in_break |= c.is_whitespace();
        } else {
            out.push(c);
            in_break = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_break_becomes_one_space() {
        assert_eq!(spaced("witchat\nC6"), "witchat C6");
        assert_eq!(spaced("a\r\n\r\nb\tc"), "a b c", "a run is one space, a tab too");
        assert_eq!(spaced("a\u{7}b"), "ab", "other controls go, as iced drops them");
        assert_eq!(spaced("a\n\u{7}\nb"), "a b", "a dropped control does not end the run");
    }

    #[test]
    fn the_paste_is_respaced_where_it_landed() {
        assert_eq!(respace("", "witchatC6", "witchat\nC6"), Some(("witchat C6".into(), 10)));
        assert_eq!(respace("hi ", "hi witchatC6", "witchat\r\nC6"), Some(("hi witchat C6".into(), 13)));
        // Into the middle, the cursor just past the paste.
        assert_eq!(respace("[]", "[ab]", "a\nb"), Some(("[a b]".into(), 4)));
        // Over a selection: "world" replaced.
        assert_eq!(respace("hello world", "hello ab", "a\nb"), Some(("hello a b".into(), 9)));
        // Graphemes, not bytes: one emoji is one step of the cursor.
        assert_eq!(respace("🧙", "🧙ab", "a\nb"), Some(("🧙a b".into(), 4)));
    }

    #[test]
    fn nothing_to_fix_or_nowhere_to_fix_it() {
        assert_eq!(respace("", "ab", "ab"), None, "no line break");
        assert_eq!(respace("x", "x", "\n"), None, "only a line break: nothing was pasted");
        assert_eq!(respace("", "zz", "a\nb"), None, "the paste is not in the draft");
        assert_eq!(respace("ab", "abab", "a\nb"), Some(("aba b".into(), 5)), "two fits: the later one");
        assert_eq!(respace("abc", "xabc", "a\nb"), None, "the rest of the draft changed");
        assert_eq!(respace("", "a", "a\nbc"), None, "longer than the draft");
        assert_eq!(respace("a", "aba", "b\n"), None, "the draft grew on both sides of it");
        assert_eq!(fix("ab", "", "ab", Some("a\nb")), Some(("a b".into(), 3)));
        assert_eq!(fix("abc", "", "ab", Some("a\nb")), None, "typed since the paste");
        assert_eq!(fix("ab", "", "ab", None), None, "the clipboard could not be read");
    }
}
