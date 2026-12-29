//! Signatures for mesh board posts and tombstones (see
//! `witchat_protocol::board`). Both carry their author's key, so they verify
//! without the author being around to announce.

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use witchat_protocol::board::{BoardPost, BoardTombstone, BoardWire};

/// Sign a post as its author; sets `author_key` to `key`'s public key.
pub fn sign_post(post: &mut BoardPost, key: &SigningKey) {
    post.author_key = key.verifying_key().to_bytes();
    post.signature = key.sign(&post.signable_bytes()).to_bytes();
}

pub fn sign_tombstone(tombstone: &mut BoardTombstone, key: &SigningKey) {
    tombstone.author_key = key.verifying_key().to_bytes();
    tombstone.signature = key.sign(&tombstone.signable_bytes()).to_bytes();
}

/// iOS `BoardWire.verifySignature`: the signature against the embedded key.
pub fn verify_board(wire: &BoardWire) -> bool {
    let Ok(key) = VerifyingKey::from_bytes(wire.author_key()) else { return false };
    key.verify(&wire.signable_bytes(), &Signature::from_bytes(wire.signature())).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;

    fn post() -> BoardPost {
        BoardPost {
            post_id: [7; 16],
            geohash: "9q8yy".into(),
            content: "meet at noon".into(),
            author_key: [0; 32],
            nickname: "ranger".into(),
            created_at: 1_700_000_000_000,
            expires_at: 1_700_000_060_000,
            flags: 0,
            signature: [0; 64],
        }
    }

    #[test]
    fn a_signed_post_verifies_and_any_change_breaks_it() {
        let author = Identity::generate("a");
        let mut p = post();
        sign_post(&mut p, author.signing_key());
        assert!(verify_board(&BoardWire::Post(p.clone())));
        let tampered = BoardPost { content: "meet at midnight".into(), ..p.clone() };
        assert!(!verify_board(&BoardWire::Post(tampered)));
        let urgent = BoardPost { flags: 1, ..p };
        assert!(!verify_board(&BoardWire::Post(urgent)));
    }

    #[test]
    fn a_signature_under_someone_elses_claimed_key_fails() {
        let (attacker, victim) = (Identity::generate("a"), Identity::generate("v"));
        let mut p = post();
        sign_post(&mut p, attacker.signing_key());
        p.author_key = victim.signing_public();
        assert!(!verify_board(&BoardWire::Post(p)));

        let mut t = BoardTombstone { post_id: [7; 16], author_key: [0; 32], deleted_at: 9, signature: [0; 64] };
        sign_tombstone(&mut t, attacker.signing_key());
        assert!(verify_board(&BoardWire::Tombstone(t.clone())));
        t.author_key = victim.signing_public();
        assert!(!verify_board(&BoardWire::Tombstone(t)));
    }
}
