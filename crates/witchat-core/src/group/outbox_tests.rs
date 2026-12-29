use super::*;

const NOW: u64 = 1_765_000_000_000;

fn payload(gid: u8, epoch: u32) -> Vec<u8> {
    GroupMessageEnvelope {
        group_id: [gid; 16],
        epoch,
        nonce: [0; 12],
        ciphertext: vec![1; 32],
        silent_telemetry: false,
    }
    .encode()
    .unwrap()
}

fn entry(gid: u8, id: &str, members: &[u8]) -> OutboxEntry {
    let pending = members.iter().map(|m| [*m; 32]).collect();
    OutboxEntry::new([gid; 16], id.into(), payload(gid, 1), pending, false, NOW).unwrap()
}

fn ids(outbox: &GroupOutbox) -> Vec<&str> {
    outbox.entries().iter().map(|e| e.message_id.as_str()).collect()
}

fn roster(gid: u8, epoch: u32, members: &[u8]) -> HashMap<GroupId, (u32, BTreeSet<Fingerprint>)> {
    HashMap::from([([gid; 16], (epoch, members.iter().map(|m| [*m; 32]).collect()))])
}

#[test]
fn an_entry_reads_its_epoch_and_needs_a_member() {
    assert_eq!(entry(1, "a", &[2]).epoch, 1);
    assert!(OutboxEntry::new([1; 16], "a".into(), vec![1, 2, 3], BTreeSet::new(), false, NOW).is_none());
    let mut outbox = GroupOutbox::default();
    assert!(outbox.enqueue(entry(1, "a", &[])).is_empty());
    assert!(outbox.is_empty(), "nobody to deliver to");
}

#[test]
fn the_oldest_go_first_past_100_per_group_and_400_in_all() {
    let mut outbox = GroupOutbox::default();
    for i in 0..PER_GROUP {
        assert!(outbox.enqueue(entry(1, &format!("a{i}"), &[2])).is_empty());
    }
    outbox.enqueue(entry(2, "other", &[2]));
    let evicted = outbox.enqueue(entry(1, "newest", &[2]));
    assert_eq!(evicted.iter().map(|e| e.message_id.as_str()).collect::<Vec<_>>(), ["a0"]);
    assert!(ids(&outbox).contains(&"other"), "another group's entry stays");
    for g in 3..7u8 {
        for i in 0..PER_GROUP {
            outbox.enqueue(entry(g, &format!("{g}-{i}"), &[2]));
        }
    }
    assert_eq!(outbox.entries().len(), TOTAL);
    assert!(!ids(&outbox).contains(&"other"));
}

#[test]
fn the_same_message_replaces_its_entry() {
    let mut outbox = GroupOutbox::default();
    outbox.enqueue(entry(1, "a", &[2]));
    outbox.enqueue(entry(1, "b", &[2]));
    outbox.enqueue(entry(1, "a", &[3]));
    assert_eq!(ids(&outbox), ["b", "a"]);
    assert!(outbox.entries()[1].pending.contains(&[3; 32]));
}

#[test]
fn confirmations_clear_members_and_then_the_entry() {
    let mut outbox = GroupOutbox::default();
    outbox.enqueue(entry(1, "a", &[2, 3]));
    assert_eq!(outbox.mark_delivered(&[1; 16], "a", &[9; 32]), None, "not pending");
    assert_eq!(outbox.mark_delivered(&[1; 16], "a", &[2; 32]), Some(true));
    assert_eq!(outbox.mark_delivered(&[1; 16], "a", &[2; 32]), None, "already confirmed");
    assert!(outbox.entries()[0].had_nostr_confirmation);
    assert_eq!(outbox.mark_delivered(&[1; 16], "a", &[3; 32]), Some(false));
    assert!(outbox.is_empty());
}

#[test]
fn a_member_is_given_up_after_eight_failed_tries() {
    let mut outbox = GroupOutbox::default();
    outbox.enqueue(entry(1, "a", &[2, 3]));
    for _ in 1..MAX_ATTEMPTS {
        assert!(outbox.record_failure(&[1; 16], "a", &[2; 32]).is_none());
    }
    assert_eq!(outbox.entries()[0].attempts.get(&[2; 32]), Some(&(MAX_ATTEMPTS - 1)));
    assert!(outbox.record_failure(&[1; 16], "a", &[2; 32]).is_none(), "member 3 is still owed");
    assert_eq!(outbox.entries()[0].pending, BTreeSet::from([[3; 32]]));
    assert!(outbox.record_failure(&[1; 16], "a", &[2; 32]).is_none(), "no longer pending");
    for _ in 1..MAX_ATTEMPTS {
        outbox.record_failure(&[1; 16], "a", &[3; 32]);
    }
    let dropped = outbox.record_failure(&[1; 16], "a", &[3; 32]).unwrap();
    assert!(dropped.unheard() && outbox.is_empty());
}

#[test]
fn pruning_drops_expired_stale_and_memberless_entries() {
    let mut outbox = GroupOutbox::default();
    outbox.enqueue(entry(1, "fresh", &[2, 3]));
    let mut old = entry(1, "old", &[2]);
    old.created_ms = NOW - TTL_MS - 1;
    outbox.enqueue(old);
    let mut heard = entry(1, "heard", &[3]);
    heard.had_mesh_delivery = true;
    outbox.enqueue(heard);
    let mut confirmed = entry(1, "confirmed", &[2]);
    confirmed.had_nostr_confirmation = true;
    confirmed.created_ms = NOW - TTL_MS - 1;
    outbox.enqueue(confirmed);
    outbox.enqueue(entry(9, "left", &[2]));

    let failed = outbox.prune(NOW, &roster(1, 1, &[2]));
    let failed: Vec<_> = failed.iter().map(|e| e.message_id.as_str()).collect();
    assert_eq!(failed, ["old"], "a heard entry and a left group's entry go quietly");
    assert_eq!(ids(&outbox), ["fresh"]);
    assert_eq!(outbox.entries()[0].pending, BTreeSet::from([[2; 32]]), "a member who left is dropped");

    assert_eq!(outbox.prune(NOW, &roster(1, 2, &[2])).len(), 1, "a rotation makes it stale");
    assert!(outbox.is_empty());
}

#[test]
fn an_entry_just_inside_the_day_stays() {
    let mut outbox = GroupOutbox::default();
    let mut edge = entry(1, "edge", &[2]);
    edge.created_ms = NOW - TTL_MS;
    outbox.enqueue(edge);
    assert!(outbox.prune(NOW, &roster(1, 1, &[2])).is_empty());
    assert_eq!(ids(&outbox), ["edge"]);
}

#[test]
fn mesh_delivery_is_marked_per_message() {
    let mut outbox = GroupOutbox::default();
    outbox.enqueue(entry(1, "a", &[2]));
    outbox.enqueue(entry(1, "b", &[2]));
    assert!(outbox.mark_mesh(&[1; 16], &BTreeSet::from(["a".to_string()])));
    assert!(!outbox.mark_mesh(&[1; 16], &BTreeSet::from(["a".to_string()])), "already marked");
    let marks: Vec<_> = outbox.entries().iter().map(|e| e.had_mesh_delivery).collect();
    assert_eq!(marks, [true, false]);
    outbox.remove_group(&[1; 16]);
    assert!(outbox.is_empty());
}

#[test]
fn the_outbox_round_trips_and_drops_what_does_not_parse() {
    let mut outbox = GroupOutbox::default();
    let mut a = entry(1, "a", &[2, 3]);
    a.had_nostr_confirmation = true;
    a.attempts.insert([2; 32], 3);
    outbox.enqueue(a);
    outbox.enqueue(entry(2, "b", &[4]));
    let mut stored = outbox.to_stored();
    assert_eq!(GroupOutbox::from_stored(&stored), outbox);
    stored[1].payload = "zz".into();
    stored[0].attempts.insert(hexutil::encode(&[9; 32]), 5);
    let back = GroupOutbox::from_stored(&stored);
    assert_eq!(ids(&back), ["a"]);
    assert_eq!(back.entries()[0].attempts.len(), 1, "tries for someone not pending are dropped");
}
