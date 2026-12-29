//! Public reports use numbers assigned independently for each report.
//! Only local debug logs keep shortened device addresses.

use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Labels<'a>(HashMap<&'a str, usize>);

impl<'a> Labels<'a> {
    pub fn number(&mut self, id: &'a str) -> usize {
        let next = self.0.len() + 1;
        *self.0.entry(id).or_insert(next)
    }
}

/// `AA:BB:CC:DD:EE:FF` -> `…EE:FF`; `in:` prefixes are kept. Platform ids
/// that are not addresses keep their last four characters.
pub fn mask_device(id: &str) -> String {
    let (prefix, rest) = id.strip_prefix("in:").map_or(("", id), |r| ("in:", r));
    let tail: String = if rest.contains(':') {
        rest.rsplit(':').take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(":")
    } else {
        let chars: Vec<char> = rest.chars().collect();
        chars[chars.len().saturating_sub(4)..].iter().collect()
    };
    format!("{prefix}…{tail}")
}
