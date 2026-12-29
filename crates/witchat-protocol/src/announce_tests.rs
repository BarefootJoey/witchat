use super::*;

fn base() -> Announcement {
    Announcement::new("alice", vec![0x11; 32], vec![0x22; 32])
}

fn tlv(typ: u8, value: &[u8]) -> Vec<u8> {
    let mut v = vec![typ, value.len() as u8];
    v.extend_from_slice(value);
    v
}

#[test]
fn field_limits_are_inclusive_at_255() {
    let mut a = base();
    a.nickname = "n".repeat(255);
    a.noise_public_key = vec![1; 255];
    a.signing_public_key = vec![2; 255];
    assert_eq!(Announcement::decode(&a.encode().unwrap()).unwrap(), a);

    let mut over = base();
    over.noise_public_key = vec![1; 256];
    assert!(over.encode().is_none(), "noise key");
    let mut over = base();
    over.signing_public_key = vec![2; 256];
    assert!(over.encode().is_none(), "signing key");
}

#[test]
fn neighbors_are_capped_and_empty_lists_omitted() {
    let mut a = base();
    a.direct_neighbors = Some((0..12u8).map(|i| [i; 8]).collect());
    let decoded = Announcement::decode(&a.encode().unwrap()).unwrap();
    assert_eq!(decoded.direct_neighbors.unwrap().len(), MAX_ANNOUNCE_NEIGHBORS);

    a.direct_neighbors = Some(vec![]);
    let enc = a.encode().unwrap();
    assert_eq!(enc, base().encode().unwrap(), "no neighbors TLV");
    assert_eq!(Announcement::decode(&enc).unwrap().direct_neighbors, None);
}

#[test]
fn neighbors_tlv_must_be_whole_hops() {
    let mut enc = base().encode().unwrap();
    enc.extend(tlv(TLV_NEIGHBORS, &[7; 12]));
    assert_eq!(Announcement::decode(&enc).unwrap().direct_neighbors, None, "12 bytes");
    let mut enc = base().encode().unwrap();
    enc.extend(tlv(TLV_NEIGHBORS, &[]));
    assert_eq!(Announcement::decode(&enc).unwrap().direct_neighbors, None, "empty");
    let mut enc = base().encode().unwrap();
    enc.extend(tlv(TLV_NEIGHBORS, &[7; 16]));
    assert_eq!(Announcement::decode(&enc).unwrap().direct_neighbors, Some(vec![[7; 8]; 2]));
}

#[test]
fn bridge_geohash_is_one_to_twelve_bytes() {
    let mut a = base();
    a.bridge_geohash = Some("9q8yyk8ytpxr".into());
    assert_eq!(Announcement::decode(&a.encode().unwrap()).unwrap(), a);

    for skipped in ["", "9q8yyk8ytpxr0"] {
        a.bridge_geohash = Some(skipped.into());
        assert_eq!(a.encode().unwrap(), base().encode().unwrap(), "{skipped:?} is not sent");
    }

    let mut enc = base().encode().unwrap();
    enc.extend(tlv(TLV_BRIDGE_GEOHASH, b"9q8yyk8ytpxr0"));
    assert_eq!(Announcement::decode(&enc).unwrap().bridge_geohash, None, "13 bytes ignored");
}

#[test]
fn decode_needs_the_three_required_fields() {
    let full = base().encode().unwrap();
    // Each required TLV is 2 + value bytes: nickname 7, noise 34, signing 34.
    assert!(Announcement::decode(&full[..7 + 34]).is_none(), "no signing key");
    assert!(Announcement::decode(&full[7..]).is_none(), "no nickname");
    let mut no_noise = full[..7].to_vec();
    no_noise.extend_from_slice(&full[7 + 34..]);
    assert!(Announcement::decode(&no_noise).is_none(), "no noise key");
}

#[test]
fn tlv_running_past_the_end_is_refused_but_a_lone_byte_is_ignored() {
    let mut enc = base().encode().unwrap();
    enc.extend_from_slice(&[0x7F, 3, 0, 0]);
    assert!(Announcement::decode(&enc).is_none());
    // Exactly enough bytes: an unknown TLV ending at the data end.
    let mut enc = base().encode().unwrap();
    enc.extend_from_slice(&[0x7F, 2, 0, 0]);
    assert_eq!(Announcement::decode(&enc).unwrap(), base());
    // One trailing byte cannot start a TLV header.
    let mut enc = base().encode().unwrap();
    enc.push(0x7F);
    assert_eq!(Announcement::decode(&enc).unwrap(), base());
}
