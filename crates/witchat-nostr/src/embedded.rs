//! `bitchat1:` payloads, as in iOS `NostrEmbeddedBitChat`: a BitChat packet
//! (type `noiseEncrypted`, TTL 7) whose payload is a *plaintext* Noise
//! payload, base64url-encoded without padding. The gift wrap provides the
//! encryption on this path.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use witchat_protocol::{MessageType, NoisePayloadType, Packet, PrivateMessage};

const PREFIX: &str = "bitchat1:";
const NOSTR_TTL: u8 = 7;
/// Generous bound for a framed DM or ack; iOS allows file-sized frames.
const MAX_PACKET_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Embedded {
    pub kind: NoisePayloadType,
    pub body: Vec<u8>,
    pub sender_id: [u8; 8],
}

pub fn encode_private(content: &str, message_id: &str, sender: [u8; 8], recipient: [u8; 8]) -> Option<String> {
    let body = PrivateMessage { message_id: message_id.to_string(), content: content.to_string() }.encode()?;
    encode(NoisePayloadType::PrivateMessage, &body, sender, recipient)
}

/// `Delivered` or `ReadReceipt` for `message_id`.
pub fn encode_ack(kind: NoisePayloadType, message_id: &str, sender: [u8; 8], recipient: [u8; 8]) -> Option<String> {
    if !matches!(kind, NoisePayloadType::Delivered | NoisePayloadType::ReadReceipt) {
        return None;
    }
    encode(kind, message_id.as_bytes(), sender, recipient)
}

/// Location-channel DM (iOS `encodePMForNostrNoRecipient`): no recipient,
/// and a random sender id so the mesh peer id never links to a cell key.
pub fn encode_private_unlinkable(content: &str, message_id: &str) -> Option<String> {
    let body = PrivateMessage { message_id: message_id.to_string(), content: content.to_string() }.encode()?;
    encode_packet(NoisePayloadType::PrivateMessage, &body, rand::random(), None)
}

/// `Delivered` / `ReadReceipt` for a location-channel DM, unlinkable as above.
pub fn encode_ack_unlinkable(kind: NoisePayloadType, message_id: &str) -> Option<String> {
    if !matches!(kind, NoisePayloadType::Delivered | NoisePayloadType::ReadReceipt) {
        return None;
    }
    encode_packet(kind, message_id.as_bytes(), rand::random(), None)
}

fn encode(kind: NoisePayloadType, body: &[u8], sender: [u8; 8], recipient: [u8; 8]) -> Option<String> {
    encode_packet(kind, body, sender, Some(recipient))
}

fn encode_packet(kind: NoisePayloadType, body: &[u8], sender: [u8; 8], recipient: Option<[u8; 8]>) -> Option<String> {
    let mut payload = Vec::with_capacity(1 + body.len());
    payload.push(kind as u8);
    payload.extend_from_slice(body);
    let mut packet = Packet::new(MessageType::NoiseEncrypted as u8, sender, payload).with_ttl(NOSTR_TTL);
    if let Some(recipient) = recipient {
        packet = packet.with_recipient(recipient);
    }
    Some(format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(packet.encode(true)?)))
}

/// What a `bitchat1:` gift wrap carries: a Noise payload for DMs, or group
/// traffic for the core (a sealed `0x25` message, or `0x11` carrying a
/// group invite or key update, as iOS `NostrEmbeddedBitChat` sends them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Carried {
    Noise(Embedded),
    Group(Packet),
}

/// A group packet built by the core, as `bitchat1:`.
pub fn encode_group(packet: &Packet) -> Option<String> {
    Some(format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(packet.encode(true)?)))
}

pub fn decode_carried(content: &str) -> Option<Carried> {
    let packet = decode_packet(content)?;
    let group_state = |p: &Packet| {
        p.type_id == MessageType::NoiseEncrypted as u8
            && matches!(
                p.payload.first().and_then(|k| NoisePayloadType::from_u8(*k)),
                Some(NoisePayloadType::GroupInvite | NoisePayloadType::GroupKeyUpdate)
            )
    };
    if packet.type_id == MessageType::GroupMessage as u8 || group_state(&packet) {
        return Some(Carried::Group(packet));
    }
    embedded_of(&packet).map(Carried::Noise)
}

fn decode_packet(content: &str) -> Option<Packet> {
    let encoded = content.strip_prefix(PREFIX)?;
    if encoded.len() > MAX_PACKET_BYTES * 4 / 3 + 4 {
        return None;
    }
    let data = URL_SAFE_NO_PAD.decode(encoded.trim_end_matches('=')).ok()?;
    Packet::decode(&data)
}

fn embedded_of(packet: &Packet) -> Option<Embedded> {
    if packet.type_id != MessageType::NoiseEncrypted as u8 {
        return None;
    }
    let (&kind, body) = packet.payload.split_first()?;
    Some(Embedded { kind: NoisePayloadType::from_u8(kind)?, body: body.to_vec(), sender_id: packet.sender_id })
}

pub fn decode(content: &str) -> Option<Embedded> {
    embedded_of(&decode_packet(content)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_message_and_ack_roundtrip() {
        let me = [1u8; 8];
        let them = [2u8; 8];
        let text = encode_private("hi offline", "ID-1", me, them).unwrap();
        assert!(text.starts_with("bitchat1:"));
        assert!(!text.contains('=') && !text.contains('+') && !text.contains('/'));
        let got = decode(&text).unwrap();
        assert_eq!(got.kind, NoisePayloadType::PrivateMessage);
        assert_eq!(got.sender_id, me);
        let pm = PrivateMessage::decode(&got.body).unwrap();
        assert_eq!((pm.message_id.as_str(), pm.content.as_str()), ("ID-1", "hi offline"));

        let ack = decode(&encode_ack(NoisePayloadType::Delivered, "ID-1", me, them).unwrap()).unwrap();
        assert_eq!(ack.kind, NoisePayloadType::Delivered);
        assert_eq!(ack.body, b"ID-1");
        assert!(encode_ack(NoisePayloadType::PrivateMessage, "x", me, them).is_none());
        assert!(decode("hello").is_none());
    }

    #[test]
    fn location_dm_carries_no_recipient_and_a_fresh_sender() {
        let a = encode_private_unlinkable("hi #dn", "G-1").unwrap();
        let b = encode_private_unlinkable("hi #dn", "G-1").unwrap();
        let (da, db) = (decode(&a).unwrap(), decode(&b).unwrap());
        assert_ne!(da.sender_id, db.sender_id, "sender id is random per envelope");
        let raw = URL_SAFE_NO_PAD.decode(a.strip_prefix(PREFIX).unwrap()).unwrap();
        assert!(Packet::decode(&raw).unwrap().recipient_id.is_none());
        let pm = PrivateMessage::decode(&da.body).unwrap();
        assert_eq!((pm.message_id.as_str(), pm.content.as_str()), ("G-1", "hi #dn"));
        let ack = decode(&encode_ack_unlinkable(NoisePayloadType::ReadReceipt, "G-1").unwrap()).unwrap();
        assert_eq!((ack.kind, ack.body.as_slice()), (NoisePayloadType::ReadReceipt, b"G-1".as_slice()));
    }
    #[test]
    fn group_packets_come_back_as_group_traffic() {
        let message = Packet::new(MessageType::GroupMessage as u8, [1; 8], vec![9; 40]).with_ttl(NOSTR_TTL);
        let text = encode_group(&message).unwrap();
        assert_eq!(
            decode_carried(&text),
            Some(Carried::Group(Packet::decode(&message.encode(true).unwrap()).unwrap()))
        );
        assert!(decode(&text).is_none(), "not a DM");
        for kind in [NoisePayloadType::GroupInvite, NoisePayloadType::GroupKeyUpdate] {
            let state = Packet::new(MessageType::NoiseEncrypted as u8, [1; 8], vec![kind as u8, 5, 6]);
            assert!(matches!(decode_carried(&encode_group(&state).unwrap()), Some(Carried::Group(_))));
        }
        let dm = encode_private("hi", "ID", [1; 8], [2; 8]).unwrap();
        assert!(matches!(decode_carried(&dm), Some(Carried::Noise(e)) if e.kind == NoisePayloadType::PrivateMessage));
        assert!(decode_carried("hello").is_none());
        let public = Packet::new(MessageType::Message as u8, [1; 8], vec![NoisePayloadType::GroupInvite as u8, 5]);
        assert!(decode_carried(&encode_group(&public).unwrap()).is_none(), "only 0x11 carries group state");
    }

    #[test]
    fn the_encoded_size_limit_is_inclusive() {
        // Decoding trims `=`, so padding a small packet reaches the limit.
        let limit = 65_536 * 4 / 3 + 4;
        let small = encode_private("hi", "M1", [1; 8], [2; 8]).unwrap();
        let padded = |len: usize| format!("{small}{}", "=".repeat(len - (small.len() - PREFIX.len())));
        assert!(decode(&padded(limit)).is_some());
        assert!(decode(&padded(limit + 1)).is_none());
    }
}
