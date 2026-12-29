//! Counters since start, for the debug tab and the health log line. Reasons
//! are fixed strings so totals stay comparable across runs and reports.

use crate::gossip::SyncStats;
use crate::router::MeshRouter;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MeshStats {
    /// First sightings by packet type (duplicates count as drops).
    pub received: BTreeMap<&'static str, u64>,
    /// Packets we passed on with TTL left.
    pub relayed: u64,
    pub relayed_by_type: BTreeMap<&'static str, u64>,
    /// Distinct senders we relayed for (a count; the ids stay in the router).
    pub relayed_for: usize,
    /// Courier letters we carried and handed to their recipient.
    pub courier_delivered: u64,
    pub drops: BTreeMap<&'static str, u64>,
    pub sync: SyncStats,
}

impl MeshStats {
    pub fn received_total(&self) -> u64 {
        self.received.values().sum()
    }

    pub fn dropped_total(&self) -> u64 {
        self.drops.values().sum()
    }

    /// `a=1 b=2`, sorted by name; `-` when empty.
    pub fn line(map: &BTreeMap<&'static str, u64>) -> String {
        if map.is_empty() {
            return "-".into();
        }
        map.iter().map(|(k, v)| format!("{}={v}", k.replace(' ', "_"))).collect::<Vec<_>>().join(" ")
    }
}

impl MeshRouter {
    pub(crate) fn drop_packet(&mut self, reason: &'static str) {
        *self.stats.drops.entry(reason).or_default() += 1;
    }

    pub(crate) fn count_received(&mut self, type_name: &'static str) {
        *self.stats.received.entry(type_name).or_default() += 1;
    }

    pub fn stats(&self) -> MeshStats {
        MeshStats { sync: self.sync_stats(), relayed_for: self.relayed_for.len(), ..self.stats.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_is_stable_and_grep_friendly() {
        let mut map = BTreeMap::new();
        assert_eq!(MeshStats::line(&map), "-");
        map.insert("not for us", 2);
        map.insert("duplicate", 5);
        assert_eq!(MeshStats::line(&map), "duplicate=5 not_for_us=2");
    }

    #[test]
    fn totals_add_up_every_reason() {
        let mut stats = MeshStats::default();
        stats.received.insert("announce", 2);
        stats.received.insert("message", 3);
        stats.drops.insert("duplicate", 4);
        stats.drops.insert("stale", 5);
        assert_eq!((stats.received_total(), stats.dropped_total()), (5, 9));
        assert_eq!(MeshStats::default().received_total(), 0);
    }

    #[test]
    fn the_router_counts_arrivals_and_adds_sync_and_relay_figures() {
        let mut router = MeshRouter::new(witchat_crypto::Identity::generate("alice"));
        router.count_received("message");
        router.count_received("message");
        router.count_received("announce");
        router.relayed_for.insert("someone".into());
        let alice = MeshRouter::new(witchat_crypto::Identity::generate("bob"));
        router.ingest_packet(alice.build_announce().unwrap());
        let stats = router.stats();
        assert_eq!(stats.received.get("message"), Some(&2));
        assert_eq!(stats.relayed_for, 2, "the one set here and bob, whose announce was relayed");
        assert_eq!(stats.sync, router.sync_stats());
        assert_eq!(stats.sync.held_announces, 1);
    }
}
