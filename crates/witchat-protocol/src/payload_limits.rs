use crate::constants::{RECIPIENT_ID_SIZE, SENDER_ID_SIZE, SIGNATURE_SIZE, V2_HEADER_SIZE};
use crate::message_type::MessageType;

const FRAGMENT_BYTES: usize = 1_280;
const CONTROL_BYTES: usize = 4 * 1024;
const REQUEST_SYNC_BYTES: usize = 8 * 1024;
const ENVELOPE_BYTES: usize = 64 * 1024;
const TWICE_V1_FRAME_BYTES: usize = 128 * 1024;

/// `FileTransferLimits.maxFramedFileBytes` — 1 MiB file + TLV + v2 envelope.
pub const MAX_FRAMED_FILE_BYTES: usize = {
    let max_metadata = 65535 * 2;
    let tlv_overhead = 18 + max_metadata;
    let binary_overhead = V2_HEADER_SIZE + SENDER_ID_SIZE + RECIPIENT_ID_SIZE + SIGNATURE_SIZE;
    1024 * 1024 + tlv_overhead + binary_overhead
};

pub fn max_payload_bytes(type_id: u8) -> usize {
    match MessageType::from_u8(type_id) {
        Some(MessageType::FileTransfer | MessageType::NoiseEncrypted) => MAX_FRAMED_FILE_BYTES,
        Some(MessageType::Message | MessageType::GroupMessage) => TWICE_V1_FRAME_BYTES,
        Some(MessageType::CourierEnvelope | MessageType::NostrCarrier) => ENVELOPE_BYTES,
        Some(MessageType::RequestSync) => REQUEST_SYNC_BYTES,
        Some(MessageType::Fragment) => FRAGMENT_BYTES,
        Some(
            MessageType::Announce
            | MessageType::AnnounceV2
            | MessageType::Leave
            | MessageType::BoardPost
            | MessageType::PrekeyBundle
            | MessageType::VoiceFrame
            | MessageType::NoiseHandshake
            | MessageType::Ping
            | MessageType::Pong,
        ) => CONTROL_BYTES,
        None => TWICE_V1_FRAME_BYTES,
    }
}

pub fn max_frame_bytes(type_id: u8) -> usize {
    let overhead =
        V2_HEADER_SIZE + SENDER_ID_SIZE + RECIPIENT_ID_SIZE + 1 + 255 * SENDER_ID_SIZE + 4 + SIGNATURE_SIZE + 255;
    max_payload_bytes(type_id) + overhead
}

#[cfg(test)]
mod tests {
    use super::*;

    /// iOS `PacketPayloadLimits` per type, every byte value; anything else
    /// is an unknown type and keeps a v1 frame relayable.
    const PINNED: &[(u8, usize)] = &[
        (0x01, 4096),                  // announce
        (0x02, 131_072),               // message
        (0x03, 4096),                  // leave
        (0x04, 65_536),                // courierEnvelope
        (0x10, 4096),                  // noiseHandshake
        (0x11, MAX_FRAMED_FILE_BYTES), // noiseEncrypted
        (0x20, 1280),                  // fragment
        (0x21, 8192),                  // requestSync
        (0x22, MAX_FRAMED_FILE_BYTES), // fileTransfer
        (0x23, 4096),                  // boardPost
        (0x24, 4096),                  // prekeyBundle
        (0x25, 131_072),               // groupMessage
        (0x26, 4096),                  // ping
        (0x27, 4096),                  // pong
        (0x28, 65_536),                // nostrCarrier
        (0x29, 4096),                  // voiceFrame
        (0x2C, 4096),                  // announceV2
    ];

    #[test]
    fn framed_file_ceiling_matches_ios() {
        // 1 MiB + 18 B of TLV framing + two u16-long TLVs + v2 envelope (16 + 8 + 8 + 64).
        assert_eq!(MAX_FRAMED_FILE_BYTES, 1_048_576 + 18 + 131_070 + 96);
        assert_eq!(MAX_FRAMED_FILE_BYTES, 1_179_760);
    }

    #[test]
    fn every_type_id_has_the_ios_payload_cap() {
        for type_id in 0..=u8::MAX {
            let expected = PINNED.iter().find(|(t, _)| *t == type_id).map_or(131_072, |(_, cap)| *cap);
            assert_eq!(max_payload_bytes(type_id), expected, "type {type_id:#04x}");
        }
    }

    #[test]
    fn frame_cap_adds_the_widest_overhead() {
        // v2 header, sender, recipient, 255-hop route with its count, the
        // compressed-size field, signature and the most padding.
        let overhead = 16 + 8 + 8 + 1 + 255 * 8 + 4 + 64 + 255;
        assert_eq!(overhead, 2396);
        for type_id in 0..=u8::MAX {
            assert_eq!(max_frame_bytes(type_id), max_payload_bytes(type_id) + overhead, "type {type_id:#04x}");
        }
    }
}
