//! The signed `[FAVORITED]` acceptance (iOS `FriendInvite`, upstream #1936):
//! `[FAVORITED]:<npub>:<noise>:<signing>:<sig>`, where `sig` is a BIP-340
//! Schnorr signature by the npub's key over
//! `SHA-256("bitchat-invite-v1" || noise || signing)`, keys in unpadded
//! base64url. It proves the npub belongs to whoever holds those mesh keys,
//! so a mesh peer cannot claim someone else's npub. 1.x readers take
//! `parts[1]` and ignore the rest.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use nostr_sdk::prelude::*;
use secp256k1::schnorr::Signature;
use secp256k1::Secp256k1;
use sha2::{Digest, Sha256};

/// iOS `FriendInvite.bindingDomain`.
const BINDING_DOMAIN: &[u8] = b"bitchat-invite-v1";
const FAVORITED: &str = "[FAVORITED]";

/// A verified binding of an npub to mesh keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FavoriteBinding {
    pub npub: String,
    pub noise: [u8; 32],
    pub signing: [u8; 32],
}

fn digest(noise: &[u8; 32], signing: &[u8; 32]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(BINDING_DOMAIN);
    hasher.update(noise);
    hasher.update(signing);
    hasher.finalize().into()
}

/// Our `[FAVORITED]` text with the signed binding, or `None` if the npub
/// cannot be encoded.
pub fn signed_favorited(keys: &Keys, noise: &[u8; 32], signing: &[u8; 32]) -> Option<String> {
    let npub = keys.public_key().to_bech32().ok()?;
    let sig = keys.sign_schnorr(digest(noise, signing));
    let b64 = |bytes: &[u8]| URL_SAFE_NO_PAD.encode(bytes);
    Some(format!("{FAVORITED}:{npub}:{}:{}:{}", b64(noise), b64(signing), b64(sig.as_ref())))
}

/// iOS `Base64URLCoding.decode`: URL-safe or standard alphabet, padding
/// optional.
fn decode_b64(text: &str) -> Option<Vec<u8>> {
    let normalized: String = text
        .trim_end_matches('=')
        .chars()
        .map(|c| {
            if c == '+' {
                '-'
            } else if c == '/' {
                '_'
            } else {
                c
            }
        })
        .collect();
    URL_SAFE_NO_PAD.decode(normalized).ok()
}

/// The binding in a `[FAVORITED]` text, if it carries one whose signature
/// verifies (iOS `parseFavoriteAcceptancePayload`). Says nothing about who
/// sent it: the caller checks the noise key against the sender.
pub fn verify_favorited(content: &str) -> Option<FavoriteBinding> {
    let parts: Vec<&str> = content.strip_prefix(FAVORITED)?.strip_prefix(':')?.split(':').collect();
    let [npub, noise, signing, sig, ..] = parts.as_slice() else { return None };
    let public = PublicKey::from_bech32(npub.trim()).ok()?;
    let noise: [u8; 32] = decode_b64(noise)?.try_into().ok()?;
    let signing: [u8; 32] = decode_b64(signing)?.try_into().ok()?;
    let sig = Signature::from_slice(&decode_b64(sig)?).ok()?;
    Secp256k1::verification_only().verify_schnorr(&sig, &digest(&noise, &signing), &public.xonly().ok()?).ok()?;
    Some(FavoriteBinding { npub: public.to_bech32().ok()?, noise, signing })
}

/// True when `npub` names the hex x-only key `hex` (a NIP-17 sender).
pub fn npub_is(npub: &str, hex: &str) -> bool {
    PublicKey::from_bech32(npub.trim()).is_ok_and(|pk| pk.to_hex().eq_ignore_ascii_case(hex.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signed_acceptance_round_trips_and_resists_tampering() {
        let keys = Keys::generate();
        let (noise, signing) = ([3u8; 32], [4u8; 32]);
        let text = signed_favorited(&keys, &noise, &signing).unwrap();
        assert!(text.len() <= 255, "fits one official DM: {}", text.len());
        let binding = verify_favorited(&text).unwrap();
        assert_eq!(binding.npub, keys.public_key().to_bech32().unwrap());
        assert_eq!((binding.noise, binding.signing), (noise, signing));
        assert_eq!(text.split(':').nth(1), Some(binding.npub.as_str()), "1.x readers see the npub in parts[1]");

        let other = Keys::generate().public_key().to_bech32().unwrap();
        let claimed = text.replacen(&binding.npub, &other, 1);
        assert!(verify_favorited(&claimed).is_none(), "someone else's npub");
        let k = URL_SAFE_NO_PAD.encode(noise);
        let moved = text.replacen(&k, &URL_SAFE_NO_PAD.encode([5u8; 32]), 1);
        assert!(verify_favorited(&moved).is_none(), "different mesh keys");
        assert!(verify_favorited(&format!("{FAVORITED}:{}", binding.npub)).is_none(), "bare npub");
    }

    #[test]
    fn npub_matches_only_its_own_hex_key() {
        let keys = Keys::generate();
        let npub = keys.public_key().to_bech32().unwrap();
        assert!(npub_is(&npub, &keys.public_key().to_hex().to_uppercase()));
        assert!(!npub_is(&npub, &Keys::generate().public_key().to_hex()));
        assert!(!npub_is("npub1junk", &keys.public_key().to_hex()));
    }
}
