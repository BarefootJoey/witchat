use super::*;

fn member(seed: u8) -> GroupMember {
    GroupMember {
        fingerprint: [seed; 32],
        signing_key: [seed + 100; 32],
        nickname: format!("m{seed}"),
        nostr_pubkey: None,
    }
}

fn group(id: u8, epoch: u32, members: &[u8]) -> Group {
    Group::new([id; 16], "crew".into(), epoch, members.iter().map(|s| member(*s)).collect(), [1; 32], vec![], false)
}

#[test]
fn upsert_refuses_malformed_groups_and_another_creator() {
    let mut book = GroupBook::default();
    assert!(!book.upsert(group(1, 1, &[2]), [0; 32]), "creator missing from the roster");
    let mut unnamed = group(1, 1, &[1]);
    unnamed.name = "  ".into();
    assert!(!book.upsert(unnamed, [0; 32]));
    assert!(!book.upsert(group(1, 1, &(1..=65).collect::<Vec<_>>()), [0; 32]), "over 64 members");
    assert!(book.upsert(group(1, 1, &[1, 2]), [5; 32]));
    let mut other = group(1, 2, &[1, 2]);
    other.members[0].signing_key = [9; 32];
    assert!(!book.upsert(other, [6; 32]), "same creator fingerprint, other key");
    assert_eq!(book.key(&[1; 16]), Some(&[5; 32]));
}

#[test]
fn the_store_holds_at_most_64_groups() {
    let mut book = GroupBook::default();
    for id in 0..64 {
        assert!(book.upsert(group(id, 1, &[1]), [0; 32]));
    }
    assert!(!book.upsert(group(200, 1, &[1]), [0; 32]));
    assert!(book.upsert(group(3, 2, &[1]), [1; 32]), "an update to a held group still fits");
}

#[test]
fn a_removal_floor_refuses_state_at_or_under_it() {
    let mut book = GroupBook::default();
    book.upsert(group(1, 3, &[1, 2]), [0; 32]);
    book.remove(&[1; 16], Some(5));
    assert!(book.group(&[1; 16]).is_none() && book.key(&[1; 16]).is_none());
    assert!(!book.upsert(group(1, 5, &[1, 2]), [0; 32]));
    assert!(book.upsert(group(1, 6, &[1, 2]), [0; 32]), "a later re-invite");
    assert!(!book.is_removed(&[1; 16], 1), "the floor goes once we are back");
    book.remove(&[1; 16], None);
    assert!(book.is_removed(&[1; 16], 6), "defaults to the epoch we held");
}

#[test]
fn removal_floors_only_rise_and_are_capped() {
    let mut book = GroupBook::default();
    book.remove(&[1; 16], Some(5));
    book.remove(&[1; 16], Some(3));
    assert!(book.is_removed(&[1; 16], 5), "a lower floor does not replace a higher one");
    let id = |i: usize| -> GroupId {
        let mut id = [0u8; 16];
        id[..8].copy_from_slice(&(i as u64).to_be_bytes());
        id
    };
    let mut big = GroupBook::default();
    for i in 0..=MAX_REMOVED {
        big.remove(&id(i), Some(1));
    }
    assert!(!big.is_removed(&id(0), 1), "the oldest floor went past the cap");
    assert!(big.is_removed(&id(1), 1) && big.is_removed(&id(MAX_REMOVED), 1));
}

#[test]
fn rotate_bumps_the_epoch_and_drops_admins_who_left() {
    let mut book = GroupBook::default();
    let mut g = group(1, 1, &[1, 2, 3]);
    g.admins = vec![[1; 32], [3; 32]];
    book.upsert(g, [0; 32]);
    let rotated = book.rotate(&[1; 16], vec![member(1), member(2)], [4; 32]).unwrap();
    assert_eq!((rotated.epoch, rotated.admins.clone()), (2, vec![[1; 32]]));
    assert_eq!(book.key(&[1; 16]), Some(&[4; 32]));
}

#[test]
fn rotate_refuses_to_wrap_the_epoch() {
    let mut book = GroupBook::default();
    book.upsert(group(1, u32::MAX, &[1, 2]), [0; 32]);
    assert!(book.rotate(&[1; 16], vec![member(1)], [4; 32]).is_none(), "0 would be stale to every member");
    let held = book.group(&[1; 16]).unwrap();
    assert_eq!((held.epoch, held.members.len()), (u32::MAX, 2), "nothing changed");
    assert_eq!(book.key(&[1; 16]), Some(&[0; 32]));
}

#[test]
fn an_owed_invite_stays_an_invite_and_leaves_with_the_member() {
    let mut book = GroupBook::default();
    book.upsert(group(1, 1, &[1, 2, 3]), [0; 32]);
    let gid = [1; 16];
    book.record_pending(&gid, &[9; 32], DeliveryKind::Invite, 1);
    assert!(book.pending(&gid, &[9; 32]).is_none(), "not a member");
    book.record_pending(&gid, &[2; 32], DeliveryKind::Invite, 2);
    book.record_pending(&gid, &[2; 32], DeliveryKind::KeyUpdate, 1);
    assert_eq!(book.pending(&gid, &[2; 32]), Some(PendingDelivery { kind: DeliveryKind::Invite, epoch: 2 }));
    book.record_pending(&gid, &[3; 32], DeliveryKind::KeyUpdate, 1);
    book.rotate(&gid, vec![member(1), member(3)], [1; 32]);
    assert!(book.pending(&gid, &[2; 32]).is_none(), "removed from the roster");
    assert_eq!(book.pending_for(&[3; 32]).len(), 1);
    book.clear_pending(&gid, &[3; 32]);
    assert!(book.pending_for(&[3; 32]).is_empty());
}

#[test]
fn the_stored_form_round_trips_without_its_keys() {
    let mut book = GroupBook::default();
    let mut g = group(1, 4, &[1, 2]);
    g.members[1].nostr_pubkey = Some([7; 32]);
    g.crew_mode = true;
    book.upsert(g, [3; 32]);
    book.upsert(group(2, 1, &[1]), [4; 32]);
    book.record_pending(&[1; 16], &[2; 32], DeliveryKind::KeyUpdate, 4);
    book.remove(&[8; 16], Some(2));
    let stored = book.to_stored();
    let json = serde_json::to_string(&stored).unwrap();
    assert!(!json.contains(&witchat_protocol::hexutil::encode(&[3u8; 32])), "keys are kept apart");
    let back: StoredGroups = serde_json::from_str(&json).unwrap();
    assert_eq!(GroupBook::from_stored(&back, &book.stored_keys()), book);
    let mut keys = book.stored_keys();
    keys.remove(&witchat_protocol::hexutil::encode(&[2u8; 16]));
    let partial = GroupBook::from_stored(&back, &keys);
    assert!(partial.group(&[2; 16]).is_none(), "a group without its key is dropped");
}

fn proven(book: &GroupBook, gid: u8, seed: u8) -> Option<[u8; 32]> {
    book.verified_nostr(&[gid; 16], &member(seed))
}

#[test]
fn a_proven_nostr_key_outranks_claims_and_cannot_be_shared() {
    let mut book = GroupBook::default();
    let mut g = group(1, 1, &[1, 2, 3]);
    g.members[2].nostr_pubkey = Some([0xAA; 32]);
    assert!(book.upsert(g, [0; 32]));
    assert!(book.record_verified_nostr(&[1; 16], &member(2), [0xAA; 32]));
    let members = &book.group(&[1; 16]).unwrap().members;
    assert_eq!(members[1].nostr_pubkey, Some([0xAA; 32]));
    assert_eq!(members[2].nostr_pubkey, None, "an unproven claim to a proven key is cleared");
    assert!(!book.record_verified_nostr(&[1; 16], &member(2), [0xAA; 32]), "nothing new");
    assert!(!book.record_verified_nostr(&[1; 16], &member(3), [0xAA; 32]), "proven by another member");
    let mut impostor = member(2);
    impostor.signing_key = [7; 32];
    assert!(!book.record_verified_nostr(&[1; 16], &impostor, [0xBB; 32]), "not the roster's signing key");
    assert_eq!(book.verified_nostr(&[1; 16], &impostor), None, "a proof is for one signing key");
    assert!(!book.record_verified_nostr(&[9; 16], &member(2), [0xBB; 32]), "no such group");
    assert_eq!(proven(&book, 1, 2), Some([0xAA; 32]));
}

#[test]
fn a_proven_key_survives_a_state_that_omits_it_until_the_signing_key_changes() {
    let mut book = GroupBook::default();
    assert!(book.upsert(group(1, 1, &[1, 2]), [0; 32]));
    assert!(book.record_verified_nostr(&[1; 16], &member(2), [0xAA; 32]));
    assert!(book.upsert(group(1, 2, &[1, 2]), [1; 32]));
    assert_eq!(book.group(&[1; 16]).unwrap().members[1].nostr_pubkey, Some([0xAA; 32]), "filled back in");
    let mut asserted = group(1, 3, &[1, 2]);
    asserted.members[1].nostr_pubkey = Some([0xCC; 32]);
    assert!(book.upsert(asserted, [2; 32]));
    assert_eq!(book.group(&[1; 16]).unwrap().members[1].nostr_pubkey, Some([0xCC; 32]), "a state's own claim is kept");
    assert_eq!(proven(&book, 1, 2), Some([0xAA; 32]), "and the proof with it");
    let mut rekeyed = group(1, 4, &[1, 2]);
    rekeyed.members[1].signing_key = [7; 32];
    assert!(book.upsert(rekeyed, [3; 32]));
    assert_eq!(book.group(&[1; 16]).unwrap().members[1].nostr_pubkey, None);
    assert!(book.verified.is_empty(), "a proof for an old signing key is dropped");
}

#[test]
fn a_proof_leaves_with_its_member_or_group() {
    let mut book = GroupBook::default();
    assert!(book.upsert(group(1, 1, &[1, 2, 3]), [0; 32]));
    assert!(book.record_verified_nostr(&[1; 16], &member(2), [0xAA; 32]));
    assert!(book.record_verified_nostr(&[1; 16], &member(3), [0xBB; 32]));
    assert!(book.upsert(group(1, 2, &[1, 3]), [1; 32]));
    assert_eq!((proven(&book, 1, 2), proven(&book, 1, 3)), (None, Some([0xBB; 32])));
    book.remove(&[1; 16], None);
    assert!(book.verified.is_empty());
}

#[test]
fn proofs_are_kept_with_the_book_and_checked_on_load() {
    let mut book = GroupBook::default();
    assert!(book.upsert(group(1, 1, &[1, 2, 3]), [0; 32]));
    assert!(book.record_verified_nostr(&[1; 16], &member(2), [0xAA; 32]));
    let mut stored = book.to_stored();
    let back = GroupBook::from_stored(&stored, &book.stored_keys());
    assert_eq!(back, book);
    let entry = stored.verified.get_mut(&hexutil::encode(&[1; 16])).unwrap();
    entry.insert(hexutil::encode(&[3; 32]), (hexutil::encode(&[9; 32]), hexutil::encode(&[0xBB; 32])));
    entry.insert(hexutil::encode(&[8; 32]), (hexutil::encode(&[108; 32]), hexutil::encode(&[0xCC; 32])));
    entry.insert("zz".into(), (hexutil::encode(&[9; 32]), hexutil::encode(&[0xDD; 32])));
    let loaded = GroupBook::from_stored(&stored, &book.stored_keys());
    assert_eq!(loaded, book, "wrong signing key, non-member and bad hex are all dropped");
}

#[test]
fn our_own_key_goes_into_every_roster_and_replaces_a_stale_proof() {
    let mut book = GroupBook::default();
    assert!(book.upsert(group(1, 1, &[1, 2]), [0; 32]));
    assert!(book.upsert(group(2, 1, &[1]), [0; 32]));
    assert!(book.record_verified_nostr(&[1; 16], &member(2), [0xAA; 32]));
    assert!(!book.set_member_nostr(&[2; 32], [0xAA; 32]), "already that key");
    assert_eq!(proven(&book, 1, 2), Some([0xAA; 32]));
    assert!(book.set_member_nostr(&[2; 32], [0xBB; 32]));
    assert_eq!(proven(&book, 1, 2), None, "the old proof is dropped");
    assert!(book.set_member_nostr(&[1; 32], [0xCC; 32]));
    assert!(book.groups().iter().all(|g| g.members[0].nostr_pubkey == Some([0xCC; 32])));
}

#[test]
fn the_outbox_is_kept_with_the_book_and_leaves_with_its_group() {
    use crate::group::outbox::OutboxEntry;
    use witchat_protocol::group::GroupMessageEnvelope;
    let mut book = GroupBook::default();
    assert!(book.upsert(group(1, 1, &[1, 2]), [0; 32]));
    let envelope = |gid: u8| {
        GroupMessageEnvelope {
            group_id: [gid; 16],
            epoch: 1,
            nonce: [0; 12],
            ciphertext: vec![1; 32],
            silent_telemetry: false,
        }
        .encode()
        .unwrap()
    };
    for gid in [1u8, 7] {
        let entry = OutboxEntry::new([gid; 16], "m".into(), envelope(gid), [[2; 32]].into(), false, 5).unwrap();
        book.outbox.enqueue(entry);
    }
    let back = GroupBook::from_stored(&book.to_stored(), &book.stored_keys());
    assert_eq!(back.outbox().entries().len(), 1, "an entry for a group we do not hold is dropped");
    assert_eq!(back.outbox().entries()[0].group_id, [1; 16]);
    book.remove(&[1; 16], None);
    assert!(book.outbox().entries().iter().all(|e| e.group_id != [1; 16]));
}

#[test]
fn a_roster_claim_to_a_key_its_holder_did_not_prove_is_cleared() {
    let mut book = GroupBook::default();
    assert!(book.upsert(group(1, 1, &[1, 2, 3]), [0; 32]));
    assert!(book.record_verified_nostr(&[1; 16], &member(3), [0xCC; 32]));
    let mut claimed = group(1, 2, &[1, 2, 3]);
    claimed.members[2].nostr_pubkey = Some([0xAA; 32]);
    assert!(book.upsert(claimed, [1; 32]));
    assert!(book.record_verified_nostr(&[1; 16], &member(2), [0xAA; 32]));
    let members = &book.group(&[1; 16]).unwrap().members;
    assert_eq!(members[2].nostr_pubkey, None, "member 3 proved another key, not this one");
}
