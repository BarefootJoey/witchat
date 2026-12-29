//! `@` mention suggestions above the composer, as iOS 2.2.2
//! `AutocompleteService`: an `@name` being typed at the end of the draft
//! lists the people whose name starts with it, ignoring case, smallest first,
//! and picking one puts it in place of what was typed.
//!
//! Unlike iOS the `@` must start a word, as in [`super::markup`], so an e-mail
//! address being typed suggests nothing; and a space follows the pick.

use super::markup::is_name_char;

/// iOS keeps the 5 smallest matches and shows 4.
const SHOWN: usize = 4;

/// The `@` being typed at the end of `draft`: its byte offset and the name
/// typed after it, lowercased. `None` when the draft does not end in one.
pub(super) fn typed(draft: &str) -> Option<(usize, String)> {
    let at = draft.rfind('@')?;
    let starts_word = draft[..at].chars().next_back().is_none_or(|c| !is_name_char(c));
    let name = &draft[at + 1..];
    (starts_word && name.chars().all(is_name_char)).then(|| (at, name.to_lowercase()))
}

/// `@name` for each candidate whose name starts with `prefix` (already
/// lowercase), smallest first, without repeats. A name typed in full with
/// nothing longer to offer lists nothing, as for commands, so Enter sends.
pub(super) fn suggestions(prefix: &str, candidates: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut names: Vec<String> =
        candidates.into_iter().filter(|name| name.to_lowercase().starts_with(prefix)).collect();
    names.sort();
    names.dedup();
    if let [only] = names.as_slice() {
        if only.to_lowercase() == prefix {
            return Vec::new();
        }
    }
    names.into_iter().take(SHOWN).map(|name| format!("@{name}")).collect()
}

/// The draft with the `@` at `at` and the name after it replaced by `pick`.
pub(super) fn complete(draft: &str, at: usize, pick: &str) -> String {
    format!("{}{pick} ", draft.get(..at).unwrap_or(draft))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_an_at_starting_a_word_at_the_end_counts() {
        assert_eq!(typed("@"), Some((0, String::new())));
        assert_eq!(typed("hi @Bo"), Some((3, "bo".into())));
        assert_eq!(typed("hi @bob @Al_9"), Some((8, "al_9".into())), "the last one");
        assert_eq!(typed("(@é"), Some((1, "é".into())));
        assert_eq!(typed("hi @bob "), None, "a space ends it");
        assert_eq!(typed("hi @bob#a1b2"), None, "a suffix is not typed");
        assert_eq!(typed("me@home"), None, "inside a word");
        assert_eq!(typed("_@x"), None);
        assert_eq!(typed("hello"), None);
        assert_eq!(typed(""), None);
    }

    #[test]
    fn matches_start_with_the_prefix_ignoring_case_smallest_first() {
        let people = names(&["bob", "Alice", "alfred", "bob", "Zed", "al#1a2b"]);
        assert_eq!(suggestions("al", people.clone()), ["@Alice", "@al#1a2b", "@alfred"]);
        assert_eq!(suggestions("bo", people.clone()), ["@bob"], "no repeats");
        assert!(suggestions("bob", people.clone()).is_empty(), "typed in full");
        assert_eq!(suggestions("al#1a2b", people.clone()), Vec::<String>::new());
        assert_eq!(suggestions("zed", names(&["Zed", "zed_2"])), ["@Zed", "@zed_2"], "a longer one is still offered");
        assert!(suggestions("q", people).is_empty());
    }

    #[test]
    fn at_most_four_are_shown() {
        let people = names(&["e", "d", "c", "b", "a"]);
        assert_eq!(suggestions("", people), ["@a", "@b", "@c", "@d"]);
    }

    #[test]
    fn a_pick_replaces_what_was_typed() {
        assert_eq!(complete("hi @Bo", 3, "@bob#a1b2"), "hi @bob#a1b2 ");
        assert_eq!(complete("@", 0, "@al"), "@al ");
        assert_eq!(complete("x", 9, "@al"), "x@al ", "an offset past the end keeps the draft");
    }
}
