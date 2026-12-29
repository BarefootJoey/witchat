//! Who a typed or passed token names. Nicknames are chosen by their owners
//! and are not unique, so an exact id always wins over a nickname, and a
//! nickname (or an id prefix) counts only when exactly one candidate has it.
//! Otherwise a peer could take another's id as its nickname, or copy a
//! nickname, and receive what was meant for someone else. A token shaped
//! like a whole peer id is never read as a nickname at all. As iOS
//! `NicknameLookup`, a nickname may carry the people list's `#abcd` suffix
//! (the first four hex digits of the peer id) to tell colliding names apart.

/// The one item `token` names: an exact id first (any case), else the one
/// whose nickname is `token` or `nickname#abcd` (any case), else, with `prefix`, the one whose
/// id starts with it. An empty or ambiguous token names nobody.
pub(crate) fn pick<T: Copy>(
    items: impl IntoIterator<Item = T> + Clone,
    token: &str,
    id_of: impl Fn(&T) -> &str,
    nick_of: impl Fn(&T) -> &str,
    prefix: bool,
) -> Option<T> {
    if token.is_empty() {
        return None;
    }
    let only = |found: Vec<T>| (found.len() == 1).then(|| found[0]);
    if let Some(item) = items.clone().into_iter().find(|i| id_of(i).eq_ignore_ascii_case(token)) {
        return Some(item);
    }
    if !is_peer_id(token) {
        let named: Vec<T> = items.clone().into_iter().filter(|i| names(token, nick_of(i), id_of(i))).collect();
        if !named.is_empty() {
            return only(named);
        }
    }
    let lower = token.to_ascii_lowercase();
    prefix.then(|| only(items.into_iter().filter(|i| id_of(i).to_ascii_lowercase().starts_with(&lower)).collect()))?
}

/// `token` is `nick`, or `nick#` and the first four hex digits of `id`.
fn names(token: &str, nick: &str, id: &str) -> bool {
    nick.eq_ignore_ascii_case(token)
        || token.rsplit_once('#').is_some_and(|(base, tail)| {
            base.eq_ignore_ascii_case(nick) && id.get(..4).is_some_and(|p| p.eq_ignore_ascii_case(tail))
        })
}

/// A whole peer id (16 hex digits) only ever names that id, never a
/// nickname someone chose to look like it.
fn is_peer_id(token: &str) -> bool {
    token.len() == 16 && token.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::pick;

    const PEERS: [(&str, &str); 4] = [
        ("0011223344556677", "alice"),
        ("aabbccddeeff0011", "0011223344556677"),
        ("1122334455667788", "bob"),
        ("1122aabbccddeeff", "BOB"),
    ];

    fn named(token: &str, prefix: bool) -> Option<&'static str> {
        pick(PEERS.iter(), token, |p| p.0, |p| p.1, prefix).map(|p| p.0)
    }

    #[test]
    fn an_exact_id_beats_a_nickname_equal_to_it() {
        assert_eq!(named("0011223344556677", false), Some("0011223344556677"));
        assert_eq!(named("0011223344556677".to_uppercase().as_str(), true), Some("0011223344556677"));
    }

    #[test]
    fn a_peer_id_is_never_read_as_a_nickname() {
        let others = [("aabbccddeeff0011", "0011223344556677")];
        assert_eq!(pick(others.iter(), "0011223344556677", |p| p.0, |p| p.1, true), None);
        let short = [("aabbccddeeff0011", "00112233445566")];
        assert!(pick(short.iter(), "00112233445566", |p| p.0, |p| p.1, false).is_some(), "not a whole id");
        let odd = [("aabbccddeeff0011", "00112233445566zz")];
        assert!(pick(odd.iter(), "00112233445566zz", |p| p.0, |p| p.1, false).is_some(), "not hex");
    }

    #[test]
    fn a_nickname_counts_only_when_one_peer_has_it() {
        assert_eq!(named("ALICE", false), Some("0011223344556677"));
        assert_eq!(named("bob", true), None, "two peers call themselves bob");
        assert_eq!(named("carol", false), None);
    }

    #[test]
    fn a_people_list_suffix_tells_colliding_nicknames_apart() {
        let peers = [("1122334455667788", "bob"), ("33445566778899aa", "bob"), ("5566778899aabbcc", "a#b")];
        let one = |token| pick(peers.iter(), token, |p| p.0, |p| p.1, false).map(|p| p.0);
        assert_eq!(one("bob"), None);
        assert_eq!(one("bob#3344"), Some("33445566778899aa"));
        assert_eq!(one("BOB#1122"), Some("1122334455667788"));
        assert_eq!(one("bob#9999"), None);
        assert_eq!(one("bob#33"), None, "the suffix is four digits");
        assert_eq!(one("carol#3344"), None);
        assert_eq!(one("a#b#5566"), Some("5566778899aabbcc"), "a nickname may hold a #");
        assert_eq!(named("BOB#1122", false), None, "both bobs in PEERS have ids starting 1122");
    }

    #[test]
    fn an_id_prefix_counts_only_when_asked_and_unique() {
        assert_eq!(named("aabb", true), Some("aabbccddeeff0011"));
        assert_eq!(named("AABB", true), Some("aabbccddeeff0011"));
        assert_eq!(named("aabb", false), None);
        assert_eq!(named("1122", true), None, "two ids start with 1122");
        assert_eq!(named("11223", true), Some("1122334455667788"));
        assert_eq!(named("", true), None);
    }
}
