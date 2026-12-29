//! Signatures for vouch attestations (see `witchat_protocol::vouch`). Unlike
//! board posts, an attestation does not carry the voucher's key: it verifies
//! against the signing key the voucher announced or proved in a session.

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use witchat_protocol::vouch::{VouchAttestation, FINGERPRINT_LEN, KEY_LEN};

/// iOS `VouchAttestation.build`: attest that `fingerprint` uses `signing_key`.
pub fn sign_vouch(
    fingerprint: [u8; FINGERPRINT_LEN],
    signing_key: [u8; KEY_LEN],
    timestamp_ms: u64,
    voucher: &SigningKey,
) -> VouchAttestation {
    let mut attestation = VouchAttestation {
        vouchee_fingerprint: fingerprint,
        vouchee_signing_key: signing_key,
        timestamp_ms,
        signature: [0; 64],
    };
    attestation.signature = voucher.sign(&attestation.signable_bytes()).to_bytes();
    attestation
}

/// iOS `verifySignature(voucherSigningKey:)`; false for a malformed key.
pub fn verify_vouch(attestation: &VouchAttestation, voucher_key: &[u8]) -> bool {
    let Ok(bytes) = <[u8; 32]>::try_from(voucher_key) else { return false };
    let Ok(key) = VerifyingKey::from_bytes(&bytes) else { return false };
    key.verify(&attestation.signable_bytes(), &Signature::from_bytes(&attestation.signature)).is_ok()
}

/// Whether `bytes` is an Ed25519 public key iOS would load (CryptoKit
/// `Curve25519.Signing.PublicKey(rawRepresentation:)`).
pub fn is_signing_key(bytes: &[u8; KEY_LEN]) -> bool {
    VerifyingKey::from_bytes(bytes).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;

    const NOW: u64 = 1_765_000_000_000;

    fn signed(voucher: &Identity) -> VouchAttestation {
        sign_vouch([0xaa; 32], Identity::generate("v").signing_public(), NOW, voucher.signing_key())
    }

    #[test]
    fn an_attestation_verifies_under_its_voucher_and_survives_the_wire() {
        let voucher = Identity::generate("a");
        let a = signed(&voucher);
        assert!(verify_vouch(&a, &voucher.signing_public()));
        let decoded = VouchAttestation::decode(&a.encode()).unwrap();
        assert!(verify_vouch(&decoded, &voucher.signing_public()));
    }

    #[test]
    fn another_key_or_any_changed_field_fails() {
        let voucher = Identity::generate("a");
        let a = signed(&voucher);
        assert!(!verify_vouch(&a, &Identity::generate("x").signing_public()));
        assert!(!verify_vouch(&a, &[1, 2, 3]));
        let mut fingerprint = a.clone();
        fingerprint.vouchee_fingerprint[0] ^= 0xff;
        assert!(!verify_vouch(&fingerprint, &voucher.signing_public()));
        let backdated = VouchAttestation { timestamp_ms: NOW - 1, ..a.clone() };
        assert!(!verify_vouch(&backdated, &voucher.signing_public()));
        let mut key = a;
        key.vouchee_signing_key[0] ^= 0xff;
        assert!(!verify_vouch(&key, &voucher.signing_public()));
    }

    #[test]
    fn only_a_point_on_the_curve_is_a_signing_key() {
        assert!(is_signing_key(&Identity::generate("a").signing_public()));
        // y = 2 has no matching x on the curve.
        let mut off_curve = [0u8; 32];
        off_curve[0] = 2;
        assert!(!is_signing_key(&off_curve));
    }
}
