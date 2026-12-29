//! Wire types from `BitFoundation/MessageType.swift`.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MessageType {
    Announce = 0x01,
    Message = 0x02,
    Leave = 0x03,
    CourierEnvelope = 0x04,
    NoiseHandshake = 0x10,
    NoiseEncrypted = 0x11,
    Fragment = 0x20,
    RequestSync = 0x21,
    FileTransfer = 0x22,
    BoardPost = 0x23,
    PrekeyBundle = 0x24,
    GroupMessage = 0x25,
    Ping = 0x26,
    Pong = 0x27,
    NostrCarrier = 0x28,
    VoiceFrame = 0x29,
    AnnounceV2 = 0x2C,
}

impl MessageType {
    pub fn from_u8(value: u8) -> Option<Self> {
        Some(match value {
            0x01 => Self::Announce,
            0x02 => Self::Message,
            0x03 => Self::Leave,
            0x04 => Self::CourierEnvelope,
            0x10 => Self::NoiseHandshake,
            0x11 => Self::NoiseEncrypted,
            0x20 => Self::Fragment,
            0x21 => Self::RequestSync,
            0x22 => Self::FileTransfer,
            0x23 => Self::BoardPost,
            0x24 => Self::PrekeyBundle,
            0x25 => Self::GroupMessage,
            0x26 => Self::Ping,
            0x27 => Self::Pong,
            0x28 => Self::NostrCarrier,
            0x29 => Self::VoiceFrame,
            0x2C => Self::AnnounceV2,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Announce => "announce",
            Self::AnnounceV2 => "announceV2",
            Self::Message => "message",
            Self::Leave => "leave",
            Self::CourierEnvelope => "courierEnvelope",
            Self::RequestSync => "requestSync",
            Self::NoiseHandshake => "noiseHandshake",
            Self::NoiseEncrypted => "noiseEncrypted",
            Self::Fragment => "fragment",
            Self::FileTransfer => "fileTransfer",
            Self::BoardPost => "boardPost",
            Self::PrekeyBundle => "prekeyBundle",
            Self::GroupMessage => "groupMessage",
            Self::Ping => "ping",
            Self::Pong => "pong",
            Self::NostrCarrier => "nostrCarrier",
            Self::VoiceFrame => "voiceFrame",
        }
    }

    /// Types that gossip sync stores and serves as replies, as iOS
    /// `SyncTypeFlags.isGossipServedPayloadType`. A fragment is judged by
    /// the type it carries, so `Fragment` itself is not one.
    pub fn is_gossip_served(self) -> bool {
        match self {
            Self::Announce
            | Self::Message
            | Self::FileTransfer
            | Self::BoardPost
            | Self::PrekeyBundle
            | Self::GroupMessage => true,
            Self::Leave
            | Self::NoiseHandshake
            | Self::NoiseEncrypted
            | Self::Fragment
            | Self::RequestSync
            | Self::CourierEnvelope
            | Self::Ping
            | Self::Pong
            | Self::NostrCarrier
            | Self::VoiceFrame
            | Self::AnnounceV2 => false,
        }
    }
}

/// First byte of a decrypted Noise payload (`BitchatProtocol.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NoisePayloadType {
    PrivateMessage = 0x01,
    ReadReceipt = 0x02,
    Delivered = 0x03,
    GroupInvite = 0x06,
    GroupKeyUpdate = 0x07,
    VoiceFrame = 0x08,
    VerifyChallenge = 0x10,
    VerifyResponse = 0x11,
    Vouch = 0x12,
    PrivateFile = 0x20,
    AuthenticatedPeerState = 0x21,
    /// Signed `[FAVORITED]` bundle carrying the sender's npub, swapped inside
    /// a session so Nostr DMs work without a favorite (iOS `nostrRouteExchange`).
    NostrRouteExchange = 0x22,
}

impl NoisePayloadType {
    pub fn from_u8(value: u8) -> Option<Self> {
        // 0x09 was a prerelease private-file alias.
        if value == 0x09 {
            return Some(Self::PrivateFile);
        }
        Some(match value {
            0x01 => Self::PrivateMessage,
            0x02 => Self::ReadReceipt,
            0x03 => Self::Delivered,
            0x06 => Self::GroupInvite,
            0x07 => Self::GroupKeyUpdate,
            0x08 => Self::VoiceFrame,
            0x10 => Self::VerifyChallenge,
            0x11 => Self::VerifyResponse,
            0x12 => Self::Vouch,
            0x20 => Self::PrivateFile,
            0x21 => Self::AuthenticatedPeerState,
            0x22 => Self::NostrRouteExchange,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gossip_served_types_match_ios() {
        let served: Vec<u8> =
            (0..=u8::MAX).filter_map(MessageType::from_u8).filter(|t| t.is_gossip_served()).map(|t| t as u8).collect();
        assert_eq!(served, [0x01, 0x02, 0x22, 0x23, 0x24, 0x25]);
    }

    #[test]
    fn every_message_type_roundtrips_and_has_its_ios_name() {
        use MessageType as T;
        let table = [
            (T::Announce, 0x01, "announce"),
            (T::Message, 0x02, "message"),
            (T::Leave, 0x03, "leave"),
            (T::CourierEnvelope, 0x04, "courierEnvelope"),
            (T::NoiseHandshake, 0x10, "noiseHandshake"),
            (T::NoiseEncrypted, 0x11, "noiseEncrypted"),
            (T::Fragment, 0x20, "fragment"),
            (T::RequestSync, 0x21, "requestSync"),
            (T::FileTransfer, 0x22, "fileTransfer"),
            (T::BoardPost, 0x23, "boardPost"),
            (T::PrekeyBundle, 0x24, "prekeyBundle"),
            (T::GroupMessage, 0x25, "groupMessage"),
            (T::Ping, 0x26, "ping"),
            (T::Pong, 0x27, "pong"),
            (T::NostrCarrier, 0x28, "nostrCarrier"),
            (T::VoiceFrame, 0x29, "voiceFrame"),
            (T::AnnounceV2, 0x2C, "announceV2"),
        ];
        for (ty, byte, name) in table {
            assert_eq!(ty as u8, byte);
            assert_eq!(T::from_u8(byte), Some(ty), "{byte:#04x}");
            assert_eq!(ty.as_str(), name);
        }
        let known: Vec<u8> = table.iter().map(|t| t.1).collect();
        for byte in (0..=u8::MAX).filter(|b| !known.contains(b)) {
            assert_eq!(T::from_u8(byte), None, "{byte:#04x}");
        }
    }

    #[test]
    fn every_noise_payload_type_roundtrips() {
        use NoisePayloadType as N;
        let table = [
            (N::PrivateMessage, 0x01),
            (N::ReadReceipt, 0x02),
            (N::Delivered, 0x03),
            (N::GroupInvite, 0x06),
            (N::GroupKeyUpdate, 0x07),
            (N::VoiceFrame, 0x08),
            (N::VerifyChallenge, 0x10),
            (N::VerifyResponse, 0x11),
            (N::Vouch, 0x12),
            (N::PrivateFile, 0x20),
            (N::AuthenticatedPeerState, 0x21),
            (N::NostrRouteExchange, 0x22),
        ];
        for (ty, byte) in table {
            assert_eq!(ty as u8, byte);
            assert_eq!(N::from_u8(byte), Some(ty), "{byte:#04x}");
        }
        assert_eq!(N::from_u8(0x09), Some(N::PrivateFile), "prerelease alias");
        let known: Vec<u8> = table.iter().map(|t| t.1).chain([0x09]).collect();
        for byte in (0..=u8::MAX).filter(|b| !known.contains(b)) {
            assert_eq!(N::from_u8(byte), None, "{byte:#04x}");
        }
    }
}
