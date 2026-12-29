//! Private helpers of the group state codec; wire cases are in `group/tests.rs`.

use super::*;

fn member(seed: u8, nostr_pubkey: Option<[u8; 32]>) -> GroupMember {
    GroupMember { fingerprint: [seed; 32], signing_key: [seed ^ 0x55; 32], nickname: "m".into(), nostr_pubkey }
}

fn state(members: Vec<GroupMember>) -> GroupStatePayload {
    let creator = members[0].fingerprint;
    GroupStatePayload::unsigned([7; 16], "crew".into(), [9; 32], 1, members, creator, vec![], creator, false)
}

#[test]
fn v3_is_required_when_routing_is_on_the_wire_or_in_the_roster() {
    let mut plain = state(vec![member(1, None)]);
    assert!(!plain.requires_v3());
    plain.routing_on_wire = true;
    assert!(plain.requires_v3(), "routing seen on the wire");
    let mut routed = state(vec![member(1, Some([4; 32]))]);
    routed.routing_on_wire = false;
    assert!(routed.requires_v3(), "a roster member carries a Nostr key");
}

#[test]
fn the_signer_member_is_the_one_whose_fingerprint_signed() {
    let mut s = state(vec![member(1, None), member(2, None)]);
    s.signer = [2; 32];
    assert_eq!(s.signer_member(), Some(&s.members[1]));
    s.signer = [3; 32];
    assert_eq!(s.signer_member(), None);
}

#[test]
fn v2_signing_bytes_cover_admins_signer_and_crew_mode() {
    let mut crew = state(vec![member(1, None), member(2, None)]);
    crew.crew_mode = true;
    let mut co_admin = crew.clone();
    co_admin.admins.push([2; 32]);
    let (a, b) = (crew.legacy_signing_bytes().unwrap(), co_admin.legacy_signing_bytes().unwrap());
    assert_ne!(a, b);
    // Same-length domains and hashed fields: v2 is v1 plus two hashes and a byte.
    let v1_len = state(vec![member(1, None)]).legacy_signing_bytes().unwrap().len();
    assert_eq!(a.len(), v1_len + 32 + 32 + 1);
}

#[test]
fn routing_holds_at_most_max_members_entries() {
    let full: Vec<_> = (0..MAX_MEMBERS as u8).map(|n| member(n, Some([n; 32]))).collect();
    let routing = encode_routing(&full).unwrap();
    assert_eq!(routing.len(), 1 + MAX_MEMBERS * 64);
    assert_eq!(decode_routing(&routing).unwrap().len(), MAX_MEMBERS);
    let over = [full, vec![member(0xFF, Some([1; 32]))]].concat();
    assert!(encode_routing(&over).is_none());

    let wire_over = [&[MAX_MEMBERS as u8 + 1][..], &vec![0; (MAX_MEMBERS + 1) * 64]].concat();
    assert!(decode_routing(&wire_over).is_none());
    assert!(decode_routing(&[1; 64]).is_none(), "a count of 1 needs 64 bytes after it");
}

#[test]
fn admins_are_one_to_max_members_whole_fingerprints() {
    assert!(encode_admins(&[]).is_none());
    let full = vec![[3; 32]; MAX_MEMBERS];
    assert_eq!(decode_admins(&encode_admins(&full).unwrap()), Some(full));
    assert!(encode_admins(&vec![[3; 32]; MAX_MEMBERS + 1]).is_none());

    assert!(decode_admins(&[0]).is_none());
    assert!(decode_admins(&[1; 32]).is_none(), "a count of 1 needs 32 bytes after it");
    let wire_over = [&[MAX_MEMBERS as u8 + 1][..], &vec![0; (MAX_MEMBERS + 1) * 32]].concat();
    assert!(decode_admins(&wire_over).is_none());
}
