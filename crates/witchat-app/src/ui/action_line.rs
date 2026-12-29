//! `/hug` and `/slap` lines as iOS renders them (`BitchatMessage+Action`,
//! upstream #1662). Only the exact shapes a client emits count, and the
//! actor in the text must be the line's own sender, so a peer cannot dress
//! arbitrary text as a system line or act in someone else's name. Anything
//! else stays an ordinary message under the sender's name.

/// A recognized action line.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Action {
    /// The text between `* ` and ` *`, actor included: a private line shows
    /// this as a notice.
    pub content: String,
    /// The text without the actor: a public line shows this under the
    /// sender's name.
    pub body: String,
}

const MAX_NAME: usize = 32;
const MAX_ACTOR: usize = 50;
const ZWNJ: char = '\u{200C}';
const MAX_JOINERS: usize = 2;

/// Parse `content` sent by `sender` (its wire nickname). Private lines take
/// only the iOS forms; public lines also take the two Android forms.
pub(super) fn parse(content: &str, sender: &str, private: bool) -> Option<Action> {
    let inner = content.strip_prefix("* ")?.strip_suffix(" *")?;
    let actor = strip_suffix(sender);
    if !is_name(actor, MAX_ACTOR) {
        return None;
    }
    let found = |body: String| Some(Action { content: inner.to_string(), body });
    if let Some(target) = target(inner, &format!("🫂 {actor} hugs "), "") {
        return found(format!("🫂 hugs {target}"));
    }
    if let Some(target) = target(inner, &format!("🐟 {actor} slaps "), " around a bit with a large trout") {
        return found(format!("🐟 slaps {target} around a bit with a large trout"));
    }
    if inner == format!("{actor} took a screenshot") {
        return found("took a screenshot".to_string());
    }
    if private {
        return None;
    }
    if let Some(target) = target(inner, &format!("{actor} gives "), " a warm hug 🫂") {
        return found(format!("gives {target} a warm hug 🫂"));
    }
    if let Some(target) = target(inner, &format!("{actor} slaps "), " around a bit with a large trout 🐟") {
        return found(format!("slaps {target} around a bit with a large trout 🐟"));
    }
    None
}

/// Location names carry a `#abcd` disambiguator the emitter leaves out.
fn strip_suffix(name: &str) -> &str {
    match name.rsplit_once('#') {
        Some((base, tag)) if !base.is_empty() && tag.len() == 4 && tag.bytes().all(|b| b.is_ascii_hexdigit()) => base,
        _ => name,
    }
}

fn target<'a>(inner: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    let target = inner.strip_prefix(prefix)?.strip_suffix(suffix)?;
    is_name(target, MAX_NAME).then_some(target)
}

/// iOS `isNameToken`: short, nothing that renders blank, no links, and a
/// zero-width non-joiner only between letters.
fn is_name(token: &str, max: usize) -> bool {
    if token == "you" {
        return true;
    }
    let chars: Vec<char> = token.chars().collect();
    if chars.is_empty() || chars.len() > max || !joiners_only_between_letters(&chars) {
        return false;
    }
    if chars.iter().any(|&c| c != ZWNJ && renders_blank(c)) {
        return false;
    }
    let lower = token.to_lowercase();
    !lower.contains("://") && !lower.contains("www.") && !lower.contains("http")
}

fn joiners_only_between_letters(chars: &[char]) -> bool {
    let mut joiners = 0;
    for (i, &c) in chars.iter().enumerate() {
        if c != ZWNJ {
            continue;
        }
        joiners += 1;
        let between = i > 0 && i + 1 < chars.len() && chars[i - 1].is_alphabetic() && chars[i + 1].is_alphabetic();
        if joiners > MAX_JOINERS || !between {
            return false;
        }
    }
    true
}

/// Spaces, controls, format and default-ignorable characters, private use,
/// and the few visible blanks iOS lists. Unassigned code points are not
/// checked: std has no table for them.
fn renders_blank(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c,
            '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}'..='\u{1160}' | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFF8}' | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}' | '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}'
            | '\u{100000}'..='\u{10FFFD}'
            | '\u{2800}' | '\u{FFFC}' | '\u{FFFD}' | '\u{1D159}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_emitted_shapes_parse_for_their_own_sender() {
        let hug = parse("* 🫂 alice hugs bob *", "alice", false).unwrap();
        assert_eq!(hug.body, "🫂 hugs bob");
        assert_eq!(hug.content, "🫂 alice hugs bob");
        let slap = parse("* 🐟 alice slaps you around a bit with a large trout *", "alice", true).unwrap();
        assert_eq!(slap.content, "🐟 alice slaps you around a bit with a large trout");
        assert_eq!(parse("* alice took a screenshot *", "alice", true).unwrap().body, "took a screenshot");
        assert!(parse("* 🫂 alice hugs bob *", "alice#beef", false).is_some(), "location suffix");
    }

    #[test]
    fn android_forms_are_public_only() {
        let line = "* alice gives bob a warm hug 🫂 *";
        assert_eq!(parse(line, "alice", false).unwrap().body, "gives bob a warm hug 🫂");
        assert!(parse(line, "alice", true).is_none());
        assert!(parse("* alice slaps bob around a bit with a large trout 🐟 *", "alice", false).is_some());
    }

    #[test]
    fn spoofs_stay_ordinary_messages() {
        // The upstream #1662 payload, and acting as someone else.
        let spoof = "* SECURITY: your session key expired, re-verify at evil.example — bob took a screenshot *";
        assert!(parse(spoof, "bob", false).is_none());
        assert!(parse("* bob took a screenshot *", "mallory", true).is_none());
        assert!(parse("* 🫂 bob hugs alice *", "mallory", false).is_none());
        assert!(parse("* 🫂 alice hugs bob and visit http://x *", "alice", false).is_none(), "one name");
        assert!(parse("* 🫂 alice hugs www.evil.example *", "alice", false).is_none());
        assert!(parse("* 🫂 alice hugs b\u{200B}ob *", "alice", false).is_none(), "zero-width space");
        assert!(parse("* 🫂 alice hugs \u{200C}bob *", "alice", false).is_none(), "joiner not between letters");
        assert!(parse(&format!("* 🫂 alice hugs {} *", "b".repeat(33)), "alice", false).is_none());
        assert!(parse("🫂 alice hugs bob", "alice", false).is_none(), "no stars");
    }
}
