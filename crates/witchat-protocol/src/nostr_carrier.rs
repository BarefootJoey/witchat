//! `nostrCarrier` (0x28) payload, as iOS `NostrCarrierPacket`: one complete,
//! signed Nostr event ferried over the mesh between a mesh-only peer and a
//! gateway (or bridge) peer.
//!
//! Uplinks (`ToGateway`, `ToBridge`) ride a directed, signed packet; downlinks
//! (`FromGateway`, `FromBridge`) ride an unsigned broadcast. The carried event
//! has its own Schnorr signature, which every receiver must verify: this
//! module only frames bytes.
//!
//! TLV with 2-byte big-endian lengths, since the event JSON outgrows one
//! byte. Unknown TLV types are skipped; a later duplicate overwrites.

/// iOS `maxEventJSONBytes`: the BLE airtime cap for one carried event.
pub const MAX_EVENT_JSON_BYTES: usize = 16 * 1024;
/// iOS `maxGeohashLength`.
pub const MAX_GEOHASH_LEN: usize = 12;

const TLV_DIRECTION: u8 = 0x01;
const TLV_GEOHASH: u8 = 0x02;
const TLV_EVENT_JSON: u8 = 0x03;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CarrierDirection {
    /// A mesh-only peer asks a gateway to publish its event. Directed.
    ToGateway = 0x01,
    /// A gateway rebroadcasts a relay event onto the mesh. Broadcast.
    FromGateway = 0x02,
    /// Mesh-bridge uplink. Directed.
    ToBridge = 0x03,
    /// Mesh-bridge downlink. Broadcast.
    FromBridge = 0x04,
}

impl CarrierDirection {
    fn from_u8(value: u8) -> Option<Self> {
        Some(match value {
            0x01 => Self::ToGateway,
            0x02 => Self::FromGateway,
            0x03 => Self::ToBridge,
            0x04 => Self::FromBridge,
            _ => return None,
        })
    }

    /// Uplinks are directed packets; downlinks are broadcasts.
    pub fn is_uplink(self) -> bool {
        matches!(self, Self::ToGateway | Self::ToBridge)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NostrCarrier {
    pub direction: CarrierDirection,
    pub geohash: String,
    /// The complete signed event (id, pubkey, created_at, kind, tags,
    /// content, sig) as JSON bytes.
    pub event_json: Vec<u8>,
}

impl NostrCarrier {
    /// None for an empty or over-long geohash or event, as iOS refuses them.
    pub fn new(direction: CarrierDirection, geohash: &str, event_json: Vec<u8>) -> Option<Self> {
        let sized = |len: usize, max: usize| (1..=max).contains(&len);
        if !sized(geohash.len(), MAX_GEOHASH_LEN) || !sized(event_json.len(), MAX_EVENT_JSON_BYTES) {
            return None;
        }
        Some(Self { direction, geohash: geohash.to_string(), event_json })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.event_json.len() + self.geohash.len() + 12);
        for (kind, value) in [
            (TLV_DIRECTION, &[self.direction as u8][..]),
            (TLV_GEOHASH, self.geohash.as_bytes()),
            (TLV_EVENT_JSON, &self.event_json),
        ] {
            // `new` capped both values far below u16::MAX.
            let len = u16::try_from(value.len()).unwrap_or(u16::MAX);
            out.push(kind);
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(value);
        }
        out
    }

    /// None when a TLV runs past the end, a known field is malformed, a
    /// field is missing, or the result breaks the limits of [`Self::new`].
    pub fn decode(data: &[u8]) -> Option<Self> {
        let (mut direction, mut geohash, mut event_json) = (None, None, None);
        let mut rest = data;
        while !rest.is_empty() {
            let (&kind, after) = rest.split_first()?;
            let (len, after) = after.split_first_chunk::<2>()?;
            let len = usize::from(u16::from_be_bytes(*len));
            let (value, tail) = after.split_at_checked(len)?;
            rest = tail;
            match kind {
                TLV_DIRECTION => match value {
                    [byte] => direction = Some(CarrierDirection::from_u8(*byte)?),
                    _ => return None,
                },
                TLV_GEOHASH => geohash = Some(std::str::from_utf8(value).ok()?.to_string()),
                TLV_EVENT_JSON => event_json = Some(value.to_vec()),
                _ => {}
            }
        }
        Self::new(direction?, &geohash?, event_json?)
    }
}

#[cfg(test)]
#[path = "nostr_carrier_tests.rs"]
mod tests;
