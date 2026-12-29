//! Exact limits of group state, buffers and the outbox, and the rules a
//! normal crew never exercises (co-admin invites, same-epoch rosters).

use super::outbox::{OutboxEntry, MAX_ATTEMPTS, TTL_MS};
use super::receive::{BUFFER_MAX_PAYLOAD, BUFFER_PER_GROUP};
use super::test_support::*;
use super::*;
use crate::events::MeshEvent;
use std::collections::BTreeSet;
use witchat_crypto::group::{seal_message, Outgoing};
use witchat_protocol::group::{KEY_LEN, MAX_GROUPS};

fn envelope(group_id: GroupId, epoch: u32, total_len: usize) -> Vec<u8> {
    let sized = |body: usize| {
        GroupMessageEnvelope { group_id, epoch, nonce: [0; 12], ciphertext: vec![7; body], silent_telemetry: false }
            .encode()
            .unwrap()
    };
    let overhead = sized(16).len() - 16;
    let bytes = sized(total_len - overhead);
    assert_eq!(bytes.len(), total_len);
    bytes
}

fn sealed(c: &Crew, message_id: &str) -> Vec<u8> {
    let key = c.alice.group_book().key(&c.gid).unwrap();
    let msg =
        Outgoing { content: "hi", message_id, nickname: "alice", timestamp_ms: now_millis(), nostr_binding: None };
    seal_message(&msg, c.alice.identity.signing_key(), &c.gid, epoch(&c.alice, &c.gid).unwrap(), key).unwrap()
}

fn shown(r: &mut MeshRouter, payload: &[u8]) -> usize {
    let mut out = Ingest::default();
    r.open_group_message(payload, now_millis(), &mut out);
    out.events.iter().filter(|e| matches!(e, MeshEvent::GroupMessage { .. })).count()
}

#[test]
fn limits_match_ios() {
    assert_eq!(book::MAX_REMOVED, 2 * MAX_GROUPS);
    assert_eq!(book::MAX_REMOVED, 128);
    assert_eq!(TTL_MS, 86_400_000);
}

#[test]
fn an_earlier_message_replayed_after_a_later_one_shows_once() {
    let mut c = crew();
    let (first, second) = (sealed(&c, "A1"), sealed(&c, "A2"));
    assert_eq!(shown(&mut c.bob, &first), 1);
    assert_eq!(shown(&mut c.bob, &second), 1);
    assert_eq!(shown(&mut c.bob, &first), 0, "still remembered");
}

#[test]
fn a_message_of_exactly_the_buffer_limit_waits() {
    let mut c = crew();
    let ahead = epoch(&c.bob, &c.gid).unwrap() + 1;
    c.bob.open_group_message(&envelope(c.gid, ahead, BUFFER_MAX_PAYLOAD), now_millis(), &mut Ingest::default());
    assert_eq!(held_count(&c.bob, &c.gid), 1);

    let unknown = [0x5A; 16];
    let mut out = Ingest::default();
    c.bob.open_group_message_from_nostr(&envelope(unknown, 1, BUFFER_MAX_PAYLOAD), now_millis(), &mut out);
    assert_eq!(c.bob.groups.receive.awaiting.len(), 1, "an unknown group's message waits too");
    let over = envelope(unknown, 1, BUFFER_MAX_PAYLOAD + 1);
    c.bob.open_group_message_from_nostr(&over, now_millis(), &mut out);
    assert_eq!(c.bob.groups.receive.awaiting.len(), 1);
}

#[test]
fn a_full_buffer_drops_its_oldest_message() {
    let mut c = crew();
    let ahead = epoch(&c.bob, &c.gid).unwrap() + 1;
    for i in 0..=BUFFER_PER_GROUP {
        c.bob.open_group_message(&envelope(c.gid, ahead, 100 + i), now_millis(), &mut Ingest::default());
    }
    let held = &c.bob.groups.receive.by_group[&c.gid];
    assert_eq!(held.len(), BUFFER_PER_GROUP);
    assert_eq!(held[0].payload.len(), 101, "the first one went");
}

#[test]
fn a_message_for_a_later_epoch_still_waits_after_a_state_change() {
    let mut c = crew();
    let two_ahead = epoch(&c.bob, &c.gid).unwrap() + 2;
    c.bob.open_group_message(&envelope(c.gid, two_ahead, 200), now_millis(), &mut Ingest::default());
    let state = next_state(&c, &c.alice);
    let packet = forged_state(&mut c.alice, &c.bob, state, false);
    c.bob.ingest_packet(packet);
    assert_eq!(epoch(&c.bob, &c.gid), Some(two_ahead - 1));
    assert_eq!(held_count(&c.bob, &c.gid), 1);
}

#[test]
fn new_state_and_a_cleared_buffer_reset_only_their_own_group() {
    let mut c = crew();
    let (alice, other) = (c.alice.my_fingerprint(), [0x77; 16]);
    let now = std::time::Instant::now();
    c.bob.groups.last_key_sync.insert((c.gid, alice), now);
    c.bob.groups.last_key_sync.insert((other, alice), now);
    let state = next_state(&c, &c.alice);
    let packet = forged_state(&mut c.alice, &c.bob, state, false);
    c.bob.ingest_packet(packet);
    let left: Vec<GroupId> = c.bob.groups.last_key_sync.keys().map(|(g, _)| *g).collect();
    assert_eq!(left, [other], "a state ends this group's request cooldown only");

    c.bob.groups.last_key_sync.insert((c.gid, alice), now);
    c.bob.clear_group_buffers(&other);
    let left: Vec<GroupId> = c.bob.groups.last_key_sync.keys().map(|(g, _)| *g).collect();
    assert_eq!(left, [c.gid]);
}

#[test]
fn a_co_admin_may_invite_but_a_plain_member_may_not() {
    let mut c = co_admin_crew();
    let mut dave = router("dave");
    link(&mut c.bob, &mut dave);
    let (events, _) = invite(&mut c.bob, &mut dave, &c.gid);
    assert!(joined(&events).is_some(), "a listed co-admin's invite to a new member");

    let mut erin = router("erin");
    link(&mut c.carol, &mut erin);
    let mut g = c.alice.group_book().group(&c.gid).unwrap().clone();
    g.members.push(member_of(&erin));
    let state = g.to_state([9; KEY_LEN], c.carol.my_fingerprint());
    let packet = forged_state(&mut c.carol, &erin, state, true);
    erin.ingest_packet(packet);
    assert!(erin.group_book().group(&c.gid).is_none(), "carol is neither creator nor admin");
}

#[test]
fn a_roster_change_at_the_same_epoch_and_key_is_taken() {
    let mut c = crew();
    let dave = router("dave");
    let mut g = c.alice.group_book().group(&c.gid).unwrap().clone();
    g.members.push(member_of(&dave));
    let key = *c.alice.group_book().key(&c.gid).unwrap();
    let state = g.to_state(key, c.alice.my_fingerprint());
    let packet = forged_state(&mut c.alice, &c.bob, state, false);
    c.bob.ingest_packet(packet);
    assert!(c.bob.group_book().group(&c.gid).is_some_and(|g| g.is_member(&dave.my_fingerprint())));
}

#[test]
fn a_message_of_exactly_the_length_limit_is_sent() {
    let mut c = crew();
    let longest = "x".repeat(commands::MAX_CONTENT_CHARS);
    assert!(c.alice.send_group_message(&c.gid, &longest).is_ok());
    assert_eq!(c.alice.send_group_message(&c.gid, &format!("{longest}x")).err(), Some(GroupError::TooLong));
}

#[test]
fn errors_read_as_sentences() {
    let texts: Vec<String> = [
        GroupError::InvalidName,
        GroupError::UnknownGroup,
        GroupError::NotAdmin,
        GroupError::PeerUnavailable,
        GroupError::AlreadyMember,
        GroupError::Full,
        GroupError::NotMember,
        GroupError::CannotRemoveCreator,
        GroupError::TooLong,
        GroupError::Unavailable,
        GroupError::Failed,
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    assert_eq!(texts[0], "a group name is 1 to 40 characters");
    assert_eq!(texts[5], "the group is full (64 members)");
    assert_eq!(texts[10], "the group operation failed");
    assert_eq!(texts.iter().collect::<BTreeSet<_>>().len(), texts.len(), "each one distinct");
}

#[test]
fn the_creator_is_listed_once_among_admins() {
    let c = crew();
    let mut g = c.alice.group_book().group(&c.gid).unwrap().clone();
    let (alice, bob) = (c.alice.my_fingerprint(), c.bob.my_fingerprint());
    g.admins = vec![bob, alice];
    assert_eq!(g.all_admins(), [alice, bob]);
}

#[test]
fn a_state_sender_reads_as_its_peer_or_nostr_key() {
    let c = crew();
    let bob = StateFrom::Mesh(c.bob.local_peer_id());
    assert_eq!(bob.to_string(), c.bob.local_peer_id().hex);
    assert_eq!(c.alice.state_nickname(&bob), "bob");
    let nostr = StateFrom::Nostr([0xAB; 32]);
    assert_eq!(nostr.to_string(), "nostr:abababab");
    assert_eq!(c.alice.state_nickname(&nostr), "nostr:abababab");
}

fn queued(c: &Crew, message_id: &str, epoch: u32) -> OutboxEntry {
    let pending = BTreeSet::from([c.bob.my_fingerprint()]);
    OutboxEntry::new(c.gid, message_id.into(), envelope(c.gid, epoch, 120), pending, false, now_millis()).unwrap()
}

#[test]
fn a_failure_counts_only_for_a_member_still_pending() {
    let c = crew();
    let mut outbox = outbox::GroupOutbox::default();
    assert!(outbox.is_empty());
    outbox.enqueue(queued(&c, "M", 3));
    assert!(!outbox.is_empty());
    let carol = c.carol.my_fingerprint();
    for _ in 0..MAX_ATTEMPTS {
        assert!(outbox.record_failure(&c.gid, "M", &carol).is_none());
        assert!(outbox.entries()[0].attempts.is_empty(), "carol was never pending");
    }
}

#[test]
fn a_stale_epoch_entry_is_pruned_and_reported_as_undelivered() {
    let mut c = crew();
    let current = epoch(&c.alice, &c.gid).unwrap();
    c.alice.groups.book.outbox.enqueue(queued(&c, "OLD", current - 1));
    let out = c.alice.flush_group_nostr(false);
    let failed: Vec<&str> = out
        .events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::GroupUndelivered { message_id, .. } => Some(message_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(failed, ["OLD"]);
    assert!(c.alice.group_book().outbox().is_empty());
}

#[test]
fn a_relay_confirmation_settles_its_own_message_not_an_older_one() {
    let mut c = crew();
    let current = epoch(&c.alice, &c.gid).unwrap();
    let bob = c.bob.my_fingerprint();
    let mut outbox = outbox::GroupOutbox::default();
    outbox.enqueue(queued(&c, "OLD", current + 7));
    outbox.enqueue(queued(&c, "NEW", current));
    c.alice.groups.book.outbox = outbox;
    let receipt = NostrReceipt::Message { group_id: c.gid, message_id: "NEW".into(), member: bob };
    c.alice.group_nostr_result(receipt, true, true);
    let left: Vec<&str> = c.alice.group_book().outbox().entries().iter().map(|e| e.message_id.as_str()).collect();
    assert_eq!(left, ["OLD"]);
}
