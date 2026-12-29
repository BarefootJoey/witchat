use super::*;
use crate::message_type::MessageType;

const MESSAGE: u8 = MessageType::Message as u8;

/// Every byte value once per 256, so `should_compress` declines it.
fn incompressible(len: usize) -> Vec<u8> {
    (0..len).map(|i| i as u8).collect()
}

#[test]
fn equality_covers_every_field_a_peer_sees_and_not_the_wire_cache() {
    let mut base = Packet::new(MESSAGE, [1; 8], b"hi".to_vec()).with_recipient([2; 8]);
    base.signature = Some([5; 64]);
    base.route = Some(vec![[3; 8]]);
    let changes: [fn(&mut Packet); 10] = [
        |p| p.version = 2,
        |p| p.type_id ^= 1,
        |p| p.sender_id[0] ^= 1,
        |p| p.recipient_id = None,
        |p| p.timestamp += 1,
        |p| p.payload.push(0),
        |p| p.signature = None,
        |p| p.ttl ^= 1,
        |p| p.route = None,
        |p| p.is_rsr = !p.is_rsr,
    ];
    for (n, change) in changes.iter().enumerate() {
        let mut other = base.clone();
        change(&mut other);
        assert_ne!(base, other, "field {n} must count");
    }
    let mut cached = base.clone();
    cached.wire_payload = Some(WirePayload::retained(vec![1], true, [0; 32]));
    assert_eq!(base, cached);
}

#[test]
fn retained_bytes_count_the_payload_and_its_wire_stream() {
    let packet = Packet::new(MESSAGE, [1; 8], b"x".repeat(500));
    assert_eq!(packet.retained_payload_bytes(), 500);
    let decoded = Packet::decode(&packet.encode(false).unwrap()).unwrap();
    let stream = decoded.wire_payload.as_ref().unwrap().retained_bytes().len();
    assert!(stream > 1);
    assert_eq!(decoded.retained_payload_bytes(), 500 + stream);
}

#[test]
fn verification_adds_the_stride_preimage_only_where_it_differs() {
    let short = Packet::new(MESSAGE, [1; 8], b"hi".to_vec());
    assert_eq!(short.signing_preimages_for_verification(), vec![short.encode_for_signing().unwrap()]);

    // 600 unsigned bytes: the 1.x rule leaves them unpadded (1024 is more
    // than 255 away), the stride pads to 768.
    let long = Packet::new(MESSAGE, [1; 8], incompressible(578));
    let preimages = long.signing_preimages_for_verification();
    assert_eq!(preimages.len(), 2);
    assert_eq!(preimages[0], long.encode_for_signing().unwrap());
    assert_eq!((preimages[0].len(), preimages[1].len()), (600, 768));

    let mut unencodable = short;
    unencodable.version = 3;
    assert!(unencodable.signing_preimages_for_verification().is_empty());
}

#[test]
fn ttl_decrements_to_zero_and_reports_whether_to_relay() {
    let mut packet = Packet::new(MESSAGE, [1; 8], Vec::new()).with_ttl(2);
    assert!(packet.decrement_ttl());
    assert_eq!(packet.ttl, 1);
    assert!(!packet.decrement_ttl(), "TTL 0 is not relayed");
    assert_eq!(packet.ttl, 0);
    assert!(!packet.decrement_ttl());
    assert_eq!(packet.ttl, 0);
}

#[test]
fn now_is_a_plausible_unix_time_in_millis() {
    let now = now_millis();
    assert!((1_700_000_000_000..4_000_000_000_000).contains(&now), "{now}");
}

#[test]
fn ids_pad_and_truncate_and_trailing_nulls_trim() {
    assert_eq!(pad_id(b"ab", 4), b"ab\0\0");
    assert_eq!(pad_id(b"abcd", 4), b"abcd");
    assert_eq!(pad_id(b"abcdef", 4), b"abcd");
    assert_eq!(trim_nulls(&[1, 0, 2, 0, 0]), [1, 0, 2]);
    assert_eq!(trim_nulls(&[1, 2]), [1, 2]);
    assert!(trim_nulls(&[0, 0]).is_empty());
}
