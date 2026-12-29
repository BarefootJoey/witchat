//! Signature half of upstream's shared wire-format vectors
//! (permissionlesstech/bitchat#2089, Unlicense). The JSON lives once, in
//! `witchat-protocol/tests/vectors`; framing is replayed there.

use ed25519_dalek::SigningKey;
use serde_json::Value;
use witchat_crypto::{sign_packet, verify_packet_with};
use witchat_protocol::{hexutil, Packet};

const VECTORS: &str = include_str!("../../witchat-protocol/tests/vectors/wire-format-test-vectors.json");

fn hex(v: &Value) -> Vec<u8> {
    hexutil::decode(v.as_str().expect("hex string")).expect("valid hex")
}

#[test]
fn foreign_signatures_verify_and_ours_do_too() {
    let v: Value = serde_json::from_str(VECTORS).expect("vendored vectors parse");
    let seed: [u8; 32] = hex(&v["inputs"]["signingSeed"]).try_into().unwrap();
    let key = SigningKey::from_bytes(&seed);
    let public = hex(&v["inputs"]["signingPublicKey"]);
    assert_eq!(key.verifying_key().to_bytes().to_vec(), public);

    for c in v["wirePayloadInterop"]["cases"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        let received = Packet::decode(&hex(&c["wireFrameHex"])).unwrap();
        assert_eq!(received.signature.map(|s| s.to_vec()), Some(hex(&c["signatureHex"])), "{name}: signature");
        assert!(verify_packet_with(&received, &public), "{name}: verifies as received");
        let relayed = Packet::decode(&hex(&c["relayedWireFrameHex"])).unwrap();
        assert!(verify_packet_with(&relayed, &public), "{name}: verifies after relay");

        // Upstream signs with CryptoKit, whose Ed25519 signatures are
        // randomized, so ours differ in bytes. The preimage is the same
        // (asserted in the protocol replay), so ours must verify too.
        let mut resigned = received.clone();
        resigned.signature = None;
        assert!(sign_packet(&mut resigned, &key));
        assert!(verify_packet_with(&resigned, &public), "{name}: our signature verifies");
    }
}
