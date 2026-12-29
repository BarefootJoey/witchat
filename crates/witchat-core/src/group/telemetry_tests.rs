//! Crew telemetry in group messages: a message that carries only a signed
//! location or check-in feeds the crew map, not the chat thread.

use super::test_support::*;
use super::*;
use crate::events::MeshEvent;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use ed25519_dalek::Signer;
use witchat_crypto::group::{open_message, seal_message, Outgoing};
use witchat_protocol::group::{
    crew_telemetry_signing_content, GroupInner, GroupMessageEnvelope, CREW_CHECK_IN_LEN, CREW_LOCATION_LEN,
};

/// What Alice would send to the crew: a genuine message, with telemetry
/// signed in under her key when `location` or `check_in` is given.
fn from_alice(
    c: &Crew,
    content: &str,
    location: Option<[u8; CREW_LOCATION_LEN]>,
    check_in: Option<[u8; CREW_CHECK_IN_LEN]>,
) -> Vec<u8> {
    let key = *c.alice.group_book().key(&c.gid).unwrap();
    let epoch = epoch(&c.alice, &c.gid).unwrap();
    let msg =
        Outgoing { content, message_id: "T1", nickname: "alice", timestamp_ms: now_millis(), nostr_binding: None };
    let sealed = seal_message(&msg, c.alice.identity.signing_key(), &c.gid, epoch, &key).unwrap();
    let mut envelope = GroupMessageEnvelope::decode(&sealed).unwrap();
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&key));
    let aad = envelope.aad();
    let plain = cipher.decrypt(Nonce::from_slice(&envelope.nonce), Payload { msg: &envelope.ciphertext, aad: &aad });
    let mut inner = GroupInner::decode(&plain.unwrap()).unwrap();
    let signed = crew_telemetry_signing_content(
        &c.gid,
        epoch,
        &inner.message_id,
        inner.timestamp_ms,
        location.as_ref().map(|l| &l[..]),
        check_in.as_ref().map(|k| &k[..]),
    )
    .unwrap();
    inner.crew_location = location;
    inner.crew_check_in = check_in;
    inner.crew_signature = Some(c.alice.identity.signing_key().sign(&signed).to_bytes());
    let body = inner.encode().unwrap();
    envelope.ciphertext =
        cipher.encrypt(Nonce::from_slice(&envelope.nonce), Payload { msg: &body, aad: &aad }).unwrap();
    // The telemetry has to survive opening, or the router never sees it.
    let opened = open_message(&envelope, &key).unwrap();
    assert_eq!((opened.crew_location, opened.crew_check_in), (location, check_in));
    envelope.encode().unwrap()
}

fn shown_to_bob(c: &mut Crew, payload: &[u8]) -> Vec<String> {
    let mut out = Ingest::default();
    c.bob.open_group_message(payload, now_millis(), &mut out);
    out.events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::GroupMessage { line, .. } => Some(line.content.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_location_alone_stays_out_of_the_thread() {
    let mut c = crew();
    let payload = from_alice(&c, " ", Some([5; CREW_LOCATION_LEN]), None);
    assert!(shown_to_bob(&mut c, &payload).is_empty());
}

#[test]
fn a_check_in_alone_stays_out_of_the_thread() {
    let mut c = crew();
    let payload = from_alice(&c, "", None, Some([1; CREW_CHECK_IN_LEN]));
    assert!(shown_to_bob(&mut c, &payload).is_empty());
}

#[test]
fn telemetry_with_text_shows_the_text() {
    let mut c = crew();
    let payload = from_alice(&c, "on my way", Some([5; CREW_LOCATION_LEN]), None);
    assert_eq!(shown_to_bob(&mut c, &payload), ["on my way"]);
}

#[test]
fn an_empty_message_without_telemetry_is_still_shown() {
    let mut c = crew();
    let key = *c.alice.group_book().key(&c.gid).unwrap();
    let epoch = epoch(&c.alice, &c.gid).unwrap();
    let msg =
        Outgoing { content: "", message_id: "E1", nickname: "alice", timestamp_ms: now_millis(), nostr_binding: None };
    let payload = seal_message(&msg, c.alice.identity.signing_key(), &c.gid, epoch, &key).unwrap();
    assert_eq!(shown_to_bob(&mut c, &payload), [""]);
}
