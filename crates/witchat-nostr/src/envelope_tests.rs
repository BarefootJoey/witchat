//! Shapes a gift wrap must have, the size limits, timestamp jitter, and
//! the layer key against an independent computation of the shared point.

use super::*;
use serde_json::json;

fn rumor(sender: &Keys, extra: serde_json::Value) -> String {
    let mut value = json!({
        "kind": KIND_RUMOR,
        "pubkey": sender.public_key().to_hex(),
        "content": "hi",
        "created_at": 1_700_000_000u64,
        "tags": [],
    });
    for (k, v) in extra.as_object().unwrap() {
        value[k] = v.clone();
    }
    value.to_string()
}

/// [`wrap`] with a hand-made rumor and seal.
fn wrap_with(rumor: &str, seal_kind: u16, seal_tags: Vec<Tag>, sender: &Keys, to: &Keys) -> Event {
    let sealed = encrypt(rumor, sender.secret_key(), &to.public_key()).unwrap();
    let seal = EventBuilder::new(Kind::from(seal_kind), sealed).tags(seal_tags).finalize(sender).unwrap();
    let one_time = Keys::generate();
    let wrapped = encrypt(&seal.as_json(), one_time.secret_key(), &to.public_key()).unwrap();
    EventBuilder::new(Kind::from(KIND_GIFT_WRAP), wrapped)
        .tags([Tag::public_key(to.public_key())])
        .finalize(&one_time)
        .unwrap()
}

#[test]
fn rumors_take_no_signature_and_only_our_p_tag() {
    let (alice, bob) = (Keys::generate(), Keys::generate());
    let open = |extra| unwrap(&wrap_with(&rumor(&alice, extra), KIND_SEAL, vec![], &alice, &bob), &bob);
    assert_eq!(open(json!({"sig": null})).unwrap().content, "hi", "a null sig is no sig");
    assert_eq!(open(json!({"tags": [["p", bob.public_key().to_hex()]]})).unwrap().created_at, 1_700_000_000);
    let bad = Err(EnvelopeError::Malformed("rumor shape"));
    assert_eq!(open(json!({"sig": "00"})), bad);
    assert_eq!(open(json!({"tags": [["p", alice.public_key().to_hex()]]})), bad);
}

#[test]
fn seals_must_be_kind_13_without_tags() {
    let (alice, bob) = (Keys::generate(), Keys::generate());
    let body = rumor(&alice, json!({}));
    let shape = Err(EnvelopeError::Malformed("seal shape"));
    assert_eq!(unwrap(&wrap_with(&body, KIND_RUMOR, vec![], &alice, &bob), &bob), shape);
    let tagged = vec![Tag::public_key(bob.public_key())];
    assert_eq!(unwrap(&wrap_with(&body, KIND_SEAL, tagged, &alice, &bob), &bob), shape);
}

#[test]
fn a_wrap_of_exactly_the_limit_is_read_one_byte_more_is_not() {
    let bob = Keys::generate();
    let sized = |len: usize| {
        let content = format!("v2:{}", "A".repeat(len - 3));
        EventBuilder::new(Kind::from(KIND_GIFT_WRAP), content)
            .tags([Tag::public_key(bob.public_key())])
            .finalize(&Keys::generate())
            .unwrap()
    };
    let oversized = Err(EnvelopeError::Malformed("oversized"));
    assert_ne!(unwrap(&sized(MAX_ENVELOPE_BYTES), &bob), oversized);
    assert_eq!(unwrap(&sized(MAX_ENVELOPE_BYTES + 1), &bob), oversized);
}

#[test]
fn decrypt_needs_more_than_a_nonce_and_a_tag() {
    let (me, them) = (Keys::generate(), Keys::generate());
    let of = |len: usize| format!("v2:{}", URL_SAFE_NO_PAD.encode(vec![7u8; len]));
    assert_eq!(decrypt(&of(24 + 16), me.secret_key(), &them.public_key()), Err(EnvelopeError::Malformed("short")));
    assert_eq!(decrypt(&of(24 + 17), me.secret_key(), &them.public_key()), Err(EnvelopeError::Decrypt));
    let limit = format!("v2:{}", "A".repeat(MAX_ENVELOPE_BYTES - 3));
    assert_ne!(decrypt(&limit, me.secret_key(), &them.public_key()), Err(EnvelopeError::Malformed("oversized")));
}

#[test]
fn only_the_two_parties_share_the_layer_key() {
    let (alice, bob, eve) = (Keys::generate(), Keys::generate(), Keys::generate());
    let ct = encrypt("x", alice.secret_key(), &bob.public_key()).unwrap();
    assert_eq!(decrypt(&ct, eve.secret_key(), &alice.public_key()), Err(EnvelopeError::Decrypt));
}

#[test]
fn the_layer_key_is_hkdf_over_the_compressed_shared_point() {
    let secp = secp256k1::Secp256k1::new();
    let mut parities = std::collections::HashSet::new();
    for i in 1u8..=16 {
        let mine = SecretKey::from_slice(&[i; 32]).unwrap();
        let theirs = Keys::new(SecretKey::from_slice(&[i + 100; 32]).unwrap());
        let point = full_point(&theirs.public_key(), secp256k1::Parity::Even).unwrap();
        let scalar = secp256k1::Scalar::from(secp256k1::SecretKey::from_slice(&mine.to_secret_bytes()).unwrap());
        let shared = point.mul_tweak(&secp, &scalar).unwrap().serialize();
        parities.insert(shared[0]);
        assert_eq!(envelope_key(&mine, &point).unwrap(), hkdf_sha256(&[], &shared, HKDF_INFO));
    }
    assert_eq!(parities.len(), 2, "both point parities checked");
}

#[test]
fn seal_and_wrap_times_are_jittered_around_now() {
    let (alice, bob) = (Keys::generate(), Keys::generate());
    let now = Timestamp::now().as_secs() as i64;
    let offsets: Vec<i64> =
        (0..24).map(|_| wrap("x", &alice, &bob.public_key()).unwrap().created_at.as_secs() as i64 - now).collect();
    let slack = TIMESTAMP_JITTER_SECS + 5;
    assert!(offsets.iter().all(|o| (-slack..=slack).contains(o)), "{offsets:?}");
    assert!(offsets.iter().any(|o| *o < -5) && offsets.iter().any(|o| *o > 5), "{offsets:?}");
}
