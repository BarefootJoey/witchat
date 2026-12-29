//! Group delivery over Nostr: the outbox, owed state, and inbound packets.

use super::super::nostr_tests::{bind, changed};
use super::super::test_support::*;
use super::*;
use crate::group::outbox::MAX_ATTEMPTS;
use std::time::{Duration, Instant};

/// A router with groups on and its Nostr binding set.
fn bound(name: &str, seed: u8) -> (MeshRouter, [u8; 32]) {
    let mut r = router(name);
    let (key, _) = bind(&mut r, seed);
    (r, key)
}

fn favorite(r: &mut MeshRouter, of: &MeshRouter, key: [u8; 32]) {
    let mut contacts = r.groups.nostr_contacts.clone();
    contacts.insert(of.my_fingerprint(), key);
    r.set_group_nostr_contacts(contacts);
}

fn receipts(out: &Ingest) -> Vec<&NostrReceipt> {
    out.nostr.iter().filter_map(|s| s.receipt.as_ref()).collect()
}

/// Alice (admin) invites Bob, who is announced but has no session, so the
/// invite stays owed; both have Nostr keys.
fn owed_invite() -> (MeshRouter, [u8; 32], MeshRouter, [u8; 32], GroupId) {
    let (mut alice, alice_key) = bound("alice", 3);
    let (mut bob, bob_key) = bound("bob", 4);
    meet(&mut alice, &mut bob);
    let gid = create(&mut alice);
    alice.invite_to_group(&gid, &bob.local_peer_id()).unwrap();
    assert!(alice.group_book().pending(&gid, &bob.my_fingerprint()).is_some());
    favorite(&mut alice, &bob, bob_key);
    (alice, alice_key, bob, bob_key, gid)
}

fn joined_by_nostr(bob: &mut MeshRouter, alice_key: [u8; 32], alice: &mut MeshRouter, gid: &GroupId) {
    let out = alice.flush_group_nostr(true);
    let send = out.nostr.into_iter().find(|s| matches!(s.receipt, Some(NostrReceipt::State { .. }))).unwrap();
    assert!(joined(&bob.ingest_group_nostr(alice_key, &send.packet).events).is_some());
    let receipt = send.receipt.unwrap();
    assert!(changed(&alice.group_nostr_result(receipt, true, true)));
    assert_eq!(alice.group_book().pending(gid, &bob.my_fingerprint()), None, "a relay confirmed it");
}

#[test]
fn a_sent_message_waits_in_the_outbox_until_a_relay_confirms_it() {
    let (mut alice, mut bob, gid) = {
        let (mut alice, _) = bound("alice", 3);
        let mut bob = router("bob");
        link(&mut alice, &mut bob);
        let gid = create(&mut alice);
        invite(&mut alice, &mut bob, &gid);
        (alice, bob, gid)
    };
    let (bob_key, _) = bind(&mut bob, 4);
    favorite(&mut alice, &bob, bob_key);
    let (mesh, _) = alice.send_group_message(&gid, "hi").unwrap();

    let offline = alice.flush_group_nostr(false);
    assert!(offline.nostr.is_empty() && changed(&offline), "queued and saved, nothing sent");
    let out = alice.flush_group_nostr(true);
    assert_eq!(out.nostr.len(), 1);
    let send = &out.nostr[0];
    assert_eq!(send.to, bob_key);
    assert_eq!((send.packet.type_id, &send.packet.payload), (MessageType::GroupMessage as u8, &mesh.payload));
    assert!(alice.flush_group_nostr(true).nostr.is_empty(), "in flight: not sent twice");

    let receipt = send.receipt.clone().unwrap();
    assert!(changed(&alice.group_nostr_result(receipt, true, true)));
    assert!(alice.group_book().outbox().is_empty());
    let idle = alice.flush_group_nostr(true);
    assert!(idle.nostr.is_empty() && !changed(&idle), "nothing left, nothing to save");
}

#[test]
fn a_failure_counts_only_while_a_relay_was_up() {
    let (mut alice, _, _, _, gid) = owed_invite();
    alice.send_group_message(&gid, "hi").unwrap();
    let send = |alice: &mut MeshRouter| {
        let out = alice.flush_group_nostr(true);
        receipts(&out).into_iter().find(|r| matches!(r, NostrReceipt::Message { .. })).cloned().unwrap()
    };
    let receipt = send(&mut alice);
    assert!(!changed(&alice.group_nostr_result(receipt, false, false)), "offline: nothing counted");
    assert!(alice.group_book().outbox().entries()[0].attempts.is_empty());
    for _ in 0..MAX_ATTEMPTS {
        let receipt = send(&mut alice);
        let out = alice.group_nostr_result(receipt, false, true);
        let undelivered = out.events.iter().any(|e| matches!(e, MeshEvent::GroupUndelivered { .. }));
        assert!(!undelivered, "Bob was in range when it was sent");
    }
    assert!(alice.group_book().outbox().is_empty(), "given up after {MAX_ATTEMPTS} tries");
}

#[test]
fn a_message_by_mesh_and_by_nostr_shows_once() {
    let (mut alice, alice_key) = bound("alice", 3);
    let mut bob = router("bob");
    link(&mut alice, &mut bob);
    let gid = create(&mut alice);
    invite(&mut alice, &mut bob, &gid);
    let (bob_key, _) = bind(&mut bob, 4);
    favorite(&mut alice, &bob, bob_key);
    let (mesh, _) = alice.send_group_message(&gid, "once").unwrap();
    let send = alice.flush_group_nostr(true).nostr.remove(0);
    assert_eq!(opened(&bob.ingest_group_nostr(alice_key, &send.packet)), ["alice: once"]);
    assert!(opened(&bob.ingest_packet(mesh)).is_empty());
}

#[test]
fn an_invite_over_nostr_is_taken_only_from_a_favorite() {
    let (mut alice, alice_key, mut bob, _, gid) = owed_invite();
    let out = alice.flush_group_nostr(true);
    let packet = &out.nostr[0].packet;
    assert_eq!(packet.payload[0], NoisePayloadType::GroupInvite as u8);
    assert!(joined(&bob.ingest_group_nostr(alice_key, packet).events).is_none(), "a stranger's key");
    assert!(bob.group_book().group(&gid).is_none());
    favorite(&mut bob, &alice, alice_key);
    assert!(joined(&bob.ingest_group_nostr(alice_key, packet).events).is_some());
}

#[test]
fn a_key_update_over_nostr_is_taken_from_an_admin_the_roster_names() {
    let (mut alice, alice_key, mut bob, _, gid) = owed_invite();
    favorite(&mut bob, &alice, alice_key);
    joined_by_nostr(&mut bob, alice_key, &mut alice, &gid);
    bob.set_group_nostr_contacts(HashMap::new());
    let mut carol = router("carol");
    meet(&mut alice, &mut carol);
    alice.invite_to_group(&gid, &carol.local_peer_id()).unwrap();
    let out = alice.flush_group_nostr(true);
    let update = out.nostr.iter().find(|s| s.to != alice_key && s.packet.payload[0] == 0x07).unwrap();
    bob.ingest_group_nostr(alice_key, &update.packet);
    assert_eq!(epoch(&bob, &gid), epoch(&alice, &gid), "alice's roster key proves her");
    let (_, mallory_key) = super::super::nostr_tests::nostr_key(9);
    let forged = alice.nostr_state_packet(NoisePayloadType::GroupKeyUpdate, &[1, 2, 3], &mallory_key);
    bob.ingest_group_nostr(mallory_key, &forged);
    assert_eq!(epoch(&bob, &gid), epoch(&alice, &gid));
}

#[test]
fn a_message_ahead_of_its_invite_waits_for_it() {
    let (mut alice, alice_key, mut bob, _, gid) = owed_invite();
    favorite(&mut bob, &alice, alice_key);
    alice.send_group_message(&gid, "early").unwrap();
    let out = alice.flush_group_nostr(true);
    let message = out.nostr.iter().find(|s| s.packet.type_id == MessageType::GroupMessage as u8).unwrap();
    let state = out.nostr.iter().find(|s| s.packet.type_id == MessageType::NoiseEncrypted as u8).unwrap();
    assert!(opened(&bob.ingest_group_nostr(alice_key, &message.packet)).is_empty());
    assert_eq!(opened(&bob.ingest_group_nostr(alice_key, &state.packet)), ["alice: early"]);
}

#[test]
fn a_held_message_asks_the_admin_for_the_key_over_nostr() {
    let (mut alice, alice_key, mut bob, bob_key, gid) = owed_invite();
    favorite(&mut bob, &alice, alice_key);
    joined_by_nostr(&mut bob, alice_key, &mut alice, &gid);
    // Alice rotates; Bob misses the update, then gets a newer message.
    let mut carol = router("carol");
    meet(&mut alice, &mut carol);
    alice.invite_to_group(&gid, &carol.local_peer_id()).unwrap();
    alice.send_group_message(&gid, "newer").unwrap();
    let out = alice.flush_group_nostr(true);
    let message = out.nostr.iter().find(|s| s.to == bob_key && s.packet.type_id == 0x25).unwrap();
    let held = bob.ingest_group_nostr(alice_key, &message.packet);
    assert!(opened(&held).is_empty());
    let request = held.nostr.iter().find(|s| s.to == alice_key).expect("a key-sync request over nostr");
    assert!(request.receipt.is_none());
    // Alice owes Bob the state again; the next flush carries it, and the held line opens.
    alice.group_nostr_result(out.nostr[0].receipt.clone().unwrap(), false, false);
    alice.ingest_group_nostr(bob_key, &request.packet);
    let resend = alice.flush_group_nostr(true);
    let state = resend.nostr.iter().find(|s| s.to == bob_key && s.packet.type_id == 0x11).unwrap();
    assert_eq!(opened(&bob.ingest_group_nostr(alice_key, &state.packet)), ["alice: newer"]);
}

#[test]
fn a_removed_member_is_told_over_nostr() {
    let (mut alice, alice_key, mut bob, bob_key, gid) = owed_invite();
    favorite(&mut bob, &alice, alice_key);
    joined_by_nostr(&mut bob, alice_key, &mut alice, &gid);
    let out = alice.remove_from_group(&gid, &bob.my_fingerprint()).unwrap();
    let notice = out.nostr.iter().find(|s| s.to == bob_key).expect("told over nostr");
    assert!(notice.receipt.is_none());
    let events = bob.ingest_group_nostr(alice_key, &notice.packet).events;
    assert!(events.iter().any(|e| matches!(e, MeshEvent::GroupRemoved { .. })));
}

#[test]
fn without_groups_nostr_traffic_is_ignored() {
    let (mut alice, alice_key, _, _, _) = owed_invite();
    let packet = alice.flush_group_nostr(true).nostr.remove(0).packet;
    let mut off = MeshRouter::new(witchat_crypto::Identity::generate("off"));
    assert!(off.ingest_group_nostr(alice_key, &packet).events.is_empty());
    let message = Packet::new(MessageType::GroupMessage as u8, [1; 8], envelope([5; 16], 1, 32));
    off.ingest_group_nostr(alice_key, &message);
    assert!(off.groups.receive.awaiting.is_empty(), "not even held");
    assert!(off.flush_group_nostr(true).nostr.is_empty());
}

#[test]
fn owed_state_goes_once_and_a_stale_confirmation_settles_nothing() {
    let (mut alice, _, bob, _, gid) = owed_invite();
    let first = alice.flush_group_nostr(true);
    let receipt = receipts(&first).into_iter().find(|r| matches!(r, NostrReceipt::State { .. })).cloned().unwrap();
    assert!(receipts(&alice.flush_group_nostr(true)).is_empty(), "in flight: not sent twice");
    let mut carol = router("carol");
    meet(&mut alice, &mut carol);
    alice.invite_to_group(&gid, &carol.local_peer_id()).unwrap();
    assert!(!changed(&alice.group_nostr_result(receipt, true, true)));
    assert!(alice.group_book().pending(&gid, &bob.my_fingerprint()).is_some(), "the newer roster is still owed");
}

#[test]
fn a_message_nobody_in_range_heard_is_offered_again_when_a_member_returns() {
    let (mut alice, _, bob, _, gid) = owed_invite();
    alice.peers.set_connected(&bob.local_peer_id(), false);
    alice.send_group_message(&gid, "later").unwrap();
    assert!(!alice.group_book().outbox().entries()[0].had_mesh_delivery);
    assert!(alice.flush_group_nostr(false).outbox.is_empty(), "nobody in range");
    alice.peers.set_connected(&bob.local_peer_id(), true);
    let out = alice.flush_group_nostr(false);
    assert_eq!(out.outbox.len(), 1);
    assert_eq!(out.outbox[0].type_id, MessageType::GroupMessage as u8);
    assert!(alice.group_book().outbox().entries()[0].had_mesh_delivery);
    assert!(alice.flush_group_nostr(false).outbox.is_empty(), "offered once");
}

#[test]
fn at_most_32_messages_wait_for_an_invite() {
    let (mut alice, alice_key, mut bob, _, gid) = owed_invite();
    favorite(&mut bob, &alice, alice_key);
    for i in 0..33 {
        alice.send_group_message(&gid, &format!("m{i}")).unwrap();
    }
    let out = alice.flush_group_nostr(true);
    let (messages, states): (Vec<_>, Vec<_>) =
        out.nostr.iter().partition(|s| s.packet.type_id == MessageType::GroupMessage as u8);
    for send in &messages {
        bob.ingest_group_nostr(alice_key, &send.packet);
        bob.ingest_group_nostr(alice_key, &send.packet);
    }
    let lines = opened(&bob.ingest_group_nostr(alice_key, &states[0].packet));
    assert_eq!(lines.len(), 32, "the oldest is dropped, and a repeat is held once");
    assert!(!lines.contains(&"alice: m0".to_string()));
}

fn envelope(group_id: GroupId, epoch: u32, body: usize) -> Vec<u8> {
    GroupMessageEnvelope { group_id, epoch, nonce: [0; 12], ciphertext: vec![7; body], silent_telemetry: false }
        .encode()
        .unwrap()
}

fn sealed_packet(group_id: GroupId, epoch: u32, body: usize) -> Packet {
    Packet::new(MessageType::GroupMessage as u8, [1; 8], envelope(group_id, epoch, body))
}

#[test]
fn a_message_without_a_body_is_dropped_before_opening() {
    let (mut alice, alice_key, mut bob, _, gid) = owed_invite();
    favorite(&mut bob, &alice, alice_key);
    joined_by_nostr(&mut bob, alice_key, &mut alice, &gid);
    let current = epoch(&bob, &gid).unwrap();
    let out = bob.ingest_group_nostr(alice_key, &sealed_packet(gid, current + 1, 10));
    assert!(out.nostr.is_empty() && bob.groups.receive.by_group.is_empty(), "not held, no key asked for");
}

#[test]
fn only_a_held_group_or_a_small_unknown_message_waits() {
    let (mut alice, alice_key, mut bob, _, gid) = owed_invite();
    favorite(&mut bob, &alice, alice_key);
    joined_by_nostr(&mut bob, alice_key, &mut alice, &gid);
    bob.ingest_group_nostr(alice_key, &sealed_packet([5; 16], 1, 65_535));
    assert!(bob.groups.receive.awaiting.is_empty(), "over 64 KiB");
    let floor = epoch(&bob, &gid).unwrap();
    bob.leave_group(&gid).unwrap();
    bob.ingest_group_nostr(alice_key, &sealed_packet(gid, floor, 32));
    assert!(bob.groups.receive.awaiting.is_empty(), "a group we left");
    bob.ingest_group_nostr(alice_key, &sealed_packet([5; 16], 1, 32));
    assert_eq!(bob.groups.receive.awaiting.len(), 1);
}

#[test]
fn a_message_waits_a_minute_for_its_invite() {
    let mut bob = router("bob");
    bob.ingest_group_nostr([2; 32], &sealed_packet([5; 16], 1, 32));
    let old = Instant::now().checked_sub(Duration::from_secs(61)).unwrap();
    bob.groups.receive.awaiting[0].1.received = old;
    bob.ingest_group_nostr([2; 32], &sealed_packet([6; 16], 1, 32));
    let groups: Vec<_> = bob.groups.receive.awaiting.iter().map(|(g, _)| *g).collect();
    assert_eq!(groups, [[6; 16]]);
}

#[test]
fn a_roster_key_names_an_admin_for_state_and_any_member_for_key_requests() {
    let (mut alice, alice_key, mut bob, bob_key, gid) = owed_invite();
    favorite(&mut bob, &alice, alice_key);
    joined_by_nostr(&mut bob, alice_key, &mut alice, &gid);
    bob.set_group_nostr_contacts(HashMap::new());
    alice.set_group_nostr_contacts(HashMap::new());
    // A member listed ahead of Alice wrongly carries her key.
    let mut group = bob.group_book().group(&gid).unwrap().clone();
    let key = *bob.group_book().key(&gid).unwrap();
    let mut impostor = group.members[1].clone();
    impostor.nostr_pubkey = Some(alice_key);
    group.members[1].nostr_pubkey = None;
    group.members.insert(0, impostor);
    group.members.remove(2);
    assert!(bob.groups.book.upsert(group.clone(), key));
    let from = StateFrom::Nostr(alice_key);
    assert_eq!(bob.state_sender(&from, Some(&group)), Some(alice.my_fingerprint()));
    // Alice knows Bob's key only from her roster.
    assert!(alice.groups.book.set_member_nostr(&bob.my_fingerprint(), bob_key));
    let held = alice.group_book().group(&gid).unwrap().clone();
    assert_eq!(alice.request_sender(&StateFrom::Nostr(bob_key), &held), Some(bob.my_fingerprint()));
}

#[test]
fn a_confirmation_for_an_older_epoch_settles_nothing() {
    let (mut alice, _, _, _, gid) = owed_invite();
    alice.send_group_message(&gid, "hi").unwrap();
    let out = alice.flush_group_nostr(true);
    let receipt = receipts(&out).into_iter().find(|r| matches!(r, NostrReceipt::Message { .. })).cloned().unwrap();
    let mut carol = router("carol");
    meet(&mut alice, &mut carol);
    alice.invite_to_group(&gid, &carol.local_peer_id()).unwrap();
    assert!(!changed(&alice.group_nostr_result(receipt, true, true)));
}
