use super::*;

fn post() -> BoardPost {
    BoardPost {
        post_id: [7; POST_ID_LEN],
        geohash: "9q8yy".into(),
        content: "water point at the north gate".into(),
        author_key: [0xaa; KEY_LEN],
        nickname: "ranger".into(),
        created_at: 1_700_000_000_000,
        expires_at: 1_700_000_000_000 + 24 * 60 * 60 * 1000,
        flags: 0,
        signature: [0x55; SIGNATURE_LEN],
    }
}

fn with(edit: impl FnOnce(&mut BoardPost)) -> Vec<u8> {
    let mut p = post();
    edit(&mut p);
    BoardWire::Post(p).encode()
}

#[test]
fn a_post_and_a_tombstone_round_trip() {
    let urgent = BoardPost { flags: URGENT, ..post() };
    let decoded = BoardWire::decode(&BoardWire::Post(urgent.clone()).encode());
    assert_eq!(decoded, Some(BoardWire::Post(urgent)));
    let mesh = BoardPost { geohash: String::new(), ..post() };
    assert_eq!(BoardWire::decode(&BoardWire::Post(mesh.clone()).encode()), Some(BoardWire::Post(mesh)));
    let tomb = BoardTombstone { post_id: [7; 16], author_key: [0xaa; 32], deleted_at: 9, signature: [1; 64] };
    assert_eq!(BoardWire::decode(&BoardWire::Tombstone(tomb.clone()).encode()), Some(BoardWire::Tombstone(tomb)));
}

#[test]
fn wire_layout_matches_ios() {
    let tomb = BoardTombstone { post_id: [7; 16], author_key: [0xaa; 32], deleted_at: 0x0102, signature: [1; 64] };
    let bytes = BoardWire::Tombstone(tomb).encode();
    let mut want = vec![0x01, 0, 1, 0x02, 0x02, 0, 16];
    want.extend([7; 16]);
    want.extend([0x05, 0, 32]);
    want.extend([0xaa; 32]);
    want.extend([0x0b, 0, 8, 0, 0, 0, 0, 0, 0, 1, 2]);
    want.extend([0x0a, 0, 64]);
    want.extend([1; 64]);
    assert_eq!(bytes, want);
}

#[test]
fn signable_bytes_match_ios() {
    let p = post();
    let mut want = vec![16];
    want.extend(b"bitchat-board-v1");
    want.extend([7; 16]);
    want.extend([0, 5]);
    want.extend(b"9q8yy");
    want.extend([0, 29]);
    want.extend(b"water point at the north gate");
    want.extend([0xaa; 32]);
    want.extend([0, 6]);
    want.extend(b"ranger");
    want.extend(p.created_at.to_be_bytes());
    want.extend(p.expires_at.to_be_bytes());
    want.push(0);
    assert_eq!(p.signable_bytes(), want);

    let tomb = BoardTombstone { post_id: [7; 16], author_key: [0xaa; 32], deleted_at: 5, signature: [1; 64] };
    let mut want = vec![20];
    want.extend(b"bitchat-board-del-v1");
    want.extend([7; 16]);
    want.extend(5u64.to_be_bytes());
    assert_eq!(tomb.signable_bytes(), want);
}

#[test]
fn lifetime_is_capped_at_seven_days_and_must_be_positive() {
    let created = post().created_at;
    assert!(BoardWire::decode(&with(|p| p.expires_at = created + MAX_LIFETIME_MS)).is_some());
    assert!(BoardWire::decode(&with(|p| p.expires_at = created + MAX_LIFETIME_MS + 1)).is_none());
    assert!(BoardWire::decode(&with(|p| p.expires_at = created)).is_none());
    assert!(BoardWire::decode(&with(|p| std::mem::swap(&mut p.created_at, &mut p.expires_at))).is_none());
}

#[test]
fn content_geohash_and_nickname_limits() {
    assert!(BoardWire::decode(&with(|p| p.content = "x".repeat(CONTENT_MAX_BYTES))).is_some());
    assert!(BoardWire::decode(&with(|p| p.content = "x".repeat(CONTENT_MAX_BYTES + 1))).is_none());
    assert!(BoardWire::decode(&with(|p| p.content.clear())).is_none(), "content needs a byte");
    assert!(BoardWire::decode(&with(|p| p.geohash = "9q8yA".into())).is_none(), "A is not base32");
    assert!(BoardWire::decode(&with(|p| p.geohash = "9".repeat(GEOHASH_MAX_LEN + 1))).is_none());
    assert!(BoardWire::decode(&with(|p| p.nickname = "n".repeat(NICKNAME_MAX_BYTES + 1))).is_none());
    assert!(BoardWire::decode(&with(|p| p.nickname.clear())).is_some(), "an empty nickname is allowed");
}

#[test]
fn text_that_is_not_utf8_rejects_the_post() {
    let mut bytes = BoardWire::Post(post()).encode();
    let at = bytes.windows(5).position(|w| w == b"water").unwrap();
    bytes[at] = 0xff;
    assert!(BoardWire::decode(&bytes).is_none());
}

#[test]
fn unknown_tlvs_and_a_short_tail_are_skipped_but_a_cut_value_is_not() {
    let encoded = BoardWire::Post(post()).encode();
    let mut extra = encoded.clone();
    extra.extend([0x7f, 0, 2, 0xde, 0xad]);
    assert_eq!(BoardWire::decode(&extra), Some(BoardWire::Post(post())));
    let mut tail = encoded.clone();
    tail.push(0x7f);
    assert_eq!(BoardWire::decode(&tail), Some(BoardWire::Post(post())));
    assert!(BoardWire::decode(&encoded[..encoded.len() - 1]).is_none());
}

#[test]
fn a_wrong_sized_field_rejects_even_a_tombstone() {
    let tomb = BoardTombstone { post_id: [7; 16], author_key: [0xaa; 32], deleted_at: 9, signature: [1; 64] };
    let mut bytes = BoardWire::Tombstone(tomb).encode();
    bytes.extend([T_CONTENT, 0x02, 0x01]);
    bytes.extend([b'x'; 513]);
    assert!(BoardWire::decode(&bytes).is_none());
    assert!(BoardWire::decode(&[T_KIND, 0, 1, 0x03]).is_none(), "unknown kind");
}

#[test]
fn the_urgent_peek_matches_a_full_decode() {
    assert!(urgent_flag(&with(|p| p.flags = URGENT)));
    assert!(!urgent_flag(&with(|_| {})));
    let tomb = BoardTombstone { post_id: [7; 16], author_key: [0xaa; 32], deleted_at: 9, signature: [1; 64] };
    assert!(!urgent_flag(&BoardWire::Tombstone(tomb).encode()));
    assert!(!urgent_flag(&[]));
}

#[test]
fn is_urgent_reads_bit_zero_only() {
    assert!(!post().is_urgent());
    assert!(BoardPost { flags: URGENT, ..post() }.is_urgent());
    assert!(BoardPost { flags: 0xFF, ..post() }.is_urgent());
    assert!(!BoardPost { flags: 0xFE, ..post() }.is_urgent());
}

#[test]
fn wire_accessors_reach_into_either_kind() {
    let p = post();
    let tomb = BoardTombstone { post_id: [3; 16], author_key: [4; 32], deleted_at: 9, signature: [5; 64] };
    let (wp, wt) = (BoardWire::Post(p.clone()), BoardWire::Tombstone(tomb.clone()));
    assert_eq!((wp.post_id(), wp.author_key(), wp.signature()), (&p.post_id, &p.author_key, &p.signature));
    assert_eq!((wt.post_id(), wt.author_key(), wt.signature()), (&tomb.post_id, &tomb.author_key, &tomb.signature));
    assert_eq!(wp.signable_bytes(), p.signable_bytes());
    assert_eq!(wt.signable_bytes(), tomb.signable_bytes());
}

#[test]
fn max_lifetime_is_seven_days() {
    assert_eq!(MAX_LIFETIME_MS, 604_800_000);
}
