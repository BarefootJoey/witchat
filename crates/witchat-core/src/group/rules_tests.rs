//! Each apply, receive and delivery rule on its own, including the ones a
//! second check normally backs up (they only show with a co-admin).

use super::receive::Buffered;
use super::test_support::*;
use super::*;
use std::time::Duration;
use witchat_crypto::group::{sign_key_sync, sign_state};
use witchat_crypto::Identity;
use witchat_protocol::group::{GroupMember, GroupStatePayload, KEY_LEN};
use witchat_protocol::{hexutil, NoisePayloadType};

/// Signed with `key`, sent over `via`'s session to `to`.
fn send_signed(
    state: GroupStatePayload,
    key: &ed25519_dalek::SigningKey,
    via: &mut MeshRouter,
    to: &MeshRouter,
) -> Packet {
    let bytes = sign_state(state, key).unwrap().encode().unwrap();
    via.encrypt_typed(&to.local_peer_id(), NoisePayloadType::GroupKeyUpdate, &bytes).unwrap()
}

#[test]
fn a_state_must_come_from_its_signer() {
    let mut c = co_admin_crew();
    let state = next_state(&c, &c.alice);
    let alice_key = c.alice.identity.signing_key().clone();
    let packet = send_signed(state, &alice_key, &mut c.bob, &c.carol);
    c.carol.ingest_packet(packet);
    assert_eq!(epoch(&c.carol, &c.gid), Some(4), "Alice's signature, forwarded by co-admin Bob");
}

#[test]
fn a_tampered_signature_is_refused() {
    let mut c = crew();
    let mut signed = sign_state(next_state(&c, &c.alice), c.alice.identity.signing_key()).unwrap();
    signed.signature[0] ^= 1;
    signed.signature_v3 = signed.signature_v3.map(|mut s| {
        s[0] ^= 1;
        s
    });
    let bytes = signed.encode().unwrap();
    let packet = c.alice.encrypt_typed(&c.carol.local_peer_id(), NoisePayloadType::GroupKeyUpdate, &bytes).unwrap();
    c.carol.ingest_packet(packet);
    assert_eq!(epoch(&c.carol, &c.gid), Some(3));
}

#[test]
fn state_from_a_blocked_admin_or_with_a_bad_name_is_refused() {
    let mut c = crew();
    c.carol.set_blocked([hexutil::encode(&c.alice.my_fingerprint())]);
    let state = next_state(&c, &c.alice);
    let packet = forged_state(&mut c.alice, &c.carol, state, false);
    c.carol.ingest_packet(packet);
    assert_eq!(epoch(&c.carol, &c.gid), Some(3), "blocked");
    c.carol.set_blocked([]);
    let mut long = next_state(&c, &c.alice);
    long.name = "x".repeat(41);
    let packet = forged_state(&mut c.alice, &c.carol, long, false);
    c.carol.ingest_packet(packet);
    assert_eq!(epoch(&c.carol, &c.gid), Some(3), "41 characters");
    let mut padded = next_state(&c, &c.alice);
    padded.name = "  renamed  ".into();
    let packet = forged_state(&mut c.alice, &c.carol, padded, false);
    c.carol.ingest_packet(packet);
    assert_eq!(c.carol.group_book().group(&c.gid).map(|g| g.name.as_str()), Some("renamed"));
}

#[test]
fn a_co_admin_signs_with_the_key_the_roster_pinned() {
    let mut c = co_admin_crew();
    let other = Identity::generate("bob-again");
    let mut state = next_state(&c, &c.bob);
    let bob_fp = c.bob.my_fingerprint();
    if let Some(bob) = state.members.iter_mut().find(|m| m.fingerprint == bob_fp) {
        bob.signing_key = other.signing_public();
    }
    let packet = send_signed(state, other.signing_key(), &mut c.bob, &c.carol);
    c.carol.ingest_packet(packet);
    assert_eq!(epoch(&c.carol, &c.gid), Some(4));
}

#[test]
fn a_co_admin_cannot_make_itself_creator() {
    let mut c = co_admin_crew();
    let g = c.alice.group_book().group(&c.gid).unwrap().clone();
    let members = vec![member_of(&c.bob), member_of(&c.alice), member_of(&c.carol)];
    let claim = Group::new(c.gid, g.name, g.epoch + 1, members, c.bob.my_fingerprint(), g.admins, false);
    let bob_key = c.bob.identity.signing_key().clone();
    let packet = send_signed(claim.to_state([66; KEY_LEN], c.bob.my_fingerprint()), &bob_key, &mut c.bob, &c.carol);
    c.carol.ingest_packet(packet);
    assert_eq!(c.carol.group_book().group(&c.gid).map(|g| g.creator), Some(c.alice.my_fingerprint()));
}

#[test]
fn a_member_owing_nothing_stops_owing_after_any_state() {
    let mut c = crew();
    let carol_fp = c.carol.my_fingerprint();
    c.bob.groups.book.record_pending(&c.gid, &carol_fp, DeliveryKind::KeyUpdate, 3);
    let state = next_state(&c, &c.alice);
    let packet = forged_state(&mut c.alice, &c.bob, state, false);
    c.bob.ingest_packet(packet);
    assert!(c.bob.group_book().pending(&c.gid, &carol_fp).is_none(), "only admins owe deliveries");
}

fn key_sync(
    from: &mut MeshRouter,
    to: &MeshRouter,
    gid: GroupId,
    current: u32,
    requester: Fingerprint,
    key: &ed25519_dalek::SigningKey,
) -> Packet {
    let request = sign_key_sync(gid, current, current + 1, requester, now_millis(), key);
    from.encrypt_typed(&to.local_peer_id(), NoisePayloadType::GroupKeyUpdate, &request.encode()).unwrap()
}

#[test]
fn an_admin_answers_only_a_genuine_key_sync_request() {
    let mut c = crew();
    let (bob_fp, carol_fp) = (c.bob.my_fingerprint(), c.carol.my_fingerprint());
    let bob_key = c.bob.identity.signing_key().clone();
    let carol_key = c.carol.identity.signing_key().clone();
    let cases = [
        (key_sync(&mut c.bob, &c.alice, c.gid, 3, carol_fp, &bob_key), "names another requester"),
        (key_sync(&mut c.bob, &c.alice, c.gid, 3, bob_fp, &carol_key), "signed by another key"),
        (key_sync(&mut c.bob, &c.alice, c.gid, 9, bob_fp, &bob_key), "claims a newer epoch than ours"),
    ];
    for (packet, why) in cases {
        assert!(c.alice.ingest_packet(packet).outbox.is_empty(), "{why}");
    }
    let genuine = key_sync(&mut c.bob, &c.alice, c.gid, 3, bob_fp, &bob_key);
    assert_eq!(c.alice.ingest_packet(genuine).outbox.len(), 1, "the current state, back to Bob");
    let to_member = key_sync(&mut c.carol, &c.bob, c.gid, 3, carol_fp, &carol_key);
    assert!(c.bob.ingest_packet(to_member).outbox.is_empty(), "Bob is no admin");
}

#[test]
fn an_old_epoch_message_is_dropped_without_asking_for_keys() {
    let mut c = crew();
    let old_key = [1; KEY_LEN];
    let ingest = c.bob.ingest_packet(sealed_packet(&c.alice, &c.gid, 2, &old_key, now_millis()));
    assert!(ingest.events.is_empty() && ingest.outbox.is_empty());
    assert_eq!(held_count(&c.bob, &c.gid), 0);
}

#[test]
fn a_future_dated_message_is_shown_at_our_time() {
    let mut c = crew();
    let key = *c.alice.group_book().key(&c.gid).unwrap();
    let ahead = now_millis() + 3_600_000;
    let ingest = c.bob.ingest_packet(sealed_packet(&c.alice, &c.gid, 3, &key, ahead));
    let line = ingest.events.iter().find_map(|e| match e {
        crate::events::MeshEvent::GroupMessage { line, .. } => Some(line.clone()),
        _ => None,
    });
    assert!(line.is_some_and(|l| l.timestamp_ms <= now_millis()));
}

#[test]
fn the_buffer_skips_repeats_oversized_payloads_and_expired_entries() {
    let mut c = crew();
    let packet = sealed_packet(&c.alice, &c.gid, 4, &[2; KEY_LEN], now_millis());
    c.bob.open_group_message(&packet.payload, packet.timestamp, &mut Ingest::default());
    c.bob.open_group_message(&packet.payload, packet.timestamp, &mut Ingest::default());
    assert_eq!(held_count(&c.bob, &c.gid), 1, "the same payload once");
    let huge = GroupMessageEnvelope {
        group_id: c.gid,
        epoch: 4,
        nonce: [0; 12],
        ciphertext: vec![1; 65_530],
        silent_telemetry: false,
    }
    .encode()
    .unwrap();
    assert!(huge.len() > receive::BUFFER_MAX_PAYLOAD);
    c.bob.open_group_message(&huge, now_millis(), &mut Ingest::default());
    assert_eq!(held_count(&c.bob, &c.gid), 1, "over 64 KiB is not held");
    if let Some(queue) = c.bob.groups.receive.by_group.get_mut(&c.gid) {
        for entry in queue {
            entry.received -= Duration::from_secs(61);
        }
    }
    assert!(c.bob.awaiting_keys().is_empty(), "held 60 s at most");
}

#[test]
fn draining_drops_older_epochs_and_never_holds_a_message_twice() {
    let mut c = crew();
    let garbage = GroupMessageEnvelope {
        group_id: c.gid,
        epoch: 4,
        nonce: [0; 12],
        ciphertext: vec![3; 40],
        silent_telemetry: false,
    }
    .encode()
    .unwrap();
    let mut ingest = Ingest::default();
    c.bob.open_group_message(&garbage, now_millis(), &mut ingest);
    let old = Buffered { payload: vec![9], timestamp_ms: 0, received: std::time::Instant::now(), epoch: 1 };
    c.bob.groups.receive.by_group.entry(c.gid).or_default().push(old);
    let state = next_state(&c, &c.alice);
    let packet = forged_state(&mut c.alice, &c.bob, state, false);
    c.bob.ingest_packet(packet);
    assert_eq!(epoch(&c.bob, &c.gid), Some(4));
    assert_eq!(held_count(&c.bob, &c.gid), 0, "epoch 1 dropped; the unreadable epoch-4 copy not held again");
}

#[test]
fn leaving_forgets_held_messages() {
    let mut c = crew();
    let packet = sealed_packet(&c.alice, &c.gid, 4, &[2; KEY_LEN], now_millis());
    c.bob.open_group_message(&packet.payload, packet.timestamp, &mut Ingest::default());
    c.bob.leave_group(&c.gid).unwrap();
    assert_eq!(held_count(&c.bob, &c.gid), 0);
}

#[test]
fn an_invitee_gets_one_invite_and_no_key_update() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    link(&mut alice, &mut bob);
    let gid = create(&mut alice);
    let out = alice.invite_to_group(&gid, &bob.local_peer_id()).unwrap();
    assert_eq!(split(out.outbox, &bob).0.len(), 1);
}

#[test]
fn key_requests_go_to_unblocked_admins_at_most_every_ten_seconds() {
    let mut c = crew();
    let first = sealed_packet(&c.carol, &c.gid, 4, &[2; KEY_LEN], now_millis());
    let second = sealed_packet(&c.carol, &c.gid, 4, &[2; KEY_LEN], now_millis() + 1);
    assert_eq!(c.bob.ingest_packet(first).outbox.len(), 1, "one request, to Alice");
    assert!(c.bob.ingest_packet(second).outbox.is_empty(), "inside the cooldown");
    let mut d = crew();
    d.bob.set_blocked([hexutil::encode(&d.alice.my_fingerprint())]);
    let packet = sealed_packet(&d.carol, &d.gid, 4, &[2; KEY_LEN], now_millis());
    assert!(d.bob.ingest_packet(packet).outbox.is_empty(), "never ask a blocked admin");
}

#[test]
fn a_new_session_asks_only_an_admin_for_held_keys() {
    let (mut alice, mut bob, mut carol) = (router("alice"), router("bob"), router("carol"));
    link(&mut alice, &mut bob);
    let gid = create(&mut alice);
    invite(&mut alice, &mut bob, &gid);
    let packet = sealed_packet(&alice, &gid, 9, &[2; KEY_LEN], now_millis());
    bob.open_group_message(&packet.payload, packet.timestamp, &mut Ingest::default());
    link(&mut bob, &mut carol);
    assert!(!bob.groups.last_key_sync.keys().any(|(_, fp)| *fp == carol.my_fingerprint()), "Carol is no admin");
    bob.groups.last_key_sync.clear();
    let hs = bob.ensure_session(&alice.local_peer_id());
    assert!(hs.is_none(), "the session with Alice is still up");
    let mut out = Ingest::default();
    bob.replay_group_deliveries(&alice.local_peer_id(), &mut out);
    assert_eq!(out.outbox.len(), 1, "Alice is the admin: asked at once, past the cooldown");
}

#[test]
fn group_limits_on_invites_and_messages() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    link(&mut alice, &mut bob);
    let gid = create(&mut alice);
    let mut full = alice.group_book().group(&gid).unwrap().clone();
    full.members.extend((1..64u8).map(|i| GroupMember {
        fingerprint: [i; 32],
        signing_key: [i; 32],
        nickname: format!("m{i}"),
        nostr_pubkey: None,
    }));
    assert!(alice.groups.book.upsert(full, [1; KEY_LEN]));
    assert_eq!(alice.invite_to_group(&gid, &bob.local_peer_id()).err(), Some(GroupError::Full));
    assert_eq!(
        alice.send_group_message(&gid, &"x".repeat(commands::MAX_CONTENT_CHARS + 1)).err(),
        Some(GroupError::TooLong)
    );
    alice.send_group_message(&gid, "kept").unwrap();
    assert_eq!(alice.sync_stats().held_group_messages, 1, "our own message is served by sync too");
}

#[test]
fn only_a_peer_in_range_can_be_invited() {
    let (mut alice, ghost) = (router("alice"), router("ghost"));
    let mut replay = ghost.build_announce().unwrap();
    replay.ttl = 0;
    replay.is_rsr = true;
    alice.ingest_packet(replay);
    let gid = create(&mut alice);
    assert_eq!(alice.invite_to_group(&gid, &ghost.local_peer_id()).err(), Some(GroupError::PeerUnavailable));
}

#[test]
fn names_count_bytes_untrimmed_and_admins_are_unique() {
    assert!(model::name_is_valid(&"😀".repeat(40)));
    assert!(!model::name_is_valid(&format!(" {}", "😀".repeat(40))), "161 bytes untrimmed");
    let g = Group::new([0; 16], "n".into(), 1, vec![], [1; 32], vec![[1; 32], [2; 32], [1; 32]], false);
    assert_eq!(g.admins, vec![[1; 32], [2; 32]]);
}

#[test]
fn our_own_message_replayed_under_another_id_is_not_shown() {
    let mut c = crew();
    let (mut packet, _) = c.alice.send_group_message(&c.gid, "mine").unwrap();
    packet.sender_id = c.bob.identity.sender_id();
    assert!(c.alice.ingest_packet(packet).events.is_empty());
}

#[test]
fn a_creator_claim_that_drops_us_does_not_remove_the_group() {
    let mut c = co_admin_crew();
    let g = c.alice.group_book().group(&c.gid).unwrap().clone();
    let members = vec![member_of(&c.bob), member_of(&c.alice)];
    let claim = Group::new(c.gid, g.name, g.epoch + 1, members, c.bob.my_fingerprint(), g.admins, false);
    let bob_key = c.bob.identity.signing_key().clone();
    let packet = send_signed(claim.to_state([66; KEY_LEN], c.bob.my_fingerprint()), &bob_key, &mut c.bob, &c.carol);
    c.carol.ingest_packet(packet);
    assert_eq!(epoch(&c.carol, &c.gid), Some(4), "the creator pin runs before the removal branch");
}

#[test]
fn a_message_claiming_a_newer_epoch_is_held_even_if_our_key_opens_it() {
    let mut c = crew();
    let key = *c.alice.group_book().key(&c.gid).unwrap();
    let ingest = c.bob.ingest_packet(sealed_packet(&c.alice, &c.gid, 4, &key, now_millis()));
    assert!(ingest.events.is_empty());
    assert_eq!(held_count(&c.bob, &c.gid), 1);
}

#[test]
fn a_member_who_is_no_admin_replays_nothing() {
    let mut c = crew();
    let carol_fp = c.carol.my_fingerprint();
    c.bob.groups.book.record_pending(&c.gid, &carol_fp, DeliveryKind::Invite, 3);
    let mut out = Ingest::default();
    c.bob.replay_group_deliveries(&c.carol.local_peer_id(), &mut out);
    assert!(out.outbox.is_empty());
}

#[test]
fn a_badly_named_state_that_drops_us_does_not_remove_the_group() {
    let mut c = crew();
    let mut state = next_state(&c, &c.alice);
    let carol_fp = c.carol.my_fingerprint();
    state.members.retain(|m| m.fingerprint != carol_fp);
    state.name = "x".repeat(41);
    let packet = forged_state(&mut c.alice, &c.carol, state, false);
    c.carol.ingest_packet(packet);
    assert_eq!(epoch(&c.carol, &c.gid), Some(3), "the name is checked before the removal branch");
}

/// Scan finding F7, still open upstream at v2.2.5: the first invite seen for
/// a group id pins its creator, so a peer who read the id off the mesh can
/// squat it and the real creator's invite is refused. Ignored until upstream
/// picks a fix (see the roadmap item); run with `--ignored` to see it fail.
#[test]
#[ignore = "F7: group-id squatting, waiting on the upstream fix"]
fn a_squatted_group_id_does_not_shut_out_the_real_invite() {
    let (mut alice, mut dana, mut mallory) = (router("alice"), router("dana"), router("mallory"));
    link(&mut alice, &mut dana);
    link(&mut mallory, &mut dana);
    let gid = create(&mut alice);
    let members = vec![member_of(&mallory), member_of(&dana)];
    let fake = Group::new(gid, "crew".into(), 1, members, mallory.my_fingerprint(), vec![], false);
    let state = fake.to_state([66; KEY_LEN], mallory.my_fingerprint());
    let packet = forged_state(&mut mallory, &dana, state, true);
    dana.ingest_packet(packet);
    assert_eq!(dana.group_book().group(&gid).map(|g| g.creator), Some(mallory.my_fingerprint()), "the squat lands");
    invite(&mut alice, &mut dana, &gid);
    assert_eq!(dana.group_book().group(&gid).map(|g| g.creator), Some(alice.my_fingerprint()));
}
