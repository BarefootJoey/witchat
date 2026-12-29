//! BitChat-compatible wire protocol.
//!
//! Implemented from the official iOS/macOS Unlicense sources
//! (`permissionlesstech/bitchat`, BitFoundation + Protocols).

// Untrusted bytes from the radio must never panic the app.
#![deny(clippy::unwrap_used, clippy::expect_used)]

pub mod announce;
pub mod binary;
pub mod board;
pub mod capabilities;
pub mod compression;
pub mod constants;
pub mod courier;
pub mod file_packet;
pub mod fragment;
pub mod gcs;
pub mod group;
pub mod hexutil;
pub mod message;
pub mod message_type;
pub mod nostr_carrier;
pub mod notify_stream;
pub mod packet;
pub mod padding;
pub mod payload_limits;
pub mod peer_id;
pub mod peer_state;
pub mod prekey_bundle;
pub mod private;
pub mod request_sync;
pub mod verify;
pub mod voice_burst;
pub mod vouch;

pub use announce::Announcement;
pub use board::{BoardPost, BoardTombstone, BoardWire};
pub use capabilities::PeerCapabilities;
pub use constants::*;
pub use courier::CourierEnvelope;
pub use file_packet::{FilePacket, MediaKind};
pub use fragment::{split_packet, Fragment, FragmentAssembler};
pub use message::ChatMessage;
pub use message_type::{MessageType, NoisePayloadType};
pub use nostr_carrier::{CarrierDirection, NostrCarrier};
pub use notify_stream::NotificationStreamAssembler;
pub use packet::Packet;
pub use peer_id::{fingerprint_hex, format_fingerprint, PeerId};
pub use peer_state::AuthenticatedPeerState;
pub use prekey_bundle::{Prekey, PrekeyBundle};
pub use private::{private_fits, split_private_content, PrivateMessage, MAX_PRIVATE_PARTS};
pub use request_sync::RequestSync;
pub use verify::VerificationQr;
pub use voice_burst::{BurstKind, Packetizer as VoicePacketizer, VoiceBurst};
pub use vouch::VouchAttestation;
