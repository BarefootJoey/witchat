//! Per-chat settings that stay on this PC and are never sent (iOS 2.2.2
//! contact card and inbox): muting a person's or a group's notifications,
//! a local alias, and pins. Keyed by fingerprint like the rest of `Social` (a group
//! by [`group_key`]), and sealed with it.

use crate::social::Social;

/// Long enough for "Sam from the climbing gym", short enough for the list.
pub const MAX_ALIAS_CHARS: usize = 40;

impl Social {
    pub fn is_muted(&self, fingerprint: &str) -> bool {
        self.muted.contains(fingerprint)
    }

    /// Mute or unmute `fingerprint` (or a [`group_key`]); true if it changed.
    pub fn set_muted(&mut self, fingerprint: &str, on: bool) -> bool {
        Self::set(&mut self.muted, fingerprint, on)
    }

    /// Flip `key`'s mute; returns whether it is muted now.
    pub fn toggle_muted(&mut self, key: &str) -> bool {
        let on = !self.is_muted(key);
        self.set_muted(key, on);
        on
    }

    /// `key` is a fingerprint or a [`group_key`].
    pub fn is_pinned(&self, key: &str) -> bool {
        self.pinned.contains(key)
    }

    /// Pin or unpin `key`; true if it changed.
    pub fn set_pinned(&mut self, key: &str, on: bool) -> bool {
        Self::set(&mut self.pinned, key, on)
    }

    /// Flip `key`'s pin; returns whether it is pinned now.
    pub fn toggle_pinned(&mut self, key: &str) -> bool {
        let on = !self.is_pinned(key);
        self.set_pinned(key, on);
        on
    }

    pub fn alias(&self, fingerprint: &str) -> Option<&str> {
        self.aliases.get(fingerprint).map(String::as_str)
    }

    /// Name `fingerprint` locally; a blank `raw` removes the alias, as iOS
    /// `commitAlias`. True if it changed.
    pub fn set_alias(&mut self, fingerprint: &str, raw: &str) -> bool {
        let alias = clean_alias(raw);
        if alias.is_empty() {
            return self.aliases.remove(fingerprint).is_some();
        }
        self.aliases.insert(fingerprint.to_string(), alias.clone()) != Some(alias)
    }
}

/// A group's key among fingerprints: hex fingerprints never hold a colon.
pub fn group_key(id: &str) -> String {
    format!("group:{id}")
}

/// Trimmed, without control characters (a newline would break a row), and
/// at most `MAX_ALIAS_CHARS`.
pub fn clean_alias(raw: &str) -> String {
    let kept: String = raw.chars().filter(|c| !c.is_control()).collect();
    kept.trim().chars().take(MAX_ALIAS_CHARS).collect::<String>().trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key_protect;
    use std::fs;

    #[test]
    fn muting_is_per_fingerprint_and_reports_changes() {
        let mut social = Social::default();
        assert!(!social.is_muted("fp"));
        assert!(social.set_muted("fp", true));
        assert!(!social.set_muted("fp", true), "already muted");
        assert!(social.is_muted("fp") && !social.is_muted("other"));
        assert!(social.set_muted("fp", false));
        assert!(!social.is_muted("fp"));
        assert!(social.toggle_muted(&group_key("crew")));
        assert!(social.is_muted("group:crew") && !social.is_muted("crew"));
        assert!(!social.toggle_muted("group:crew"));
        assert!(!social.is_muted("group:crew"));
    }

    #[test]
    fn pins_report_changes_and_keep_groups_apart_from_people() {
        let mut social = Social::default();
        assert!(social.set_pinned("fp", true));
        assert!(!social.set_pinned("fp", true), "already pinned");
        assert!(social.set_pinned(&group_key("fp"), true));
        assert_eq!(group_key("crew"), "group:crew");
        assert!(social.set_pinned("fp", false));
        assert!(!social.is_pinned("fp") && social.is_pinned("group:fp"));
        assert!(social.toggle_pinned("fp"));
        assert!(social.is_pinned("fp"));
        assert!(!social.toggle_pinned("fp"));
        assert!(!social.is_pinned("fp"));
    }

    #[test]
    fn an_alias_is_cleaned_and_a_blank_one_removes_it() {
        let mut social = Social::default();
        assert!(social.set_alias("fp", "  Sam\n "));
        assert_eq!(social.alias("fp"), Some("Sam"));
        assert!(!social.set_alias("fp", "Sam"), "unchanged");
        assert!(social.set_alias("fp", "Sammy"));
        assert_eq!(social.alias("other"), None);
        assert!(!social.set_alias("other", "   "), "nothing to remove");
        assert!(social.set_alias("fp", " \t"));
        assert_eq!(social.alias("fp"), None);
    }

    #[test]
    fn an_alias_is_capped_by_characters_not_bytes() {
        let long = "é".repeat(MAX_ALIAS_CHARS + 5);
        assert_eq!(clean_alias(&long).chars().count(), MAX_ALIAS_CHARS);
        let exact = "a".repeat(MAX_ALIAS_CHARS);
        assert_eq!(clean_alias(&exact), exact);
        let cut_at_space = format!("{} b", "a".repeat(MAX_ALIAS_CHARS - 1));
        assert_eq!(clean_alias(&cut_at_space), "a".repeat(MAX_ALIAS_CHARS - 1), "no trailing space after the cut");
        assert_eq!(clean_alias("a\u{7}b"), "ab");
    }

    #[test]
    fn mutes_aliases_and_pins_are_saved_sealed_with_the_people() {
        if !key_protect::Protection::current().persists_sealed() {
            return;
        }
        let path = crate::social::tests::temp_path("muted");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut social = Social::default();
        social.set_muted("muted-fp", true);
        social.set_alias("named-fp", "Sam");
        social.set_pinned("pinned-fp", true);
        social.save(&path).unwrap();
        let loaded = Social::load(&path).unwrap();
        assert!(loaded.is_muted("muted-fp"));
        assert_eq!(loaded.alias("named-fp"), Some("Sam"));
        assert!(loaded.is_pinned("pinned-fp"));
        let plain = fs::read_to_string(&path).unwrap();
        for key in ["muted-fp", "named-fp", "pinned-fp"] {
            assert!(!plain.contains(key), "{key} not in the plain file");
        }
        Social::wipe(&path, None).unwrap();
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
