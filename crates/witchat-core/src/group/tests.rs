//! Groups between routers, as iOS `GroupKeyRotationAndLinkingTests` (mesh
//! parts): invites, rotation, removal, the apply rules and key sync.

use super::test_support::*;
use super::*;
use crate::events::MeshEvent;
use witchat_protocol::group::GroupMember;

#[test]
fn an_invited_member_joins_and_both_sides_read_each_other() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    link(&mut alice, &mut bob);
    let gid = create(&mut alice);
    assert_eq!(alice.group_book().group(&gid).map(|g| g.name.as_str()), Some("crew"), "name trimmed");
    let (events, _) = invite(&mut alice, &mut bob, &gid);
    assert_eq!(joined(&events), Some(("crew", "alice")));
    assert_eq!(epoch(&bob, &gid), Some(2), "every roster change rotates");
    assert_eq!(bob.group_book().key(&gid), alice.group_book().key(&gid));
    assert!(alice.group_book().pending(&gid, &bob.my_fingerprint()).is_none(), "delivered on a ready session");

    let (packet, line) = alice.send_group_message(&gid, "hi crew").unwrap();
    assert!(line.is_self && packet.signature.is_none(), "unsigned outside; signed inside");
    assert_eq!(opened(&bob.ingest_packet(packet)), ["alice: hi crew"]);
    let (reply, _) = bob.send_group_message(&gid, "hey").unwrap();
    assert_eq!(opened(&alice.ingest_packet(reply)), ["bob: hey"]);
}

#[test]
fn a_non_member_relays_a_group_message_it_cannot_read() {
    let (mut alice, mut carol) = (router("alice"), router("carol"));
    let gid = create(&mut alice);
    let (packet, _) = alice.send_group_message(&gid, "secret").unwrap();
    let ingest = carol.ingest_packet(packet);
    assert!(opened(&ingest).is_empty() && ingest.relay.is_some());
}

#[test]
fn an_invite_without_a_session_waits_for_the_handshake() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    meet(&mut alice, &mut bob);
    let gid = create(&mut alice);
    let out = alice.invite_to_group(&gid, &bob.local_peer_id()).unwrap();
    assert!(alice.group_book().pending(&gid, &bob.my_fingerprint()).is_some(), "owed until a session carries it");
    assert!(out.outbox.iter().all(|p| p.type_id == witchat_protocol::MessageType::NoiseHandshake as u8));
    let (_, bob_events) = pump(&mut alice, &mut bob, out.outbox);
    assert!(joined(&bob_events).is_some(), "replayed when the session came up");
    assert!(alice.group_book().pending(&gid, &bob.my_fingerprint()).is_none());
}

#[test]
fn removal_rotates_tells_the_removed_member_and_locks_them_out() {
    let (mut alice, mut bob, mut carol) = (router("alice"), router("bob"), router("carol"));
    link(&mut alice, &mut bob);
    link(&mut alice, &mut carol);
    let gid = create(&mut alice);
    invite(&mut alice, &mut bob, &gid);
    let (_, to_bob) = invite(&mut alice, &mut carol, &gid);
    pump(&mut alice, &mut bob, to_bob);
    assert_eq!(epoch(&bob, &gid), Some(3));
    let out = alice.remove_from_group(&gid, &carol.my_fingerprint()).unwrap();
    let (to_bob, to_carol) = split(out.outbox, &bob);
    pump(&mut alice, &mut bob, to_bob);
    let (_, carol_events) = pump(&mut alice, &mut carol, to_carol);
    assert!(carol_events.iter().any(|e| matches!(e, MeshEvent::GroupRemoved { name, .. } if name == "crew")));
    assert!(carol.group_book().group(&gid).is_none() && carol.group_book().is_removed(&gid, 4));
    assert_eq!(epoch(&bob, &gid), Some(4));
    let (packet, _) = alice.send_group_message(&gid, "after carol").unwrap();
    assert!(opened(&carol.ingest_packet(packet.clone())).is_empty());
    assert_eq!(opened(&bob.ingest_packet(packet)), ["alice: after carol"]);
}

#[test]
fn only_admins_invite_or_remove_and_the_creator_stays() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    link(&mut alice, &mut bob);
    let gid = create(&mut alice);
    invite(&mut alice, &mut bob, &gid);
    assert_eq!(bob.invite_to_group(&gid, &alice.local_peer_id()).err(), Some(GroupError::NotAdmin));
    assert_eq!(bob.remove_from_group(&gid, &alice.my_fingerprint()).err(), Some(GroupError::NotAdmin));
    assert_eq!(alice.remove_from_group(&gid, &alice.my_fingerprint()).err(), Some(GroupError::CannotRemoveCreator));
    assert_eq!(alice.invite_to_group(&gid, &bob.local_peer_id()).err(), Some(GroupError::AlreadyMember));
    assert_eq!(alice.create_group(" ").err(), Some(GroupError::InvalidName));
    assert_eq!(alice.create_group(&"x".repeat(41)).err(), Some(GroupError::InvalidName));
}

#[test]
fn state_from_a_member_who_is_not_an_admin_is_refused() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    link(&mut alice, &mut bob);
    let gid = create(&mut alice);
    invite(&mut alice, &mut bob, &gid);
    let group = bob.group_book().group(&gid).unwrap().clone();
    let mut grabbed = group.clone();
    grabbed.epoch += 5;
    let state = grabbed.to_state([9; 32], bob.my_fingerprint());
    let packet = forged_state(&mut bob, &alice, state, false);
    alice.ingest_packet(packet);
    assert_eq!(epoch(&alice, &gid), Some(2), "bob signed as himself but is no admin");
}

#[test]
fn a_self_signed_takeover_of_a_known_group_is_refused() {
    let (mut alice, mut bob, mut mallory) = (router("alice"), router("bob"), router("mallory"));
    link(&mut alice, &mut bob);
    link(&mut mallory, &mut bob);
    let gid = create(&mut alice);
    invite(&mut alice, &mut bob, &gid);
    let me = |r: &MeshRouter| GroupMember {
        fingerprint: r.my_fingerprint(),
        signing_key: r.identity.signing_public(),
        nickname: r.identity.nickname.clone(),
        nostr_pubkey: None,
    };
    let takeover =
        Group::new(gid, "mine".into(), 9, vec![me(&mallory), me(&bob)], mallory.my_fingerprint(), vec![], false);
    let state = takeover.to_state([7; 32], mallory.my_fingerprint());
    let packet = forged_state(&mut mallory, &bob, state, true);
    bob.ingest_packet(packet);
    assert_eq!(bob.group_book().group(&gid).map(|g| (g.name.as_str(), g.epoch)), Some(("crew", 2)));
}

#[test]
fn an_older_epoch_never_replaces_a_newer_one() {
    let (mut alice, mut bob, mut carol) = (router("alice"), router("bob"), router("carol"));
    link(&mut alice, &mut bob);
    link(&mut alice, &mut carol);
    let gid = create(&mut alice);
    invite(&mut alice, &mut bob, &gid);
    let old = alice.group_book().group(&gid).unwrap().clone();
    let old_key = *alice.group_book().key(&gid).unwrap();
    let (_, to_bob) = invite(&mut alice, &mut carol, &gid);
    pump(&mut alice, &mut bob, to_bob);
    assert_eq!(epoch(&bob, &gid), Some(3));
    let stale = forged_state(&mut alice, &bob, old.to_state(old_key, old.creator), false);
    bob.ingest_packet(stale);
    assert_eq!(epoch(&bob, &gid), Some(3));
    assert_ne!(bob.group_book().key(&gid), Some(&old_key));
}

#[test]
fn concurrent_rotations_at_one_epoch_converge_on_the_smaller_key() {
    for low_first in [true, false] {
        let (mut alice, mut bob) = (router("alice"), router("bob"));
        link(&mut alice, &mut bob);
        let gid = create(&mut alice);
        invite(&mut alice, &mut bob, &gid);
        let mut next = alice.group_book().group(&gid).unwrap().clone();
        next.epoch += 1;
        let (low, high) = ([1u8; 32], [2u8; 32]);
        let order = if low_first { [low, high] } else { [high, low] };
        for key in order {
            let packet = forged_state(&mut alice, &bob, next.to_state(key, next.creator), false);
            bob.ingest_packet(packet);
        }
        assert_eq!(bob.group_book().key(&gid), Some(&low), "low first: {low_first}");
    }
}

#[test]
fn a_message_for_a_newer_epoch_waits_for_the_key_and_asks_an_admin() {
    let (mut alice, mut bob, mut carol) = (router("alice"), router("bob"), router("carol"));
    link(&mut alice, &mut bob);
    link(&mut alice, &mut carol);
    let gid = create(&mut alice);
    invite(&mut alice, &mut bob, &gid);
    // Carol joins; Bob misses the key update.
    let (_, missed) = invite(&mut alice, &mut carol, &gid);
    assert_eq!(missed.len(), 1);
    let (packet, _) = carol.send_group_message(&gid, "from epoch 3").unwrap();
    let held = bob.ingest_packet(packet);
    assert!(opened(&held).is_empty());
    assert!(!held.outbox.is_empty(), "a key-sync request to alice");
    // Alice answers the request with the state; the held message opens.
    let (bob_events, _) = pump(&mut bob, &mut alice, held.outbox);
    assert_eq!(epoch(&bob, &gid), Some(3));
    let lines: Vec<_> = bob_events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::GroupMessage { line, .. } => Some(line.content.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(lines, ["from epoch 3"]);
}

#[test]
fn blocked_members_left_groups_and_our_own_echo_stay_silent() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    link(&mut alice, &mut bob);
    let gid = create(&mut alice);
    invite(&mut alice, &mut bob, &gid);
    let (packet, _) = alice.send_group_message(&gid, "one").unwrap();
    assert!(opened(&alice.ingest_packet(packet.clone())).is_empty(), "our own");
    bob.set_blocked([witchat_protocol::hexutil::encode(&alice.my_fingerprint())]);
    assert!(opened(&bob.ingest_packet(packet)).is_empty(), "blocked");
    bob.set_blocked([]);
    bob.leave_group(&gid).unwrap();
    let (packet, _) = alice.send_group_message(&gid, "two").unwrap();
    assert!(opened(&bob.ingest_packet(packet)).is_empty(), "left");
    assert!(bob.group_book().is_removed(&gid, 2), "a stale invite cannot bring it back");
}

#[test]
fn key_possession_is_not_authorship() {
    let (mut alice, mut bob, mallory) = (router("alice"), router("bob"), router("mallory"));
    link(&mut alice, &mut bob);
    let gid = create(&mut alice);
    invite(&mut alice, &mut bob, &gid);
    let key = *alice.group_book().key(&gid).unwrap();
    let msg = witchat_crypto::group::Outgoing {
        content: "fake",
        message_id: "M",
        nickname: "alice",
        timestamp_ms: now_millis(),
        nostr_binding: None,
    };
    let sealed = witchat_crypto::group::seal_message(&msg, mallory.identity.signing_key(), &gid, 2, &key).unwrap();
    let mut packet =
        Packet::new(witchat_protocol::MessageType::GroupMessage as u8, mallory.identity.sender_id(), sealed);
    packet.ttl = 3;
    assert!(opened(&bob.ingest_packet(packet)).is_empty());
}

#[test]
fn without_a_keystore_groups_stay_off() {
    let (mut alice, mut bob) = (router("alice"), MeshRouter::new(witchat_crypto::Identity::generate("bob")));
    assert!(!bob.groups_enabled());
    assert_eq!(bob.create_group("crew").err(), Some(GroupError::Unavailable));
    let groups = witchat_protocol::PeerCapabilities::GROUPS;
    assert!(!bob.local_capabilities().contains(groups), "no bit 3 without a keystore");
    assert!(alice.local_capabilities().contains(groups), "bit 3 once groups are on");

    link(&mut alice, &mut bob);
    let gid = create(&mut alice);
    let (events, _) = invite(&mut alice, &mut bob, &gid);
    assert!(joined(&events).is_none() && bob.group_book().groups().is_empty(), "an invite is ignored");
    bob.enable_groups(GroupBook::default());
    assert!(bob.create_group("crew").is_ok());
}
