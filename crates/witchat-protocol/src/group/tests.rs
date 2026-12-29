use super::*;

fn member(seed: u8, nick: &str) -> GroupMember {
    GroupMember { fingerprint: [seed; 32], signing_key: [seed ^ 0x55; 32], nickname: nick.into(), nostr_pubkey: None }
}

fn state(members: Vec<GroupMember>) -> GroupStatePayload {
    let creator = members[0].fingerprint;
    let mut s =
        GroupStatePayload::unsigned([7; 16], "trail crew".into(), [9; 32], 1, members, creator, vec![], creator, false);
    s.signature = [0x11; 64];
    s.signature_v3 = Some([0x22; 64]);
    s
}

/// Re-frames `fields` as a TLV, for hand-built wire cases.
fn tlv(fields: &[(u8, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (tag, value) in fields {
        put(&mut out, *tag, value).unwrap();
    }
    out
}

#[test]
fn tlv_framing_rejects_truncation_and_oversize() {
    assert_eq!(parse(&[]).unwrap(), vec![]);
    assert!(parse(&[0x01, 0x00]).is_none());
    assert!(parse(&[0x01, 0x00, 0x02, 0xAA]).is_none());
    let mut out = Vec::new();
    assert!(put(&mut out, 1, &vec![0; 65_536]).is_none());
    assert!(put(&mut out, 1, &vec![0; 65_535]).is_some());
}

#[test]
fn roster_round_trips_and_rejects_trailing_bytes() {
    let roster = vec![member(1, "alice"), member(2, "bob")];
    let blob = encode_roster(&roster).unwrap();
    assert_eq!(decode_roster(&blob).unwrap(), roster);
    let mut trailing = blob.clone();
    trailing.push(0);
    assert!(decode_roster(&trailing).is_none());
    assert!(decode_roster(&blob[..blob.len() - 1]).is_none());
}

#[test]
fn roster_cap_is_enforced_both_ways() {
    let full: Vec<_> = (0..MAX_MEMBERS as u8).map(|i| member(i, "m")).collect();
    let blob = encode_roster(&full).unwrap();
    assert_eq!(decode_roster(&blob).unwrap().len(), MAX_MEMBERS);
    let mut over = full.clone();
    over.push(member(200, "x"));
    assert!(encode_roster(&over).is_none());
    // A well-formed blob that simply lists one member too many.
    let mut forged = blob;
    forged[0] = MAX_MEMBERS as u8 + 1;
    forged.extend_from_slice(&encode_roster(&[member(200, "x")]).unwrap()[1..]);
    assert!(decode_roster(&forged).is_none());
}

#[test]
fn a_multibyte_nickname_is_cut_on_a_character_boundary() {
    let blob = encode_roster(&[member(1, &"€".repeat(30))]).unwrap();
    let nick = &decode_roster(&blob).unwrap()[0].nickname;
    assert!(nick.len() <= MAX_NICKNAME_BYTES);
    assert_eq!(nick.chars().count(), 21);
    assert!(nick.chars().all(|c| c == '€'));
}

#[test]
fn a_creator_only_state_round_trips_without_admin_fields() {
    let s = state(vec![member(1, "alice"), member(2, "bob")]);
    assert!(!s.uses_v2_signing());
    let wire = s.encode().unwrap();
    assert!(parse(&wire).unwrap().iter().all(|(t, _)| ![0x09, 0x0A, 0x0B].contains(t)));
    let decoded = GroupStatePayload::decode(&wire).unwrap();
    assert_eq!(decoded, s);
    assert_eq!(decoded.admins, vec![[1; 32]]);
    assert_eq!(decoded.signer, [1; 32]);
}

#[test]
fn a_co_admin_state_carries_admins_signer_and_crew_mode() {
    let mut s = state(vec![member(1, "alice"), member(2, "bob")]);
    s.admins = vec![[1; 32], [2; 32]];
    s.signer = [2; 32];
    s.crew_mode = true;
    assert!(s.uses_v2_signing());
    let decoded = GroupStatePayload::decode(&s.encode().unwrap()).unwrap();
    assert_eq!(decoded, s);
    assert!(decoded.is_admin(&[2; 32]));
    assert!(!decoded.is_admin(&[3; 32]));
}

#[test]
fn routing_round_trips_and_needs_a_v3_signature() {
    let mut bob = member(2, "bob");
    bob.nostr_pubkey = Some([0xAB; 32]);
    let s = state(vec![member(1, "alice"), bob]);
    assert!(s.requires_v3());
    let decoded = GroupStatePayload::decode(&s.encode().unwrap()).unwrap();
    assert_eq!(decoded.members[1].nostr_pubkey, Some([0xAB; 32]));
    assert!(decoded.requires_v3());
    let unsigned = GroupStatePayload { signature_v3: None, ..s };
    assert!(GroupStatePayload::decode(&unsigned.encode().unwrap()).is_none());
}

#[test]
fn routing_that_is_not_canonical_for_the_roster_is_rejected() {
    let s = state(vec![member(1, "alice"), member(2, "bob")]);
    let base = s.encode().unwrap();
    let outsider = [&[1u8][..], &[9; 32], &[0xAB; 32]].concat();
    let mut dup = vec![2u8];
    for _ in 0..2 {
        dup.extend_from_slice(&[2; 32]);
        dup.extend_from_slice(&[0xAB; 32]);
    }
    let empty = [0u8];
    for routing in [&outsider[..], &dup[..], &empty[..]] {
        let mut wire = base.clone();
        wire.extend(tlv(&[(0x08, routing)]));
        assert!(GroupStatePayload::decode(&wire).is_none());
    }
}

#[test]
fn a_repeated_routing_or_v3_signature_rejects_the_state() {
    let mut bob = member(2, "bob");
    bob.nostr_pubkey = Some([0xAB; 32]);
    let wire = state(vec![member(1, "alice"), bob]).encode().unwrap();
    let fields = parse(&wire).unwrap();
    for tag in [0x08, 0x0C] {
        let (_, value) = fields.iter().find(|(t, _)| *t == tag).unwrap();
        let mut repeated = wire.clone();
        repeated.extend(tlv(&[(tag, value)]));
        assert!(GroupStatePayload::decode(&repeated).is_none(), "tag {tag:#x}");
    }
    // A short v3 signature rejects the state even when it is the only one.
    let lone = GroupStatePayload { signature_v3: None, ..state(vec![member(1, "alice")]) };
    let mut short = lone.encode().unwrap();
    assert!(GroupStatePayload::decode(&short).is_some());
    short.extend(tlv(&[(0x0C, &[0; 63])]));
    assert!(GroupStatePayload::decode(&short).is_none());
}

#[test]
fn a_state_missing_a_required_field_or_with_an_empty_roster_is_rejected() {
    let wire = state(vec![member(1, "alice")]).encode().unwrap();
    let fields = parse(&wire).unwrap();
    for drop in [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07] {
        let kept: Vec<_> = fields.iter().filter(|(t, _)| *t != drop).copied().collect();
        assert!(GroupStatePayload::decode(&tlv(&kept)).is_none(), "tag {drop:#x}");
    }
    let mut empty = fields.clone();
    for f in &mut empty {
        if f.0 == 0x05 {
            f.1 = &[0];
        }
    }
    assert!(GroupStatePayload::decode(&tlv(&empty)).is_none());
}

#[test]
fn wrong_size_fixed_fields_are_ignored_and_unknown_tags_skipped() {
    let s = state(vec![member(1, "alice")]);
    let mut wire = tlv(&[(0x01, &[0; 15]), (0x7F, b"future")]);
    wire.extend(s.encode().unwrap());
    wire.extend(tlv(&[(0x01, &[0; 17]), (0x0B, &[1, 1])]));
    assert_eq!(GroupStatePayload::decode(&wire).unwrap(), s);
}

#[test]
fn signing_bytes_cover_name_epoch_key_roster_and_creator() {
    let base = state(vec![member(1, "alice"), member(2, "bob")]);
    let (v1, v3) = (base.legacy_signing_bytes().unwrap(), base.v3_signing_bytes().unwrap());
    assert!(v1.starts_with(b"bitchat-group-v1"));
    assert!(v3.starts_with(b"bitchat-group-v3"));
    let variants = [
        GroupStatePayload { name: "renamed".into(), ..base.clone() },
        GroupStatePayload { epoch: 2, ..base.clone() },
        GroupStatePayload { key: [8; 32], ..base.clone() },
        GroupStatePayload { members: vec![member(1, "alice")], ..base.clone() },
    ];
    for v in &variants {
        assert_ne!(v.legacy_signing_bytes().unwrap(), v1);
        assert_ne!(v.v3_signing_bytes().unwrap(), v3);
    }
    let co_admin = GroupStatePayload { admins: vec![[1; 32], [2; 32]], ..base.clone() };
    assert!(co_admin.legacy_signing_bytes().unwrap().starts_with(b"bitchat-group-v2"));
    // Admin order does not change what is signed.
    let reordered = GroupStatePayload { admins: vec![[2; 32], [1; 32]], ..base.clone() };
    assert_eq!(co_admin.legacy_signing_bytes(), reordered.legacy_signing_bytes());
    let new_creator = GroupStatePayload { creator: [2; 32], signer: [2; 32], admins: vec![[2; 32]], ..base };
    assert_eq!(new_creator.legacy_signing_bytes().unwrap(), v1);
    assert_ne!(new_creator.v3_signing_bytes().unwrap(), v3);
}

fn envelope() -> GroupMessageEnvelope {
    GroupMessageEnvelope {
        group_id: [7; 16],
        epoch: 3,
        nonce: [5; 12],
        ciphertext: vec![1; 40],
        silent_telemetry: false,
    }
}

#[test]
fn envelopes_round_trip_and_bind_group_and_epoch() {
    let e = envelope();
    assert_eq!(GroupMessageEnvelope::decode(&e.encode().unwrap()).unwrap(), e);
    let silent = GroupMessageEnvelope { silent_telemetry: true, ..envelope() };
    assert_eq!(GroupMessageEnvelope::decode(&silent.encode().unwrap()).unwrap(), silent);
    assert_eq!(e.aad(), [&[7u8; 16][..], &[0, 0, 0, 3]].concat());
}

#[test]
fn malformed_envelopes_are_rejected() {
    assert!(GroupMessageEnvelope::decode(&[]).is_none());
    assert!(GroupMessageEnvelope::decode(&[0x01, 0x00]).is_none());
    let short_nonce = tlv(&[(1, &[7; 16]), (2, &[0, 0, 0, 3]), (3, &[5; 11]), (4, &[1; 40])]);
    assert!(GroupMessageEnvelope::decode(&short_nonce).is_none());
    let empty_body = tlv(&[(1, &[7; 16]), (2, &[0, 0, 0, 3]), (3, &[5; 12]), (4, &[])]);
    assert!(GroupMessageEnvelope::decode(&empty_body).is_none());
    assert!(!GroupMessageEnvelope { ciphertext: vec![0; 16], ..envelope() }.has_body());
    assert!(GroupStatePayload::decode(&[0xFF, 0x00, 0x01]).is_none());
}

fn inner() -> GroupInner {
    GroupInner {
        message_id: "msg-1".into(),
        sender_signing_key: [3; 32],
        sender_nickname: "alice".into(),
        timestamp_ms: 1_765_000_000_000,
        content: "summit at noon".into(),
        signature: [4; 64],
        signature_v2: Some([6; 64]),
        nostr_binding: Some(NostrBinding { pubkey: [8; 32], ed25519_signature: [9; 64], schnorr_signature: [10; 64] }),
        crew_location: Some([11; CREW_LOCATION_LEN]),
        crew_check_in: Some([12; CREW_CHECK_IN_LEN]),
        crew_signature: Some([13; 64]),
    }
}

#[test]
fn inner_bodies_round_trip() {
    let i = inner();
    assert_eq!(GroupInner::decode(&i.encode().unwrap()).unwrap(), i);
    let plain = GroupInner {
        signature_v2: None,
        nostr_binding: None,
        crew_location: None,
        crew_check_in: None,
        crew_signature: None,
        ..inner()
    };
    assert_eq!(GroupInner::decode(&plain.encode().unwrap()).unwrap(), plain);
}

#[test]
fn an_inner_body_without_its_core_fields_is_rejected() {
    let wire = inner().encode().unwrap();
    let fields = parse(&wire).unwrap();
    for drop in 0x01..=0x06 {
        let kept: Vec<_> = fields.iter().filter(|(t, _)| *t != drop).copied().collect();
        assert!(GroupInner::decode(&tlv(&kept)).is_none(), "tag {drop:#x}");
    }
    let no_id = GroupInner { message_id: String::new(), ..inner() };
    assert!(GroupInner::decode(&no_id.encode().unwrap()).is_none());
    // A partial Nostr binding is dropped, not trusted.
    let partial: Vec<_> = fields.iter().filter(|(t, _)| *t != 0x09).copied().collect();
    assert_eq!(GroupInner::decode(&tlv(&partial)).unwrap().nostr_binding, None);
}

#[test]
fn message_signing_v2_binds_the_nickname_and_field_boundaries() {
    let gid = [7; 16];
    let a = message_signing_content_v2(&gid, 1, "ab", "c", 5, "x").unwrap();
    let b = message_signing_content_v2(&gid, 1, "a", "bc", 5, "x").unwrap();
    assert_ne!(a, b);
    assert_ne!(message_signing_content(&gid, 1, "m", 5, "x"), message_signing_content(&gid, 2, "m", 5, "x"));
}

#[test]
fn key_sync_requests_round_trip_and_never_parse_as_state() {
    let r = GroupKeySyncRequest {
        group_id: [7; 16],
        current_epoch: 2,
        observed_epoch: 3,
        requester: [1; 32],
        timestamp_ms: 1_765_000_000_000,
        signature: [4; 64],
    };
    let wire = r.encode();
    assert!(GroupKeySyncRequest::is_request(&wire));
    assert_eq!(GroupKeySyncRequest::decode(&wire).unwrap(), r);
    assert!(GroupStatePayload::decode(&wire).is_none());
    assert!(GroupKeySyncRequest::decode(&wire[1..]).is_none());
    assert!(!GroupKeySyncRequest::is_request(&state(vec![member(1, "a")]).encode().unwrap()));
    assert!(r.signing_bytes().starts_with(b"bitchat-group-keysync-v1"));
}

#[test]
fn a_member_with_an_empty_nickname_is_exactly_65_bytes() {
    let roster = vec![member(1, "")];
    let blob = encode_roster(&roster).unwrap();
    assert_eq!(blob.len(), 1 + 65);
    assert_eq!(decode_roster(&blob).unwrap(), roster);
    assert!(decode_roster(&blob[..blob.len() - 1]).is_none(), "64 bytes left: too short");
}
