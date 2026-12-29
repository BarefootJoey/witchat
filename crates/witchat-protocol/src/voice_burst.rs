//! Live push-to-talk bursts (iOS `VoiceBurstPacket`): the inner payload of
//! `NoisePayloadType::VoiceFrame` in DMs and of `MessageType::VoiceFrame` on
//! the public mesh. The finalized note follows as a normal voice file named
//! `voice_<burst id hex>.m4a`.
//!
//! ```text
//! [burstID: 8][seq: u16 BE][flags: u8][payload…]
//! flags 0x01 START    payload = [codec: u8]
//! flags 0x02 END      payload = [totalDataPackets: u16 BE][durationMs: u32 BE]
//! flags 0x04 CANCELED payload empty
//! flags 0x00 data     payload = repeated [len: u16 BE][AAC-LC frame]
//! ```

pub const BURST_ID_LEN: usize = 8;
const HEADER_LEN: usize = BURST_ID_LEN + 3;
/// iOS rejects packets carrying more frames than this.
pub const MAX_FRAMES_PER_PACKET: usize = 8;
/// AAC-LC, 16 kHz, mono — the only codec iOS sends.
pub const CODEC_AAC_LC_16K_MONO: u8 = 0x01;

const START: u8 = 0x01;
const END: u8 = 0x02;
const CANCELED: u8 = 0x04;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BurstKind {
    Start { codec: u8 },
    Frames(Vec<Vec<u8>>),
    End { total_data_packets: u16, duration_ms: u32 },
    Canceled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceBurst {
    pub burst_id: [u8; BURST_ID_LEN],
    pub seq: u16,
    pub kind: BurstKind,
}

impl VoiceBurst {
    pub fn burst_hex(&self) -> String {
        hex::encode(self.burst_id)
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() < HEADER_LEN {
            return None;
        }
        let burst_id: [u8; BURST_ID_LEN] = data[..BURST_ID_LEN].try_into().ok()?;
        let seq = u16::from_be_bytes([data[BURST_ID_LEN], data[BURST_ID_LEN + 1]]);
        let payload = &data[HEADER_LEN..];
        let kind = match data[BURST_ID_LEN + 2] {
            START => {
                let codec = *payload.first()?;
                if codec != CODEC_AAC_LC_16K_MONO {
                    return None;
                }
                BurstKind::Start { codec }
            }
            END => {
                let b = payload.get(..6)?;
                BurstKind::End {
                    total_data_packets: u16::from_be_bytes([b[0], b[1]]),
                    duration_ms: u32::from_be_bytes([b[2], b[3], b[4], b[5]]),
                }
            }
            CANCELED => BurstKind::Canceled,
            0 => BurstKind::Frames(decode_frames(payload)?),
            _ => return None,
        };
        Some(Self { burst_id, seq, kind })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + 8);
        out.extend_from_slice(&self.burst_id);
        out.extend_from_slice(&self.seq.to_be_bytes());
        match &self.kind {
            BurstKind::Start { codec } => out.extend_from_slice(&[START, *codec]),
            BurstKind::Frames(frames) => {
                out.push(0);
                for frame in frames {
                    out.extend_from_slice(&(frame.len() as u16).to_be_bytes());
                    out.extend_from_slice(frame);
                }
            }
            BurstKind::End { total_data_packets, duration_ms } => {
                out.push(END);
                out.extend_from_slice(&total_data_packets.to_be_bytes());
                out.extend_from_slice(&duration_ms.to_be_bytes());
            }
            BurstKind::Canceled => out.push(CANCELED),
        }
        out
    }
}

fn decode_frames(mut payload: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut frames = Vec::new();
    while !payload.is_empty() {
        let len_bytes = payload.get(..2)?;
        let len = u16::from_be_bytes([len_bytes[0], len_bytes[1]]) as usize;
        if len == 0 || frames.len() >= MAX_FRAMES_PER_PACKET {
            return None;
        }
        frames.push(payload.get(2..2 + len)?.to_vec());
        payload = &payload[2 + len..];
    }
    (!frames.is_empty()).then_some(frames)
}

/// iOS `pttMaxBurstContentBytes`: an encoded burst packet never exceeds this,
/// so a DM's Noise ciphertext fits the 256-byte padding bucket and voice never
/// enters the fragment path.
pub const MAX_BURST_CONTENT: usize = 210;

/// Groups encoded frames into data packets (iOS `VoiceBurstPacketizer`).
/// seq 0 is START; data packets count up from 1.
#[derive(Debug)]
pub struct Packetizer {
    burst_id: [u8; BURST_ID_LEN],
    budget: usize,
    pending: Vec<Vec<u8>>,
    pending_size: usize,
    next_seq: u16,
    data_packets: u16,
}

impl Packetizer {
    pub fn new(burst_id: [u8; BURST_ID_LEN]) -> Self {
        Self { burst_id, budget: MAX_BURST_CONTENT, pending: Vec::new(), pending_size: 0, next_seq: 1, data_packets: 0 }
    }

    pub fn burst_id(&self) -> [u8; BURST_ID_LEN] {
        self.burst_id
    }

    /// The seq the next packet (data, END or CANCELED) takes.
    pub fn next_seq(&self) -> u16 {
        self.next_seq
    }

    pub fn data_packets(&self) -> u16 {
        self.data_packets
    }

    /// Adds one frame, returning any packet that filled. A frame too big for
    /// any packet is dropped, as on iOS: the receiver fills the gap with silence.
    pub fn add(&mut self, frame: Vec<u8>) -> Vec<Vec<u8>> {
        let cost = 2 + frame.len();
        if frame.is_empty() || HEADER_LEN + cost > self.budget {
            return Vec::new();
        }
        let full = HEADER_LEN + self.pending_size + cost > self.budget || self.pending.len() >= MAX_FRAMES_PER_PACKET;
        let out = if !self.pending.is_empty() && full { self.flush() } else { Vec::new() };
        self.pending.push(frame);
        self.pending_size += cost;
        out
    }

    /// The buffered frames as one data packet, if any.
    pub fn flush(&mut self) -> Vec<Vec<u8>> {
        if self.pending.is_empty() {
            return Vec::new();
        }
        let frames = std::mem::take(&mut self.pending);
        self.pending_size = 0;
        let packet = VoiceBurst { burst_id: self.burst_id, seq: self.next_seq, kind: BurstKind::Frames(frames) };
        self.next_seq = self.next_seq.wrapping_add(1);
        self.data_packets = self.data_packets.wrapping_add(1);
        vec![packet.encode()]
    }

    /// START, END or CANCELED for this burst (START is always seq 0).
    pub fn control(&self, kind: BurstKind) -> Vec<u8> {
        let seq = if matches!(kind, BurstKind::Start { .. }) { 0 } else { self.next_seq };
        VoiceBurst { burst_id: self.burst_id, seq, kind }.encode()
    }
}

/// The burst a finalized note belongs to, from its `voice_<16 hex>.m4a` name.
pub fn burst_of_note(file_name: &str) -> Option<String> {
    let hex = file_name.strip_prefix("voice_")?.strip_suffix(".m4a")?;
    (hex.len() == BURST_ID_LEN * 2 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hex.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn burst(kind: BurstKind) -> VoiceBurst {
        VoiceBurst { burst_id: [0xAB; 8], seq: 3, kind }
    }

    #[test]
    fn every_kind_roundtrips() {
        for kind in [
            BurstKind::Start { codec: CODEC_AAC_LC_16K_MONO },
            BurstKind::Frames(vec![vec![1, 2, 3], vec![4]]),
            BurstKind::End { total_data_packets: 40, duration_ms: 2560 },
            BurstKind::Canceled,
        ] {
            let b = burst(kind);
            assert_eq!(VoiceBurst::decode(&b.encode()), Some(b));
        }
    }

    #[test]
    fn malformed_bursts_are_rejected() {
        let mut start = burst(BurstKind::Start { codec: 9 }).encode();
        assert!(VoiceBurst::decode(&start).is_none(), "unknown codec");
        start.truncate(5);
        assert!(VoiceBurst::decode(&start).is_none(), "short header");
        let mut frames = burst(BurstKind::Frames(vec![vec![1, 2, 3]])).encode();
        frames.pop();
        assert!(VoiceBurst::decode(&frames).is_none(), "frame runs past the end");
        let many = burst(BurstKind::Frames(vec![vec![1]; MAX_FRAMES_PER_PACKET + 1])).encode();
        assert!(VoiceBurst::decode(&many).is_none(), "too many frames");
    }

    #[test]
    fn packetizer_numbers_data_from_one_and_flushes_each_batch() {
        let mut p = Packetizer::new([7; 8]);
        assert_eq!(VoiceBurst::decode(&p.control(BurstKind::Start { codec: CODEC_AAC_LC_16K_MONO })).unwrap().seq, 0);
        assert!(p.add(vec![1; 130]).is_empty(), "held until the next frame or a flush");
        let first = p.add(vec![2; 130]);
        assert_eq!(first.len(), 1, "two 130 B frames do not fit 210 B");
        let decoded = VoiceBurst::decode(&first[0]).unwrap();
        assert_eq!((decoded.seq, decoded.kind), (1, BurstKind::Frames(vec![vec![1; 130]])));
        let second = p.flush();
        assert_eq!(VoiceBurst::decode(&second[0]).unwrap().seq, 2);
        assert!(p.flush().is_empty());
        assert_eq!((p.data_packets(), p.next_seq()), (2, 3));
        let end = VoiceBurst::decode(&p.control(BurstKind::End { total_data_packets: 2, duration_ms: 128 })).unwrap();
        assert_eq!(end.seq, 3);
    }

    #[test]
    fn packetizer_never_exceeds_the_budget() {
        let mut p = Packetizer::new([7; 8]);
        let largest = MAX_BURST_CONTENT - HEADER_LEN - 2;
        assert!(p.add(vec![9; largest + 1]).is_empty() && p.flush().is_empty(), "oversized frame dropped");
        p.add(vec![9; largest]);
        assert_eq!(p.flush()[0].len(), MAX_BURST_CONTENT, "a frame that just fits is sent");
        assert!(p.add(Vec::new()).is_empty() && p.flush().is_empty(), "empty frame dropped");
        let mut packets = Vec::new();
        for _ in 0..20 {
            packets.extend(p.add(vec![5; 3]));
        }
        packets.extend(p.flush());
        for packet in &packets {
            assert!(packet.len() <= MAX_BURST_CONTENT);
            let BurstKind::Frames(frames) = VoiceBurst::decode(packet).unwrap().kind else { panic!() };
            assert!(frames.len() <= MAX_FRAMES_PER_PACKET);
        }
        assert_eq!(packets.len(), 3, "20 tiny frames in packets of 8");
    }

    #[test]
    fn notes_name_their_burst() {
        assert_eq!(burst_of_note("voice_ABABABABABABABAB.m4a").as_deref(), Some("abababababababab"));
        assert!(burst_of_note("voice_AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE.m4a").is_none());
        assert!(burst_of_note("img_1.jpg").is_none());
    }

    #[test]
    fn burst_id_and_hex_name_the_burst() {
        let id = [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF];
        assert_eq!(Packetizer::new(id).burst_id(), id);
        assert_eq!(VoiceBurst { burst_id: id, seq: 0, kind: BurstKind::Canceled }.burst_hex(), "0123456789abcdef");
    }

    #[test]
    fn a_frame_filling_the_whole_budget_alone_is_kept() {
        // Header 11 + length 2 + 197 = 210, exactly MAX_BURST_CONTENT.
        let mut p = Packetizer::new([1; 8]);
        assert!(p.add(vec![7; 197]).is_empty());
        let packet = p.flush();
        assert_eq!(packet[0].len(), MAX_BURST_CONTENT);
        assert!(p.add(vec![7; 198]).is_empty());
        assert!(p.flush().is_empty(), "198 bytes never fit, so it was dropped");
    }

    #[test]
    fn note_names_need_sixteen_hex_digits() {
        assert_eq!(burst_of_note("voice_zzzzzzzzzzzzzzzz.m4a"), None, "right length, not hex");
        assert_eq!(burst_of_note("voice_abcd.m4a"), None, "hex, wrong length");
    }

    #[test]
    fn two_frames_exactly_filling_a_packet_share_it() {
        // 11 + (2 + 97) + (2 + 98) = 210.
        let mut p = Packetizer::new([1; 8]);
        assert!(p.add(vec![1; 97]).is_empty());
        assert!(p.add(vec![2; 98]).is_empty(), "no flush at exactly the budget");
        let packet = p.flush();
        assert_eq!(packet.len(), 1);
        assert_eq!(packet[0].len(), MAX_BURST_CONTENT);
    }
}
