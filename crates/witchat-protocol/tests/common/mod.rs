//! Generators shared by the property tests.

#![allow(dead_code)] // Each test binary uses a different subset.

use proptest::prelude::*;

/// At least 512 cases; `PROPTEST_CASES` raises it for a deep local run.
/// Failures become named unit tests, not regression files.
pub fn config() -> ProptestConfig {
    ProptestConfig {
        cases: ProptestConfig::default().cases.max(512),
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// Any UTF-8 text of at most `max_bytes` bytes (multi-byte characters included).
pub fn text(max_bytes: usize) -> impl Strategy<Value = String> {
    proptest::collection::vec(any::<char>(), 0..=max_bytes).prop_map(move |chars| {
        let mut out = String::new();
        for c in chars {
            if out.len() + c.len_utf8() > max_bytes {
                break;
            }
            out.push(c);
        }
        out
    })
}

/// Like [`text`], but never empty.
pub fn nonempty_text(max_bytes: usize) -> impl Strategy<Value = String> {
    (any::<char>(), text(max_bytes)).prop_map(move |(first, rest)| {
        let mut out = String::from(if first.len_utf8() <= max_bytes { first } else { 'a' });
        for c in rest.chars() {
            if out.len() + c.len_utf8() > max_bytes {
                break;
            }
            out.push(c);
        }
        out
    })
}

pub fn bytes(len: std::ops::RangeInclusive<usize>) -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(any::<u8>(), len)
}

/// Arrays past 32 have no `Arbitrary`; signatures are 64 bytes.
pub fn array64() -> impl Strategy<Value = [u8; 64]> {
    (any::<[u8; 32]>(), any::<[u8; 32]>()).prop_map(|(a, b)| {
        let mut out = [0u8; 64];
        out[..32].copy_from_slice(&a);
        out[32..].copy_from_slice(&b);
        out
    })
}
