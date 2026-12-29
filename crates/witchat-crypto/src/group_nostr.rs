//! A group sender's signed claim to a Nostr key (iOS
//! `GroupCrypto.SignedNostrBinding`). The Ed25519 half, by the sender's
//! signing key, says "this Nostr key is mine"; the BIP-340 half, by the
//! Nostr key, says "these mesh keys are mine". Both must verify, so a member
//! cannot claim someone else's Nostr key, nor be claimed by one.

use ed25519_dalek::{Signer, SigningKey};
use secp256k1::schnorr::Signature;
use secp256k1::{Secp256k1, XOnlyPublicKey};
use sha2::{Digest, Sha256};
use witchat_protocol::group::{nostr_binding_content, NostrBinding};

/// What the Nostr key signs: SHA-256 of the binding content.
pub fn schnorr_digest(sender_signing_key: &[u8; 32], nostr_pubkey: &[u8; 32]) -> [u8; 32] {
    Sha256::digest(nostr_binding_content(sender_signing_key, nostr_pubkey)).into()
}

/// Our binding: `schnorr_signature` is the Nostr key's signature over
/// [`schnorr_digest`]. `None` when that signature does not verify, so a bad
/// one is never sent.
pub fn binding(signer: &SigningKey, nostr_pubkey: [u8; 32], schnorr_signature: [u8; 64]) -> Option<NostrBinding> {
    let signing = signer.verifying_key().to_bytes();
    let ed25519_signature = signer.sign(&nostr_binding_content(&signing, &nostr_pubkey)).to_bytes();
    let binding = NostrBinding { pubkey: nostr_pubkey, ed25519_signature, schnorr_signature };
    verify_binding(&binding, &signing).then_some(binding)
}

/// iOS `verifySignedNostrBinding`: both halves, against the sender's signing key.
pub fn verify_binding(binding: &NostrBinding, sender_signing_key: &[u8; 32]) -> bool {
    let content = nostr_binding_content(sender_signing_key, &binding.pubkey);
    if !crate::group::verify(&binding.ed25519_signature, &content, sender_signing_key) {
        return false;
    }
    let Ok(pubkey) = XOnlyPublicKey::from_byte_array(&binding.pubkey) else { return false };
    let signature = Signature::from_byte_array(binding.schnorr_signature);
    let digest: [u8; 32] = Sha256::digest(&content).into();
    Secp256k1::verification_only().verify_schnorr(&signature, &digest, &pubkey).is_ok()
}

#[cfg(test)]
#[path = "group_nostr_tests.rs"]
mod tests;
