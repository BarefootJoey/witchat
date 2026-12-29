//! One bounded gossip queue (iOS `PacketStore`): oldest first, keyed by sync
//! id, capped by count and by retained payload bytes. Public messages, group
//! messages and broadcast fragments each keep one.

use std::collections::VecDeque;
use witchat_protocol::{gcs, Packet};

/// `CAP` packets and `BUDGET` retained payload bytes at most.
#[derive(Debug, Default)]
pub(crate) struct PacketRing<const CAP: usize, const BUDGET: usize> {
    items: VecDeque<([u8; 16], Packet)>,
    /// Sum of retained payload bytes of `items`.
    pub(crate) bytes: usize,
}

impl<const CAP: usize, const BUDGET: usize> PacketRing<CAP, BUDGET> {
    /// Keep `packet` unless it is already held or alone exceeds the byte
    /// budget (so one packet cannot evict the whole store trying to fit).
    /// The oldest go first until both caps hold. True when the ring changed.
    pub(crate) fn insert(&mut self, packet: Packet) -> bool {
        let n = packet.retained_payload_bytes();
        if n > BUDGET {
            return false;
        }
        let id = gcs::packet_id(&packet);
        if self.items.iter().any(|(held, _)| *held == id) {
            return false;
        }
        self.items.push_back((id, packet));
        self.bytes += n;
        while self.items.len() > CAP || self.bytes > BUDGET {
            let Some((_, old)) = self.items.pop_front() else { break };
            self.bytes = self.bytes.saturating_sub(old.retained_payload_bytes());
        }
        true
    }

    /// Drop what `keep` rejects. True when anything went.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&Packet) -> bool) -> bool {
        let before = self.items.len();
        self.items.retain(|(_, p)| keep(p));
        self.bytes = self.items.iter().map(|(_, p)| p.retained_payload_bytes()).sum();
        self.items.len() != before
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &([u8; 16], Packet)> {
        self.items.iter()
    }

    pub(crate) fn packets(&self) -> impl Iterator<Item = &Packet> {
        self.items.iter().map(|(_, p)| p)
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    #[cfg(test)]
    pub(crate) fn front(&self) -> Option<&([u8; 16], Packet)> {
        self.items.front()
    }

    #[cfg(test)]
    pub(crate) fn back(&self) -> Option<&([u8; 16], Packet)> {
        self.items.back()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(payload: &[u8]) -> Packet {
        Packet::new(0x02, [1; 8], payload.to_vec())
    }

    #[test]
    fn pruning_gives_the_byte_budget_back() {
        let mut ring = PacketRing::<4, 10>::default();
        assert!(ring.insert(packet(b"aaaaaa")));
        assert!(ring.retain(|_| false));
        assert_eq!((ring.len(), ring.bytes), (0, 0));
        assert!(ring.insert(packet(b"bbbbbbbbbb")));
        assert!(ring.insert(packet(b"c")), "over budget: the oldest goes");
        assert_eq!((ring.len(), ring.bytes), (1, 1));
    }

    #[test]
    fn the_byte_budget_can_be_filled_exactly() {
        let mut ring = PacketRing::<4, 10>::default();
        assert!(ring.insert(packet(b"aaaa")));
        assert!(ring.insert(packet(b"bbbbbb")));
        assert_eq!((ring.len(), ring.bytes), (2, 10));
    }
}
