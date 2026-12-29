use super::*;
use crate::group::{open_message, seal_message, Outgoing};
use crate::Identity;
use secp256k1::Keypair;
use witchat_protocol::group::GroupMessageEnvelope;

const GID: [u8; 16] = [7; 16];
const KEY: [u8; 32] = [9; 32];

/// A Nostr key pair and its x-only public key.
fn nostr(seed: u8) -> (Keypair, [u8; 32]) {
    let pair = Keypair::from_seckey_slice(&Secp256k1::new(), &[seed; 32]).unwrap();
    let pubkey = pair.x_only_public_key().0.serialize();
    (pair, pubkey)
}

fn schnorr(pair: &Keypair, digest: &[u8; 32]) -> [u8; 64] {
    Secp256k1::new().sign_schnorr_no_aux_rand(digest, pair).to_byte_array()
}

/// Alice's binding to her Nostr key, signed by both halves.
fn signed(alice: &Identity, seed: u8) -> NostrBinding {
    let (pair, pubkey) = nostr(seed);
    let sig = schnorr(&pair, &schnorr_digest(&alice.signing_public(), &pubkey));
    binding(alice.signing_key(), pubkey, sig).unwrap()
}

fn open_with(by: &Identity, binding: Option<&NostrBinding>) -> Option<[u8; 32]> {
    let msg = Outgoing { content: "hi", message_id: "m", nickname: "a", timestamp_ms: 1, nostr_binding: binding };
    let wire = seal_message(&msg, by.signing_key(), &GID, 1, &KEY).unwrap();
    open_message(&GroupMessageEnvelope::decode(&wire).unwrap(), &KEY).unwrap().sender_nostr_pubkey
}

#[test]
fn a_bound_message_names_the_senders_nostr_key() {
    let alice = Identity::generate("alice");
    let bound = signed(&alice, 3);
    assert!(verify_binding(&bound, &alice.signing_public()));
    assert_eq!(open_with(&alice, Some(&bound)), Some(nostr(3).1));
    assert_eq!(open_with(&alice, None), None);
}

#[test]
fn a_schnorr_half_by_another_key_is_refused_before_sending() {
    let alice = Identity::generate("alice");
    let (_, claimed) = nostr(3);
    let (other, _) = nostr(4);
    let sig = schnorr(&other, &schnorr_digest(&alice.signing_public(), &claimed));
    assert!(binding(alice.signing_key(), claimed, sig).is_none());
}

#[test]
fn a_copied_binding_does_not_verify_for_another_sender() {
    let (alice, mallory) = (Identity::generate("alice"), Identity::generate("mallory"));
    let stolen = signed(&alice, 3);
    assert!(!verify_binding(&stolen, &mallory.signing_public()));
    // Mallory re-signs the Ed25519 half: the Nostr key never signed for her.
    let ed25519_signature =
        mallory.signing_key().sign(&nostr_binding_content(&mallory.signing_public(), &stolen.pubkey)).to_bytes();
    let forged = NostrBinding { ed25519_signature, ..stolen };
    assert!(!verify_binding(&forged, &mallory.signing_public()));
    // The message still opens; only the Nostr key is withheld.
    assert_eq!(open_with(&mallory, Some(&forged)), None);
}

#[test]
fn each_half_is_checked() {
    let alice = Identity::generate("alice");
    let good = signed(&alice, 3);
    let mut bad_ed = good.clone();
    bad_ed.ed25519_signature[0] ^= 1;
    assert!(!verify_binding(&bad_ed, &alice.signing_public()));
    let mut bad_schnorr = good.clone();
    bad_schnorr.schnorr_signature[0] ^= 1;
    assert!(!verify_binding(&bad_schnorr, &alice.signing_public()));
    // 2^256 - 1 is not an x coordinate on the curve.
    let off_curve = NostrBinding { pubkey: [0xFF; 32], ..good };
    assert!(!verify_binding(&off_curve, &alice.signing_public()));
}
