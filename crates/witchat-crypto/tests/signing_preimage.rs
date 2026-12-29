//! Golden vectors from upstream permissionlesstech/bitchat#2020
//! (`SigningPreimageTests.swift`, Unlicense): real Ed25519 signatures over the
//! same packet, made by the 1.x padding rule (iOS 1.8.1, `94e81e8b`) and by the
//! 256-byte stride iOS 2.0.0 and 2.1.0 signed with (`e25b02b0`).

use ed25519_dalek::SigningKey;
use sha2::{Digest, Sha256};
use witchat_crypto::verify_packet;
use witchat_protocol::hexutil;
use witchat_protocol::Packet;

const SIGNED_BY_OLD_RULE: &str = "29692d48c5394d44af01038cd6d39c5974793e2bb75f60ee00722200dea09b29\
                                  2901f3181bd5f23f071085cbd3a78c2262f200d24ee35a8a2e618675cea45800";
const SIGNED_BY_STRIDE_RULE: &str = "d2c234eeacf2c8c6a464840282f958354bd543099ba845e9ee0a0083a15b1f7b\
                                     e655be92b5a87723d4d18f091c4b772b2ce7d3e6715624af27855aacf2fff504";

/// Upstream's public message: incompressible SHA-256 chain payload, so that
/// `unsigned_size` is the unpadded, unsigned v1 frame length.
fn packet(unsigned_size: usize) -> Packet {
    let payload_len = unsigned_size - 22;
    let mut payload = Vec::new();
    let mut block = b"bitchat-f1".to_vec();
    while payload.len() < payload_len {
        block = Sha256::digest(&block).to_vec();
        payload.extend_from_slice(&block);
    }
    payload.truncate(payload_len);
    let mut packet = Packet::new(0x02, [0xAB; 8], payload);
    packet.timestamp = 1_764_460_800_000;
    packet.ttl = 7;
    packet
}

fn signed(unsigned_size: usize, signature_hex: &str) -> Packet {
    let mut packet = packet(unsigned_size);
    let bytes = hexutil::decode(signature_hex).expect("vector is hex");
    packet.signature = Some(bytes.try_into().expect("vector is 64 bytes"));
    packet
}

fn upstream_key() -> ed25519_dalek::VerifyingKey {
    SigningKey::from_bytes(&[0x42; 32]).verifying_key()
}

#[test]
fn preimage_keeps_the_old_blocks() {
    let sizes = [
        (200, 256),
        (240, 256),
        (241, 241),
        (255, 255),
        (256, 256),
        (300, 512),
        (497, 497),
        (600, 600),
        (768, 768),
        (900, 1024),
        (1009, 1009),
        (1100, 1100),
        (1500, 1500),
        (1800, 2048),
        (2040, 2040),
        (2100, 2100),
    ];
    for (unsigned, preimage) in sizes {
        let packet = packet(unsigned);
        assert_eq!(packet.encode(false).unwrap().len(), unsigned, "unpadded {unsigned}");
        assert_eq!(packet.encode_for_signing().unwrap().len(), preimage, "preimage for {unsigned}");
    }
}

#[test]
fn old_rule_signature_verifies_on_our_preimage_only() {
    let key = upstream_key();
    let preimage = packet(600).encode_for_signing().unwrap();
    let old = ed25519_dalek::Signature::from_slice(&hexutil::decode(SIGNED_BY_OLD_RULE).unwrap()).unwrap();
    let stride = ed25519_dalek::Signature::from_slice(&hexutil::decode(SIGNED_BY_STRIDE_RULE).unwrap()).unwrap();
    assert!(key.verify_strict(&preimage, &old).is_ok());
    assert!(key.verify_strict(&preimage, &stride).is_err(), "the stride signature is not over our preimage");
}

#[test]
fn verifier_accepts_both_rules() {
    let key = upstream_key();
    assert_eq!(packet(600).signing_preimages_for_verification().len(), 2);
    assert!(verify_packet(&signed(600, SIGNED_BY_OLD_RULE), &key), "iOS 1.x, 2.1.1 and Android");
    assert!(verify_packet(&signed(600, SIGNED_BY_STRIDE_RULE), &key), "iOS 2.0.0 and 2.1.0");
}

#[test]
fn a_tampered_packet_fails_under_both_rules() {
    let key = upstream_key();
    for signature in [SIGNED_BY_OLD_RULE, SIGNED_BY_STRIDE_RULE] {
        let mut packet = signed(600, signature);
        packet.payload[0] ^= 1;
        assert!(!verify_packet(&packet, &key));
    }
}

#[test]
fn one_preimage_where_both_rules_agree() {
    for size in [200, 256, 300, 768, 900, 1800, 2100] {
        assert_eq!(packet(size).signing_preimages_for_verification().len(), 1, "unsigned {size}");
    }
}
