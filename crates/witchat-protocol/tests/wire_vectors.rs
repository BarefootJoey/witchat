//! Replays upstream's shared wire-format golden vectors
//! (permissionlesstech/bitchat#2089, `docs/wire-format-test-vectors.json` at
//! merge commit 2d0d97e, Unlicense). The JSON is vendored byte for byte; do
//! not edit it here, re-copy it when upstream changes it. Signatures are
//! checked in `witchat-crypto/tests/wire_vectors.rs`.

use serde_json::Value;
use witchat_protocol::fragment::FragmentEnvelope;
use witchat_protocol::{
    fingerprint_hex, hexutil, padding, Announcement, AuthenticatedPeerState, FilePacket, Fragment, FragmentAssembler,
    NoisePayloadType, Packet, PeerCapabilities, PeerId, PrivateMessage,
};

const VECTORS: &str = include_str!("vectors/wire-format-test-vectors.json");

fn vectors() -> Value {
    serde_json::from_str(VECTORS).expect("vendored vectors parse")
}

fn hex(v: &Value) -> Vec<u8> {
    hexutil::decode(v.as_str().expect("hex string")).expect("valid hex")
}

fn id8(v: &Value) -> [u8; 8] {
    hex(v).try_into().expect("8-byte id")
}

fn num(v: &Value) -> u64 {
    v.as_u64().expect("number")
}

fn text(v: &Value) -> &str {
    v.as_str().expect("string")
}

fn cases<'a>(v: &'a Value, key: &str) -> &'a Vec<Value> {
    v[key]["cases"].as_array().expect("cases array")
}

/// The packet a frame vector describes, built from its fields.
fn packet_from(f: &Value) -> Packet {
    let mut p = Packet::new(num(&f["type"]) as u8, id8(&f["senderID"]), hex(&f["payloadHex"]));
    p.version = num(&f["version"]) as u8;
    p.timestamp = num(&f["timestampMillis"]);
    p.ttl = num(&f["ttl"]) as u8;
    p.is_rsr = f["isRSR"].as_bool().expect("isRSR");
    p.recipient_id = f.get("recipientID").map(id8);
    p.signature = f.get("signatureHex").map(|s| hex(s).try_into().expect("64-byte signature"));
    p.route = f.get("route").map(|r| r.as_array().expect("route").iter().map(id8).collect());
    p
}

#[test]
fn binary_frames_encode_and_decode_byte_for_byte() {
    let v = vectors();
    for f in v["binaryProtocol"]["frames"].as_array().expect("frames") {
        let name = text(&f["name"]);
        let expected = packet_from(f);
        assert_eq!(expected.encode(false).unwrap(), hex(&f["unpaddedHex"]), "{name}: unpadded encode");
        assert_eq!(Packet::decode(&hex(&f["unpaddedHex"])).unwrap(), expected, "{name}: unpadded decode");
        assert_eq!(Packet::decode(&hex(&f["paddedHex"])).unwrap(), expected, "{name}: padded decode");
    }
}

#[test]
fn padding_block_sizes() {
    let v = vectors();
    let p = &v["padding"];
    for c in p["signingBlockSizes"].as_array().unwrap() {
        let input = num(&c["inputLength"]) as usize;
        assert_eq!(padding::optimal_block_size(input), num(&c["targetLength"]) as usize, "signing {input}");
    }
    // iOS 2.x pads frames on the wire with the 256-byte stride.
    for c in p["wireBlockSizes"].as_array().unwrap() {
        let input = num(&c["inputLength"]) as usize;
        assert_eq!(padding::stride_block_size(input), num(&c["targetLength"]) as usize, "wire {input}");
    }
    for c in p["pkcs7Samples"].as_array().unwrap() {
        let padded = padding::pad(&hex(&c["inputHex"]), num(&c["targetLength"]) as usize);
        assert_eq!(padded, hex(&c["paddedHex"]));
        assert_eq!(padding::unpad(&padded), hex(&c["inputHex"]));
    }
}

#[test]
fn received_wire_payload_survives_signing_and_relay() {
    let v = vectors();
    for c in cases(&v, "wirePayloadInterop") {
        let name = text(&c["name"]);
        let wire = hex(&c["wireFrameHex"]);
        let mut packet = Packet::decode(&wire).unwrap_or_else(|| panic!("{name}: decodes"));
        assert_eq!(packet.payload, text(&c["payloadUTF8"]).as_bytes(), "{name}: payload");
        assert_eq!(packet.encode(false).unwrap(), wire, "{name}: re-encode keeps the sender's bytes");
        assert_eq!(packet.encode_for_signing().unwrap(), hex(&c["signingPreimageHex"]), "{name}: preimage");
        packet.ttl = num(&c["relayTTL"]) as u8;
        packet.is_rsr = c["relayIsRSR"].as_bool().unwrap();
        assert_eq!(packet.encode(false).unwrap(), hex(&c["relayedWireFrameHex"]), "{name}: relay");
    }
}

#[test]
fn peer_id_from_noise_key() {
    let v = vectors();
    let p = &v["peerID"];
    let key = hex(&p["publicKeyHex"]);
    assert_eq!(fingerprint_hex(&key), text(&p["fingerprintHex"]));
    let peer = PeerId::from_noise_public_key(&key);
    assert_eq!(peer.hex, text(&p["shortPeerID"]));
    assert_eq!(peer.routing_bytes().unwrap().to_vec(), hex(&p["routingDataHex"]));
}

#[test]
fn peer_capabilities_minimal_little_endian() {
    let v = vectors();
    for c in cases(&v, "peerCapabilities") {
        let caps = PeerCapabilities { raw: num(&c["rawValue"]) };
        assert_eq!(caps.encode(), hex(&c["encodedHex"]), "{}", text(&c["name"]));
        assert_eq!(PeerCapabilities::decode(&hex(&c["encodedHex"])), caps);
    }
}

#[test]
fn announcements() {
    let v = vectors();
    for c in cases(&v, "announcementPacket") {
        let mut a = Announcement::new(text(&c["nickname"]), hex(&c["noisePublicKey"]), hex(&c["signingPublicKey"]));
        a.direct_neighbors = c.get("directNeighbors").map(|n| n.as_array().unwrap().iter().map(id8).collect());
        a.capabilities = c.get("capabilitiesRawValue").map(|r| PeerCapabilities { raw: num(r) });
        a.bridge_geohash = c.get("bridgeGeohash").map(|g| text(g).to_owned());
        let name = text(&c["name"]);
        assert_eq!(a.encode().unwrap(), hex(&c["encodedHex"]), "{name}: encode");
        assert_eq!(Announcement::decode(&hex(&c["encodedHex"])).unwrap(), a, "{name}: decode");
    }
}

fn peer_state(v: &Value) -> AuthenticatedPeerState {
    let s = &v["authenticatedPeerStatePacket"];
    AuthenticatedPeerState {
        capabilities: PeerCapabilities { raw: num(&s["capabilitiesRawValue"]) },
        signing_public_key: hex(&s["signingPublicKey"]).try_into().unwrap(),
    }
}

fn private_message(v: &Value) -> PrivateMessage {
    let m = &v["privateMessagePacket"];
    PrivateMessage { message_id: text(&m["messageID"]).to_owned(), content: text(&m["content"]).to_owned() }
}

fn file_packet(v: &Value) -> FilePacket {
    let f = &v["filePacket"];
    FilePacket {
        name: Some(text(&f["fileName"]).to_owned()),
        mime: Some(text(&f["mimeType"]).to_owned()),
        content: hex(&f["contentHex"]),
    }
}

#[test]
fn noise_payload_bodies() {
    let v = vectors();
    let encoded = &v["authenticatedPeerStatePacket"]["encodedHex"];
    assert_eq!(peer_state(&v).encode(), hex(encoded));
    assert_eq!(AuthenticatedPeerState::decode(&hex(encoded)), Some(peer_state(&v)));

    let encoded = &v["privateMessagePacket"]["encodedHex"];
    assert_eq!(private_message(&v).encode().unwrap(), hex(encoded));
    assert_eq!(PrivateMessage::decode(&hex(encoded)), Some(private_message(&v)));

    let f = &v["filePacket"];
    assert_eq!(file_packet(&v).encode().unwrap(), hex(&f["encodedHex"]));
    assert_eq!(FilePacket::decode(&hex(&f["encodedHex"])), Some(file_packet(&v)));
    assert_eq!(num(&f["fileSize"]) as usize, file_packet(&v).content.len());
}

#[test]
fn noise_payload_type_bytes() {
    let v = vectors();
    for c in cases(&v, "noisePayload") {
        let name = text(&c["name"]);
        let type_byte = num(&c["typeByte"]) as u8;
        let kind = NoisePayloadType::from_u8(type_byte).unwrap_or_else(|| panic!("{name}: known type"));
        let mut framed = vec![kind as u8];
        framed.extend(hex(&c["bodyHex"]));
        assert_eq!(framed, hex(&c["encodedHex"]), "{name}");
    }
    let legacy = hex(&v["noisePayload"]["legacyPrivateFileAliasHex"]);
    assert_eq!(NoisePayloadType::from_u8(legacy[0]), Some(NoisePayloadType::PrivateFile));
}

#[test]
fn fragments_split_and_reassemble() {
    let v = vectors();
    let f = &v["fragmentation"];
    let mut inner = Packet::new(num(&f["originalType"]) as u8, id8(&f["senderID"]), hex(&f["innerPayloadHex"]));
    inner.timestamp = num(&f["timestampMillis"]);
    inner.ttl = num(&f["ttl"]) as u8;
    assert_eq!(inner.encode(false).unwrap(), hex(&f["innerFrameHex"]), "inner frame");

    let expected: Vec<Fragment> =
        f["fragmentPayloadsHex"].as_array().unwrap().iter().map(|h| Fragment::decode(&hex(h)).unwrap()).collect();
    for (piece, h) in expected.iter().zip(f["fragmentPayloadsHex"].as_array().unwrap()) {
        assert_eq!(piece.encode(), hex(h), "fragment {} re-encodes", piece.index);
        assert_eq!(piece.id, id8(&f["fragmentIDHex"]));
    }

    // Our split picks a random id per packet; everything else must match.
    let split = witchat_protocol::split_packet(&inner, Some(num(&f["chunkSize"]) as usize)).unwrap();
    assert_eq!(split.len(), expected.len());
    for (out, want) in split.iter().zip(&expected) {
        let got = Fragment::decode(&out.payload).unwrap();
        assert_eq!(Fragment { id: want.id, ..got }, *want);
    }

    let mut assembler = FragmentAssembler::new();
    let envelope = FragmentEnvelope { sender: id8(&f["senderID"]), broadcast: true, rsr: false };
    let mut whole = None;
    for piece in expected {
        whole = assembler.ingest(envelope, piece);
    }
    assert_eq!(whole.expect("reassembled"), inner);
}
