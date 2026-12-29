use super::*;

/// flags, timestamp, then length-prefixed id and sender, then content.
fn frame(flags: u8, id: &[u8], sender: &[u8], content: &[u8]) -> Vec<u8> {
    let mut d = vec![flags];
    d.extend_from_slice(&0x0102_0304_0506_0708u64.to_be_bytes());
    d.push(id.len() as u8);
    d.extend_from_slice(id);
    d.push(sender.len() as u8);
    d.extend_from_slice(sender);
    d.extend_from_slice(&(content.len() as u16).to_be_bytes());
    d.extend_from_slice(content);
    d
}

fn full() -> ChatMessage {
    ChatMessage {
        id: "id-1".into(),
        sender: "alice".into(),
        content: "hello".into(),
        timestamp_ms: 1_700_000_000_123,
        is_relay: true,
        original_sender: Some("bob".into()),
        is_private: true,
        recipient_nickname: Some("carol".into()),
        sender_peer_id: Some("0011223344556677".into()),
        mentions: Some(vec!["dave".into(), "erin".into()]),
        is_bridged: true,
    }
}

#[test]
fn every_flag_and_field_roundtrips() {
    let msg = full();
    assert_eq!(ChatMessage::decode(&msg.encode()).unwrap(), msg);
    // Each flag on its own, so one flag's bit can't stand in for another.
    let bare = ChatMessage { mentions: None, ..ChatMessage::public("a", "b", None) };
    for set in [
        |m: &mut ChatMessage| m.is_relay = true,
        |m: &mut ChatMessage| m.is_private = true,
        |m: &mut ChatMessage| m.original_sender = Some("o".into()),
        |m: &mut ChatMessage| m.recipient_nickname = Some("r".into()),
        |m: &mut ChatMessage| m.sender_peer_id = Some("p".into()),
        |m: &mut ChatMessage| m.mentions = Some(vec!["m".into()]),
        |m: &mut ChatMessage| m.is_bridged = true,
    ] {
        let mut m = bare.clone();
        set(&mut m);
        assert_eq!(ChatMessage::decode(&m.encode()).unwrap(), m);
    }
}

#[test]
fn flag_bits_match_ios() {
    let enc = full().encode();
    assert_eq!(enc[0], 0x7F);
    assert_eq!(&enc[1..9], &1_700_000_000_123u64.to_be_bytes());
}

#[test]
fn empty_mentions_are_not_flagged() {
    let mut m = full();
    m.mentions = Some(vec![]);
    let empty = m.encode();
    assert_eq!(empty[0] & FLAG_MENTIONS, 0);
    m.mentions = None;
    assert_eq!(empty, m.encode(), "no count byte without the flag");
}

#[test]
fn smallest_message_is_13_bytes() {
    let d = frame(0, b"", b"", b"");
    assert_eq!(d.len(), 13);
    let m = ChatMessage::decode(&d).unwrap();
    assert_eq!((m.id.as_str(), m.sender.as_str(), m.content.as_str()), ("", "", ""));
    assert_eq!(m.timestamp_ms, 0x0102_0304_0506_0708);
    assert!(ChatMessage::decode(&d[..12]).is_none());
}

#[test]
fn every_length_must_fit() {
    let d = frame(0, b"id", b"al", b"hey");
    assert!(ChatMessage::decode(&d).is_some());
    // Content one byte short, then the content length field cut.
    assert!(ChatMessage::decode(&d[..d.len() - 1]).is_none());
    // id claims more than is there; sender length byte missing.
    let mut bad = d.clone();
    bad[9] = 200;
    assert!(ChatMessage::decode(&bad).is_none());
    let cut = frame(0, b"0123456789", b"", b"");
    assert!(ChatMessage::decode(&cut[..cut.len() - 3]).is_none());
}

#[test]
fn content_ends_exactly_at_the_data_end() {
    let d = frame(0, b"", b"", b"abc");
    assert_eq!(ChatMessage::decode(&d).unwrap().content, "abc");
}

#[test]
fn optional_strings_are_read_in_order() {
    let mut d = frame(FLAG_ORIGINAL_SENDER | FLAG_RECIPIENT_NICK | FLAG_SENDER_PEER, b"", b"", b"");
    for s in [&b"orig"[..], b"recip", b"peer"] {
        d.push(s.len() as u8);
        d.extend_from_slice(s);
    }
    let m = ChatMessage::decode(&d).unwrap();
    assert_eq!(m.original_sender.as_deref(), Some("orig"));
    assert_eq!(m.recipient_nickname.as_deref(), Some("recip"));
    assert_eq!(m.sender_peer_id.as_deref(), Some("peer"));
}

#[test]
fn flagged_optional_string_that_is_missing_reads_as_none() {
    let d = frame(FLAG_ORIGINAL_SENDER | FLAG_RECIPIENT_NICK, b"", b"", b"");
    let m = ChatMessage::decode(&d).unwrap();
    assert_eq!((m.original_sender, m.recipient_nickname), (None, None));
}

#[test]
fn mentions_keep_the_ones_that_parse() {
    let mut d = frame(FLAG_MENTIONS, b"", b"", b"");
    d.extend_from_slice(&[3, 1, b'a', 1, b'b', 9, b'c']); // third claims 9 bytes
    assert_eq!(ChatMessage::decode(&d).unwrap().mentions, Some(vec!["a".to_string(), "b".to_string()]));
    // Flag set but no count byte: no mentions at all.
    let d = frame(FLAG_MENTIONS, b"", b"", b"");
    assert_eq!(ChatMessage::decode(&d).unwrap().mentions, None);
}

#[test]
fn long_fields_are_truncated_not_wrapped() {
    let mut m = full();
    m.sender = "s".repeat(300);
    m.content = "c".repeat(70_000);
    m.mentions = Some(vec!["m".into(); 300]);
    let d = ChatMessage::decode(&m.encode()).unwrap();
    assert_eq!(d.sender.len(), 255);
    assert_eq!(d.content.len(), 65_535);
    assert_eq!(d.mentions.unwrap().len(), 255);
}

#[test]
fn truncation_never_splits_a_character() {
    // 254 + 2 bytes: the 255-byte cut would land inside the "é".
    let mut m = full();
    m.sender = format!("{}é", "s".repeat(254));
    m.original_sender = Some(format!("{}€", "o".repeat(253))); // 253 + 3
    m.content = format!("{}é", "c".repeat(65_534));
    let d = ChatMessage::decode(&m.encode()).unwrap();
    assert_eq!(d.sender, "s".repeat(254));
    assert_eq!(d.original_sender.unwrap(), "o".repeat(253));
    assert_eq!(d.content, "c".repeat(65_534));
}

#[test]
fn a_character_ending_at_the_limit_is_kept() {
    let mut m = full();
    m.sender = format!("{}é", "s".repeat(253));
    m.content = format!("{}é", "c".repeat(65_533));
    let d = ChatMessage::decode(&m.encode()).unwrap();
    assert_eq!(d.sender, m.sender);
    assert_eq!(d.content, m.content);
}

#[test]
fn trailing_bytes_are_not_mentions_without_the_flag() {
    let mut d = frame(0, b"", b"", b"");
    d.extend_from_slice(&[1, 1, b'a']);
    assert_eq!(ChatMessage::decode(&d).unwrap().mentions, None);
}

#[test]
fn a_cut_content_length_field_is_refused() {
    let d = frame(0, b"ab", b"", b"");
    assert_eq!(d.len(), 15);
    assert!(ChatMessage::decode(&d[..14]).is_none());
}
