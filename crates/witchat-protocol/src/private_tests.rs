use super::*;

#[test]
fn content_at_the_cap_is_one_chunk() {
    let s = "a".repeat(MAX_PRIVATE_CONTENT_BYTES);
    assert_eq!(split_private_content(&s), vec![s.clone()]);
    let longer = "a".repeat(MAX_PRIVATE_CONTENT_BYTES + 1);
    assert_eq!(split_private_content(&longer), vec!["a".repeat(255), "a".to_string()]);
}

#[test]
fn empty_content_is_one_empty_chunk() {
    assert_eq!(split_private_content(""), vec![String::new()]);
    assert_eq!(split_private_content("   "), vec![String::new()]);
}

#[test]
fn splits_after_the_last_space_before_the_cap() {
    let s = format!("{} {}", "a".repeat(200), "b".repeat(100));
    assert_eq!(split_private_content(&s), vec!["a".repeat(200), "b".repeat(100)]);
}

#[test]
fn splits_after_a_multibyte_space() {
    // U+3000 (3 bytes) at byte 200: the cut goes after all three bytes.
    let s = format!("{}\u{3000}{}", "a".repeat(200), "b".repeat(100));
    assert_eq!(split_private_content(&s), vec!["a".repeat(200), "b".repeat(100)]);
}

#[test]
fn a_space_at_the_start_does_not_cut_an_empty_chunk() {
    let s = format!(" {}", "a".repeat(300));
    let chunks = split_private_content(&s);
    assert_eq!(chunks[0].len(), 255);
    assert_eq!(chunks.concat(), s);
}

#[test]
fn never_cuts_inside_a_character() {
    // 254 ASCII bytes, then a 2-byte char straddling the 255 cap.
    let s = format!("{}é{}", "a".repeat(254), "b".repeat(10));
    assert_eq!(split_private_content(&s), vec!["a".repeat(254), format!("é{}", "b".repeat(10))]);
}

#[test]
fn encode_limits_are_inclusive() {
    let ok = PrivateMessage { message_id: "i".repeat(255), content: "c".repeat(255) };
    assert_eq!(PrivateMessage::decode(&ok.encode().unwrap()), Some(ok.clone()));
    assert!(PrivateMessage { message_id: "i".repeat(256), ..ok.clone() }.encode().is_none());
    assert!(PrivateMessage { content: "c".repeat(256), ..ok }.encode().is_none());
}

#[test]
fn decode_edges() {
    let wire = PrivateMessage { message_id: "id".into(), content: "hi".into() }.encode().unwrap();
    assert!(PrivateMessage::decode(&wire[..wire.len() - 1]).is_none(), "value cut");
    let mut extra = wire.clone();
    extra.push(TLV_CONTENT);
    assert!(PrivateMessage::decode(&extra).is_some(), "lone trailing byte ignored");
    let mut unknown = wire.clone();
    unknown.extend_from_slice(&[0x7F, 0]);
    assert!(PrivateMessage::decode(&unknown).is_none(), "unknown TLV refused");
    assert!(PrivateMessage::decode(&wire[..4]).is_none(), "no content");
}

#[test]
fn exactly_255_bytes_with_a_space_stays_whole() {
    let s = format!("{} {}", "a".repeat(127), "b".repeat(127));
    assert_eq!(s.len(), 255);
    assert_eq!(split_private_content(&s), vec![s.clone()]);
}

/// `0x00 <len> id`, then `0x02 <u16 BE len> content` (iOS 2.2 `encode(allowExtendedContent:)`).
fn extended(id: &str, content: &[u8]) -> Vec<u8> {
    let mut data = vec![TLV_MESSAGE_ID, id.len() as u8];
    data.extend_from_slice(id.as_bytes());
    data.push(TLV_EXTENDED_CONTENT);
    data.extend_from_slice(&(content.len() as u16).to_be_bytes());
    data.extend_from_slice(content);
    data
}

#[test]
fn extended_content_decodes_up_to_its_cap() {
    let long = "m".repeat(MAX_EXTENDED_CONTENT_BYTES);
    let pm = PrivateMessage::decode(&extended("id", long.as_bytes())).expect("16,000 bytes is allowed");
    assert_eq!((pm.message_id.as_str(), pm.content.len()), ("id", MAX_EXTENDED_CONTENT_BYTES));
    let short = PrivateMessage::decode(&extended("id", b"hi")).unwrap();
    assert_eq!(short.content, "hi", "a short value under 0x02 is fine too");
    let over = "m".repeat(MAX_EXTENDED_CONTENT_BYTES + 1);
    assert!(PrivateMessage::decode(&extended("id", over.as_bytes())).is_none(), "past the cap");
}

#[test]
fn extended_length_is_big_endian_and_bounded_by_the_data() {
    // 0x0100 = 256 bytes: little-endian would read 1.
    let content = "x".repeat(256);
    assert_eq!(PrivateMessage::decode(&extended("id", content.as_bytes())).unwrap().content, content);
    let wire = extended("id", content.as_bytes());
    assert!(PrivateMessage::decode(&wire[..wire.len() - 1]).is_none(), "value cut");
    let header_cut = [TLV_MESSAGE_ID, 1, b'i', TLV_EXTENDED_CONTENT, 0x01];
    assert!(PrivateMessage::decode(&header_cut).is_none(), "length cut after one byte");
}

#[test]
fn a_repeated_field_or_bad_utf8_is_refused() {
    let wire = PrivateMessage { message_id: "id".into(), content: "hi".into() }.encode().unwrap();
    let mut two_contents = wire.clone();
    two_contents.extend_from_slice(&[TLV_CONTENT, 1, b'x']);
    assert!(PrivateMessage::decode(&two_contents).is_none(), "second 0x01");
    let mut mixed = wire.clone();
    mixed.extend_from_slice(&[TLV_EXTENDED_CONTENT, 0, 1, b'x']);
    assert!(PrivateMessage::decode(&mixed).is_none(), "0x01 then 0x02");
    let mut two_ids = wire.clone();
    two_ids.extend_from_slice(&[TLV_MESSAGE_ID, 1, b'y']);
    assert!(PrivateMessage::decode(&two_ids).is_none(), "second id");
    let bad = [TLV_MESSAGE_ID, 1, b'i', TLV_CONTENT, 1, 0xFF];
    assert!(PrivateMessage::decode(&bad).is_none(), "content not UTF-8");
    let bad_id = [TLV_MESSAGE_ID, 1, 0xFF, TLV_CONTENT, 1, b'x'];
    assert!(PrivateMessage::decode(&bad_id).is_none(), "id not UTF-8");
}

#[test]
fn a_dm_fits_up_to_sixteen_pieces() {
    assert_eq!(MAX_PRIVATE_PARTS, 16);
    let full = "a".repeat(MAX_PRIVATE_PARTS * MAX_PRIVATE_CONTENT_BYTES);
    assert!(private_fits(&full));
    assert!(!private_fits(&format!("{full}a")));
    assert!(private_fits("hi"));
}
