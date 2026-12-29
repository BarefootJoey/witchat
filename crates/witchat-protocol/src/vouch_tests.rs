use super::*;

const NOW: u64 = 1_765_000_000_000;
const DAY: u64 = 24 * 60 * 60 * 1000;

fn attestation(seed: u8) -> VouchAttestation {
    VouchAttestation {
        vouchee_fingerprint: [seed; FINGERPRINT_LEN],
        vouchee_signing_key: [0xbb; KEY_LEN],
        timestamp_ms: NOW,
        signature: [0x55; SIGNATURE_LEN],
    }
}

/// One TLV with a one-byte length.
fn tlv(tag: u8, value: &[u8]) -> Vec<u8> {
    let mut out = vec![tag, value.len() as u8];
    out.extend_from_slice(value);
    out
}

#[test]
fn round_trips_and_names_the_fingerprint() {
    let a = attestation(0xaa);
    assert_eq!(VouchAttestation::decode(&a.encode()), Some(a.clone()));
    assert_eq!(a.fingerprint_hex(), "aa".repeat(32));
}

#[test]
fn the_signed_bytes_are_context_fingerprint_key_and_big_endian_time() {
    let a = attestation(0xaa);
    let mut expected = b"bitchat-vouch-v1".to_vec();
    expected.extend_from_slice(&[0xaa; 32]);
    expected.extend_from_slice(&[0xbb; 32]);
    expected.extend_from_slice(&NOW.to_be_bytes());
    assert_eq!(a.signable_bytes(), expected);
}

#[test]
fn unknown_fields_are_skipped_and_the_last_repeat_wins() {
    let a = attestation(0xaa);
    let mut bytes = a.encode();
    bytes.extend(tlv(0x7f, &[1, 2]));
    assert_eq!(VouchAttestation::decode(&bytes), Some(a.clone()));
    bytes.extend(tlv(T_TIMESTAMP, &(NOW + 1).to_be_bytes()));
    assert_eq!(VouchAttestation::decode(&bytes).map(|d| d.timestamp_ms), Some(NOW + 1));
}

#[test]
fn truncation_missing_fields_and_a_trailing_byte_are_rejected() {
    let bytes = attestation(0xaa).encode();
    assert_eq!(VouchAttestation::decode(&bytes[..bytes.len() - 1]), None);
    assert_eq!(VouchAttestation::decode(&[0x01, 0x20]), None);
    assert_eq!(VouchAttestation::decode(&[]), None);
    let mut trailing = bytes.clone();
    trailing.push(0x7f);
    assert_eq!(VouchAttestation::decode(&trailing), None);
    let without_signature = bytes[..bytes.len() - (2 + SIGNATURE_LEN)].to_vec();
    assert_eq!(VouchAttestation::decode(&without_signature), None);
}

#[test]
fn a_field_of_the_wrong_size_rejects_the_attestation() {
    for (tag, len) in [(T_FINGERPRINT, 16), (T_SIGNING_KEY, 31), (T_TIMESTAMP, 4), (T_SIGNATURE, 63)] {
        let mut bytes = attestation(0xaa).encode();
        bytes.extend(tlv(tag, &vec![0; len]));
        assert_eq!(VouchAttestation::decode(&bytes), None, "tag {tag:#x} with {len} bytes");
    }
}

#[test]
fn the_window_is_thirty_days_back_and_an_hour_ahead() {
    let at = |timestamp_ms| VouchAttestation { timestamp_ms, ..attestation(1) };
    assert!(!at(NOW).is_expired(NOW));
    assert!(!at(NOW - 30 * DAY).is_expired(NOW));
    assert!(at(NOW - 31 * DAY).is_expired(NOW));
    assert!(!at(NOW + MAX_CLOCK_SKEW_MS).is_expired(NOW));
    assert!(at(NOW + 2 * MAX_CLOCK_SKEW_MS).is_expired(NOW));
}

#[test]
fn a_batch_round_trips_and_refuses_empty_or_oversized_lists() {
    let three: Vec<_> = (1..=3).map(attestation).collect();
    let bytes = encode_batch(&three).unwrap();
    assert_eq!(bytes[0], 3);
    assert_eq!(decode_batch(&bytes), three);
    assert_eq!(encode_batch(&[]), None);
    let seventeen: Vec<_> = (1..=17).map(attestation).collect();
    assert_eq!(encode_batch(&seventeen), None);
}

#[test]
fn a_batch_that_lies_about_its_count_is_read_only_up_to_the_cap() {
    let seventeen: Vec<_> = (1..=17).map(attestation).collect();
    let mut bytes = vec![17];
    for a in &seventeen {
        let encoded = a.encode();
        bytes.extend_from_slice(&(encoded.len() as u16).to_be_bytes());
        bytes.extend(encoded);
    }
    assert_eq!(decode_batch(&bytes), seventeen[..MAX_BATCH].to_vec());
}

#[test]
fn a_malformed_entry_is_skipped_and_a_truncated_one_ends_the_batch() {
    let good = attestation(9);
    let encoded = good.encode();
    let mut mixed = vec![2, 0x00, 0x03, 0xde, 0xad, 0xbe];
    mixed.extend_from_slice(&(encoded.len() as u16).to_be_bytes());
    mixed.extend(encoded.clone());
    assert_eq!(decode_batch(&mixed), vec![good.clone()]);

    let mut truncated = vec![2];
    truncated.extend_from_slice(&(encoded.len() as u16).to_be_bytes());
    truncated.extend(encoded.clone());
    truncated.extend_from_slice(&(encoded.len() as u16).to_be_bytes());
    truncated.extend_from_slice(&encoded[..10]);
    assert_eq!(decode_batch(&truncated), vec![good]);

    assert!(decode_batch(&[]).is_empty());
    assert!(decode_batch(&[5]).is_empty());
}

#[test]
fn limits_match_ios() {
    assert_eq!(MAX_AGE_MS, 30 * DAY);
    assert_eq!(MAX_AGE_MS, 2_592_000_000);
    assert_eq!(MAX_CLOCK_SKEW_MS, 3_600_000);
    assert_eq!(MAX_BATCH, 16);
}

#[test]
fn a_full_batch_of_sixteen_round_trips() {
    let sixteen: Vec<_> = (1..=16).map(attestation).collect();
    assert_eq!(decode_batch(&encode_batch(&sixteen).unwrap()), sixteen);
    assert!(decode_batch(&[3]).is_empty(), "a count with no entries");
    assert!(decode_batch(&[]).is_empty());
}
