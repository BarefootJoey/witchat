use super::*;

fn carrier(direction: CarrierDirection) -> NostrCarrier {
    NostrCarrier::new(direction, "u4pruyd", br#"{"id":"ab"}"#.to_vec()).unwrap()
}

#[test]
fn encodes_ios_tlv_bytes() {
    let bytes = carrier(CarrierDirection::ToGateway).encode();
    let mut want = vec![0x01, 0x00, 0x01, 0x01, 0x02, 0x00, 0x07];
    want.extend_from_slice(b"u4pruyd");
    want.extend_from_slice(&[0x03, 0x00, 0x0b]);
    want.extend_from_slice(br#"{"id":"ab"}"#);
    assert_eq!(bytes, want);
}

#[test]
fn round_trips_every_direction() {
    for direction in [
        CarrierDirection::ToGateway,
        CarrierDirection::FromGateway,
        CarrierDirection::ToBridge,
        CarrierDirection::FromBridge,
    ] {
        let sent = carrier(direction);
        assert_eq!(NostrCarrier::decode(&sent.encode()), Some(sent));
    }
    assert!(CarrierDirection::ToGateway.is_uplink() && CarrierDirection::ToBridge.is_uplink());
    assert!(!CarrierDirection::FromGateway.is_uplink() && !CarrierDirection::FromBridge.is_uplink());
}

#[test]
fn skips_unknown_tlvs_and_keeps_the_last_duplicate() {
    let mut bytes = vec![0x7f, 0x00, 0x02, 0xaa, 0xbb];
    bytes.extend(carrier(CarrierDirection::FromGateway).encode());
    bytes.extend_from_slice(&[0x02, 0x00, 0x02]);
    bytes.extend_from_slice(b"9q");
    let decoded = NostrCarrier::decode(&bytes).unwrap();
    assert_eq!(decoded.direction, CarrierDirection::FromGateway);
    assert_eq!(decoded.geohash, "9q");
}

#[test]
fn refuses_malformed_input() {
    let good = carrier(CarrierDirection::ToGateway).encode();
    for cut in 1..good.len() {
        assert_eq!(NostrCarrier::decode(&good[..cut]), None, "truncated at {cut}");
    }
    let mut bad_direction = good.clone();
    bad_direction[3] = 0x05;
    assert_eq!(NostrCarrier::decode(&bad_direction), None, "unknown direction");
    let wide_direction = [&[0x01, 0x00, 0x02, 0x01, 0x01][..], &good[4..]].concat();
    assert_eq!(NostrCarrier::decode(&wide_direction), None, "two-byte direction");
    let missing_event = &good[..14];
    assert_eq!(NostrCarrier::decode(missing_event), None, "no event");
    let bad_utf8 = [&good[..7], &[0xff; 7][..], &good[14..]].concat();
    assert_eq!(NostrCarrier::decode(&bad_utf8), None, "geohash not UTF-8");
}

#[test]
fn enforces_the_ios_size_limits() {
    let event = || b"{}".to_vec();
    assert!(NostrCarrier::new(CarrierDirection::ToGateway, "", event()).is_none());
    assert!(NostrCarrier::new(CarrierDirection::ToGateway, "0123456789bc", event()).is_some());
    assert!(NostrCarrier::new(CarrierDirection::ToGateway, "0123456789bcd", event()).is_none());
    assert!(NostrCarrier::new(CarrierDirection::ToGateway, "u4", Vec::new()).is_none());
    assert!(NostrCarrier::new(CarrierDirection::ToGateway, "u4", vec![b' '; MAX_EVENT_JSON_BYTES]).is_some());
    let big =
        NostrCarrier { direction: CarrierDirection::ToGateway, geohash: "u4".into(), event_json: vec![b' '; 16385] };
    assert_eq!(NostrCarrier::decode(&big.encode()), None, "decode applies the cap");
}

#[test]
fn limits_match_ios() {
    assert_eq!((MAX_EVENT_JSON_BYTES, MAX_GEOHASH_LEN), (16_384, 12));
}
