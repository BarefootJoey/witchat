use super::*;

#[test]
fn types_and_since_roundtrip_like_ios() {
    let ask = RequestSync {
        p: 7,
        m: 384,
        data: vec![1, 2],
        types: Some(PUBLIC_MESSAGES),
        since: Some(0x0102),
        fragment_ids: None,
    };
    let wire = ask.encode();
    assert_eq!(
        wire,
        [
            &[0x01, 0, 1, 7][..],
            &[0x02, 0, 4, 0, 0, 1, 0x80],
            &[0x03, 0, 2, 1, 2],
            &[0x04, 0, 1, 0x03],
            &[0x05, 0, 8, 0, 0, 0, 0, 0, 0, 1, 2],
        ]
        .concat()
    );
    assert_eq!(RequestSync::decode(&wire), Some(ask));
    let wide = RequestSync { types: Some(1 << 9), ..RequestSync::empty_ask() };
    assert_eq!(&wide.encode()[wide.encode().len() - 5..], &[0x04, 0, 2, 0x00, 0x02], "bit 9 widens to two bytes");
}

#[test]
fn missing_types_mean_public_messages() {
    let ask = RequestSync::empty_ask();
    assert!(ask.wants(MessageType::Announce) && ask.wants(MessageType::Message));
    assert!(!ask.wants(MessageType::Fragment));
    assert!(!ask.wants(MessageType::CourierEnvelope), "never gossiped");
}

#[test]
fn fragment_ids_travel_as_ios_hex_list() {
    let ids = vec![[0xAB; 8], [1, 2, 3, 4, 5, 6, 7, 8]];
    let ask = RequestSync { fragment_ids: Some(ids.clone()), ..RequestSync::empty_ask() };
    let wire = ask.encode();
    let tail = b"abababababababab,0102030405060708";
    assert_eq!(&wire[wire.len() - tail.len() - 3..wire.len() - tail.len()], &[0x06, 0, tail.len() as u8]);
    assert!(wire.ends_with(tail));
    assert_eq!(RequestSync::decode(&wire).unwrap().fragment_ids, Some(ids));

    let mut messy = RequestSync::empty_ask().encode();
    let text = b"zz,0102030405060708,0102030405060708,abc";
    messy.extend_from_slice(&[0x06, 0, text.len() as u8]);
    messy.extend_from_slice(text);
    assert_eq!(
        RequestSync::decode(&messy).unwrap().fragment_ids,
        Some(vec![[1, 2, 3, 4, 5, 6, 7, 8]]),
        "bad tokens skipped"
    );

    let many = RequestSync { fragment_ids: Some(vec![[7; 8]; 70]), ..RequestSync::empty_ask() };
    let tlv_len = many.encode().len() - RequestSync::empty_ask().encode().len() - 3;
    assert_eq!(tlv_len, MAX_FRAGMENT_IDS * 17 - 1);
}

#[test]
fn rejects_out_of_range_p() {
    let mut ask = RequestSync::empty_ask();
    ask.p = 33;
    assert_eq!(RequestSync::decode(&ask.encode()), None);
}

fn tlv(typ: u8, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    put_tlv(&mut out, typ, value);
    out
}

/// A minimal valid ask (P 5, M 2, one data byte) followed by `extra`.
fn ask_with(extra: &[u8]) -> Vec<u8> {
    [tlv(TLV_P, &[5]), tlv(TLV_M, &2u32.to_be_bytes()), tlv(TLV_DATA, &[0xAA]), extra.to_vec()].concat()
}

#[test]
fn sync_bits_match_ios() {
    use MessageType as T;
    let types = [
        T::Announce,
        T::Message,
        T::Leave,
        T::NoiseHandshake,
        T::NoiseEncrypted,
        T::Fragment,
        T::RequestSync,
        T::FileTransfer,
        T::BoardPost,
        T::PrekeyBundle,
        T::GroupMessage,
    ];
    for (bit, ty) in types.into_iter().enumerate() {
        assert_eq!(sync_bit(ty), Some(bit as u32), "{ty:?}");
    }
    assert_eq!(sync_bit(T::CourierEnvelope), None);
    assert_eq!(PUBLIC_MESSAGES, 0b11);
}

#[test]
fn explicit_types_replace_the_default() {
    let ask = RequestSync { types: Some(1 << 10), ..RequestSync::empty_ask() };
    assert!(ask.wants(MessageType::GroupMessage));
    assert!(!ask.wants(MessageType::Announce));
}

#[test]
fn empty_filter_is_no_data_or_m_of_one() {
    let base = RequestSync { m: 2, data: vec![1], ..RequestSync::empty_ask() };
    assert!(!base.is_empty_filter());
    assert!(RequestSync { data: vec![], ..base.clone() }.is_empty_filter());
    assert!(RequestSync { m: 1, ..base }.is_empty_filter());
    assert!(RequestSync::empty_ask().is_empty_filter());
}

#[test]
fn types_encode_in_the_fewest_little_endian_bytes() {
    let tail = |types: u64| {
        let wire = RequestSync { types: Some(types), ..RequestSync::empty_ask() }.encode();
        wire[RequestSync::empty_ask().encode().len()..].to_vec()
    };
    assert_eq!(tail(0), Vec::<u8>::new(), "zero is left out");
    assert_eq!(tail(0xFF), vec![TLV_TYPES, 0, 1, 0xFF]);
    assert_eq!(tail(0x0201), vec![TLV_TYPES, 0, 2, 0x01, 0x02]);
    assert_eq!(tail(1 << 63), [&[TLV_TYPES, 0, 8][..], &[0, 0, 0, 0, 0, 0, 0, 0x80]].concat());
    for types in [0xFF, 0x0201, 1 << 63, u64::MAX] {
        let ask = RequestSync { types: Some(types), ..RequestSync::empty_ask() };
        assert_eq!(RequestSync::decode(&ask.encode()).unwrap().types, Some(types));
    }
}

#[test]
fn p_must_be_1_to_32_and_m_nonzero() {
    for (p, ok) in [(0u8, false), (1, true), (32, true), (33, false)] {
        let wire = [tlv(TLV_P, &[p]), tlv(TLV_M, &2u32.to_be_bytes()), tlv(TLV_DATA, &[])].concat();
        assert_eq!(RequestSync::decode(&wire).is_some(), ok, "p {p}");
    }
    let m0 = [tlv(TLV_P, &[5]), tlv(TLV_M, &0u32.to_be_bytes()), tlv(TLV_DATA, &[])].concat();
    assert!(RequestSync::decode(&m0).is_none());
}

#[test]
fn p_m_and_data_are_required_at_their_exact_lengths() {
    let p = tlv(TLV_P, &[5]);
    let m = tlv(TLV_M, &2u32.to_be_bytes());
    let d = tlv(TLV_DATA, &[]);
    assert!(RequestSync::decode(&[p.clone(), m.clone()].concat()).is_none(), "no data");
    assert!(RequestSync::decode(&[p.clone(), d.clone()].concat()).is_none(), "no m");
    assert!(RequestSync::decode(&[m.clone(), d.clone()].concat()).is_none(), "no p");
    assert!(RequestSync::decode(&[tlv(TLV_P, &[5, 5]), m.clone(), d.clone()].concat()).is_none(), "2-byte p");
    assert!(RequestSync::decode(&[p, tlv(TLV_M, &[0, 0, 2]), d].concat()).is_none(), "3-byte m");
}

#[test]
fn filter_data_cap_is_inclusive_and_fatal() {
    let at = [tlv(TLV_P, &[5]), tlv(TLV_M, &2u32.to_be_bytes()), tlv(TLV_DATA, &[1; MAX_FILTER_BYTES])].concat();
    assert_eq!(RequestSync::decode(&at).unwrap().data.len(), MAX_FILTER_BYTES);
    let over = [tlv(TLV_P, &[5]), tlv(TLV_M, &2u32.to_be_bytes()), tlv(TLV_DATA, &[1; MAX_FILTER_BYTES + 1])].concat();
    assert!(RequestSync::decode(&over).is_none());
}

#[test]
fn odd_sized_types_and_since_are_ignored() {
    let r = RequestSync::decode(&ask_with(&[tlv(TLV_TYPES, &[1; 9]), tlv(TLV_SINCE, &[1; 7])].concat())).unwrap();
    assert_eq!((r.types, r.since), (None, None));
    let r = RequestSync::decode(&ask_with(&tlv(TLV_TYPES, &[]))).unwrap();
    assert_eq!(r.types, None);
    let r = RequestSync::decode(&ask_with(&[tlv(TLV_TYPES, &[1; 8]), tlv(TLV_SINCE, &[1; 8])].concat())).unwrap();
    assert_eq!((r.types, r.since), (Some(0x0101_0101_0101_0101), Some(0x0101_0101_0101_0101)));
}

#[test]
fn tlv_framing_edges() {
    let base = RequestSync::decode(&ask_with(&[])).unwrap();
    assert_eq!(RequestSync::decode(&ask_with(&[0x7F, 0])), Some(base.clone()), "two trailing bytes");
    assert_eq!(RequestSync::decode(&ask_with(&[0x7F, 0, 0])), Some(base), "empty unknown TLV at the end");
    assert!(RequestSync::decode(&ask_with(&[0x7F, 0, 2, 9])).is_none(), "runs past the end");
}

#[test]
fn fragment_id_list_cap_is_inclusive_and_oversize_is_ignored() {
    let ids: Vec<String> = (0..MAX_FRAGMENT_IDS).map(|i| format!("{i:016x}")).collect();
    let mut text = ids.join(",");
    assert_eq!(text.len(), 1019);
    text.push_str(",zzzz"); // 1024 bytes; the 61st token is past the take anyway
    let r = RequestSync::decode(&ask_with(&tlv(TLV_FRAGMENT_IDS, text.as_bytes()))).unwrap();
    assert_eq!(r.fragment_ids.map(|v| v.len()), Some(MAX_FRAGMENT_IDS));
    text.push('z');
    let r = RequestSync::decode(&ask_with(&tlv(TLV_FRAGMENT_IDS, text.as_bytes()))).unwrap();
    assert_eq!(r.fragment_ids, None, "1025 bytes ignored, not fatal");
}

#[test]
fn fragment_ids_take_the_first_sixty_tokens_and_drop_repeats() {
    let mut tokens: Vec<String> = (0..MAX_FRAGMENT_IDS as u64).map(|i| format!("{i:016x}")).collect();
    tokens[1] = tokens[0].clone();
    tokens.push(format!("{:016x}", 999));
    let ids = decode_fragment_ids(tokens.join(",").as_bytes()).unwrap();
    assert_eq!(ids.len(), MAX_FRAGMENT_IDS - 1, "repeat dropped, 61st not read");
    assert!(!ids.contains(&999u64.to_be_bytes()));
    assert_eq!(decode_fragment_ids(b"zz"), None);
    assert_eq!(decode_fragment_ids(&[0xFF; 16]), None, "not UTF-8");
    assert_eq!(decode_fragment_ids(b"zzzzzzzzzzzzzzzz"), None, "16 chars, not hex");
}
