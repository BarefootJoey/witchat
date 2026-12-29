//! Ported from iOS `GroupProtocolTests.swift`, plus the co-admin, routing
//! and pinning paths of `verifyAuthorizedSignature`.

use super::*;
use crate::Identity;
use sha2::{Digest, Sha256};
use witchat_protocol::group::{GroupMember, CREW_LOCATION_LEN};

const NOW: u64 = 1_765_000_000_000;
const GID: GroupId = [7; 16];
const KEY: [u8; 32] = [9; 32];

struct Person {
    id: Identity,
    member: GroupMember,
}

fn person(nick: &str) -> Person {
    let id = Identity::generate(nick);
    let member = GroupMember {
        fingerprint: Sha256::digest(id.noise_public()).into(),
        signing_key: id.signing_public(),
        nickname: nick.into(),
        nostr_pubkey: None,
    };
    Person { id, member }
}

fn unsigned(creator: &Person, others: &[&Person], epoch: u32) -> GroupStatePayload {
    let mut members = vec![creator.member.clone()];
    members.extend(others.iter().map(|p| p.member.clone()));
    let fp = creator.member.fingerprint;
    GroupStatePayload::unsigned(GID, "trail crew".into(), KEY, epoch, members, fp, vec![], fp, false)
}

fn signed(state: GroupStatePayload, by: &Person) -> GroupStatePayload {
    sign_state(state, by.id.signing_key()).unwrap()
}

#[test]
fn a_signed_state_survives_the_wire_and_verifies() {
    let (alice, bob) = (person("alice"), person("bob"));
    let state = signed(unsigned(&alice, &[&bob], 1), &alice);
    let decoded = GroupStatePayload::decode(&state.encode().unwrap()).unwrap();
    assert_eq!(decoded, state);
    assert!(verify_state(&decoded, None, None));
    assert!(verify_state(&decoded, Some(&[alice.member.fingerprint]), Some(&alice.member.signing_key)));
}

#[test]
fn a_full_roster_of_max_members_verifies() {
    let alice = person("alice");
    let others: Vec<Person> = (1..MAX_MEMBERS).map(|i| person(&format!("m{i}"))).collect();
    let state = signed(unsigned(&alice, &others.iter().collect::<Vec<_>>(), 1), &alice);
    assert_eq!(state.members.len(), MAX_MEMBERS);
    assert!(verify_state(&state, None, None), "the cap itself is allowed");
}

#[test]
fn a_forged_creator_signature_is_rejected() {
    let (alice, bob, mallory) = (person("alice"), person("bob"), person("mallory"));
    // Bob signs a state naming alice as creator.
    assert!(!verify_state(&signed(unsigned(&alice, &[&bob], 1), &bob), None, None));
    // An outsider not in the roster signs.
    assert!(!verify_state(&signed(unsigned(&alice, &[&bob], 1), &mallory), None, None));
    // Without a v3 signature, 0x07 alone must catch the forgery.
    let forged = signed(unsigned(&alice, &[&bob], 1), &bob);
    assert!(!verify_state(&GroupStatePayload { signature_v3: None, ..forged }, None, None));
}

#[test]
fn tampering_with_any_signed_field_fails() {
    let (alice, bob) = (person("alice"), person("bob"));
    let state = signed(unsigned(&alice, &[&bob], 1), &alice);
    let tampered = [
        GroupStatePayload { epoch: 2, ..state.clone() },
        GroupStatePayload { key: [1; 32], ..state.clone() },
        GroupStatePayload { name: "renamed".into(), ..state.clone() },
        GroupStatePayload { members: vec![alice.member.clone()], ..state.clone() },
        GroupStatePayload { crew_mode: true, ..state.clone() },
    ];
    for t in &tampered {
        assert!(!verify_state(t, None, None));
    }
    let mut bad_v3 = state.clone();
    bad_v3.signature_v3 = Some([0; 64]);
    assert!(!verify_state(&bad_v3, None, None));
    // A creator-only state without routing still verifies on 0x07 alone.
    assert!(verify_state(&GroupStatePayload { signature_v3: None, ..state }, None, None));
}

#[test]
fn a_creator_missing_from_the_roster_is_rejected() {
    let (alice, bob) = (person("alice"), person("bob"));
    let mut state = unsigned(&alice, &[&bob], 1);
    state.members.remove(0);
    assert!(!verify_state(&signed(state, &alice), None, None));
}

#[test]
fn a_co_admin_signs_with_v2_and_must_be_authorized() {
    let (alice, bob, carol) = (person("alice"), person("bob"), person("carol"));
    let mut state = unsigned(&alice, &[&bob, &carol], 2);
    state.admins = vec![alice.member.fingerprint, bob.member.fingerprint];
    state.signer = bob.member.fingerprint;
    let state = signed(state, &bob);
    assert!(state.legacy_signing_bytes().unwrap().starts_with(b"bitchat-group-v2"));
    let decoded = GroupStatePayload::decode(&state.encode().unwrap()).unwrap();
    assert!(verify_state(&decoded, None, None));
    // We hold the group with only alice as admin: bob may not sign yet.
    assert!(!verify_state(&decoded, Some(&[alice.member.fingerprint]), None));
    // Carol is not an admin and cannot claim to be the signer.
    let mut by_carol = unsigned(&alice, &[&bob, &carol], 2);
    by_carol.signer = carol.member.fingerprint;
    assert!(!verify_state(&signed(by_carol, &carol), None, None));
}

#[test]
fn a_pinned_signer_key_must_match_the_roster() {
    let (alice, bob, mallory) = (person("alice"), person("bob"), person("mallory"));
    let mut state = unsigned(&alice, &[&bob], 2);
    // Mallory reuses alice's fingerprint with her own signing key.
    state.members[0].signing_key = mallory.member.signing_key;
    let forged = signed(state, &mallory);
    assert!(verify_state(&forged, None, None));
    assert!(!verify_state(&forged, None, Some(&alice.member.signing_key)));
}

#[test]
fn routing_is_covered_by_the_v3_signature() {
    let (alice, mut bob) = (person("alice"), person("bob"));
    bob.member.nostr_pubkey = Some([0xAB; 32]);
    let state = signed(unsigned(&alice, &[&bob], 1), &alice);
    let decoded = GroupStatePayload::decode(&state.encode().unwrap()).unwrap();
    assert!(verify_state(&decoded, None, None));
    let mut rerouted = decoded.clone();
    rerouted.members[1].nostr_pubkey = Some([0xCD; 32]);
    assert!(!verify_state(&rerouted, None, None));
    assert!(!verify_state(&GroupStatePayload { signature_v3: None, ..decoded }, None, None));
}

fn msg<'a>(content: &'a str) -> Outgoing<'a> {
    Outgoing { content, message_id: "msg-1", nickname: "alice", timestamp_ms: NOW, nostr_binding: None }
}

fn sealed(by: &Person, content: &str, epoch: u32) -> GroupMessageEnvelope {
    let wire = seal_message(&msg(content), by.id.signing_key(), &GID, epoch, &KEY).unwrap();
    GroupMessageEnvelope::decode(&wire).unwrap()
}

#[test]
fn a_message_round_trips_and_names_its_sender() {
    let alice = person("alice");
    let envelope = sealed(&alice, "summit at noon", 1);
    assert_eq!((envelope.group_id, envelope.epoch, envelope.silent_telemetry), (GID, 1, false));
    let opened = open_message(&envelope, &KEY).unwrap();
    assert_eq!(opened.message_id, "msg-1");
    assert_eq!(opened.content, "summit at noon");
    assert_eq!(opened.sender_nickname, "alice");
    assert_eq!(opened.timestamp_ms, NOW);
    assert_eq!(opened.sender_signing_key, alice.member.signing_key);
    assert_eq!((opened.crew_location, opened.crew_check_in), (None, None));
}

#[test]
fn each_seal_uses_a_fresh_nonce() {
    let alice = person("alice");
    assert_ne!(sealed(&alice, "x", 1).nonce, sealed(&alice, "x", 1).nonce);
}

#[test]
fn the_wrong_key_epoch_group_or_a_flipped_bit_fails_to_decrypt() {
    let envelope = sealed(&person("alice"), "summit", 1);
    assert_eq!(open_message(&envelope, &[1; 32]), Err(GroupCryptoError::Decryption));
    let moved = [
        GroupMessageEnvelope { epoch: 2, ..envelope.clone() },
        GroupMessageEnvelope { group_id: [8; 16], ..envelope.clone() },
        GroupMessageEnvelope { ciphertext: envelope.ciphertext[..16].to_vec(), ..envelope.clone() },
    ];
    for m in &moved {
        assert_eq!(open_message(m, &KEY), Err(GroupCryptoError::Decryption));
    }
    let mut flipped = envelope;
    flipped.ciphertext[0] ^= 1;
    assert_eq!(open_message(&flipped, &KEY), Err(GroupCryptoError::Decryption));
}

/// Seals `inner` as-is, so a test can forge what the sender signed.
fn seal_raw(inner: &GroupInner) -> GroupMessageEnvelope {
    let nonce = [3; 12];
    let mut e = GroupMessageEnvelope { group_id: GID, epoch: 1, nonce, ciphertext: vec![], silent_telemetry: false };
    let aad = e.aad();
    e.ciphertext = ChaCha20Poly1305::new(Key::from_slice(&KEY))
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: &inner.encode().unwrap(), aad: &aad })
        .unwrap();
    e
}

/// The signed body `by` would send, decrypted back out of a real seal.
fn genuine_inner(by: &Person) -> GroupInner {
    let e = sealed(by, "hello", 1);
    let bytes = ChaCha20Poly1305::new(Key::from_slice(&KEY))
        .decrypt(Nonce::from_slice(&e.nonce), Payload { msg: &e.ciphertext, aad: &e.aad() })
        .unwrap();
    GroupInner::decode(&bytes).unwrap()
}

#[test]
fn a_sender_key_that_did_not_sign_is_rejected() {
    let (alice, mallory) = (person("alice"), person("mallory"));
    let forged = GroupInner { sender_signing_key: alice.member.signing_key, ..genuine_inner(&mallory) };
    assert_eq!(open_message(&seal_raw(&forged), &KEY), Err(GroupCryptoError::BadSignature));
    // The v1 check stands on its own for a sender without v2.
    let legacy = GroupInner { signature_v2: None, ..forged };
    assert_eq!(open_message(&seal_raw(&legacy), &KEY), Err(GroupCryptoError::BadSignature));
}

#[test]
fn a_renamed_sender_fails_the_v2_signature() {
    let alice = person("alice");
    let renamed = GroupInner { sender_nickname: "bob".into(), ..genuine_inner(&alice) };
    assert_eq!(open_message(&seal_raw(&renamed), &KEY), Err(GroupCryptoError::BadSignature));
    // Without v2, an older client's message still opens on v1.
    let legacy = GroupInner { signature_v2: None, ..genuine_inner(&alice) };
    assert_eq!(open_message(&seal_raw(&legacy), &KEY).unwrap().sender_nickname, "alice");
}

#[test]
fn an_undecodable_body_is_malformed() {
    let mut e = seal_raw(&genuine_inner(&person("alice")));
    e.ciphertext = ChaCha20Poly1305::new(Key::from_slice(&KEY))
        .encrypt(Nonce::from_slice(&e.nonce), Payload { msg: &[0x01, 0x00], aad: &e.aad() })
        .unwrap();
    assert_eq!(open_message(&e, &KEY), Err(GroupCryptoError::Malformed));
}

#[test]
fn oversize_content_fails_to_seal_instead_of_truncating() {
    let alice = person("alice");
    let huge = "a".repeat(70_000);
    assert_eq!(seal_message(&msg(&huge), alice.id.signing_key(), &GID, 1, &KEY), Err(GroupCryptoError::TooLarge));
}

#[test]
fn crew_telemetry_is_kept_only_under_its_signature() {
    let alice = person("alice");
    let mut inner = genuine_inner(&alice);
    let location = [5u8; CREW_LOCATION_LEN];
    let content =
        crew_telemetry_signing_content(&GID, 1, &inner.message_id, inner.timestamp_ms, Some(&location), None).unwrap();
    inner.crew_location = Some(location);
    inner.crew_signature = Some(alice.id.signing_key().sign(&content).to_bytes());
    assert_eq!(open_message(&seal_raw(&inner), &KEY).unwrap().crew_location, Some(location));
    inner.crew_signature = Some([0; 64]);
    let opened = open_message(&seal_raw(&inner), &KEY).unwrap();
    assert_eq!(opened.crew_location, None);
    assert_eq!(opened.content, "hello");
}

#[test]
fn a_key_sync_request_verifies_only_under_its_requester() {
    let (alice, bob) = (person("alice"), person("bob"));
    let request = sign_key_sync(GID, 1, 2, bob.member.fingerprint, NOW, bob.id.signing_key());
    let decoded = GroupKeySyncRequest::decode(&request.encode()).unwrap();
    assert!(verify_key_sync(&decoded, &bob.member.signing_key));
    assert!(!verify_key_sync(&decoded, &alice.member.signing_key));
    assert!(!verify_key_sync(&GroupKeySyncRequest { observed_epoch: 3, ..decoded }, &bob.member.signing_key));
}

#[test]
fn fresh_ids_and_keys_differ() {
    assert_ne!(new_group_id(), new_group_id());
    assert_ne!(new_group_key(), new_group_key());
}
