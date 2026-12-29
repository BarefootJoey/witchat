//! Our Nostr binding in rosters and messages, and members learning it.

use super::test_support::*;
use super::*;
use crate::events::MeshEvent;
use secp256k1::{Keypair, Secp256k1};
use witchat_crypto::group_nostr::schnorr_digest;
use witchat_protocol::group::GroupMember;

pub(crate) fn nostr_key(seed: u8) -> (Keypair, [u8; 32]) {
    let pair = Keypair::from_seckey_slice(&Secp256k1::new(), &[seed; 32]).unwrap();
    let pubkey = pair.x_only_public_key().0.serialize();
    (pair, pubkey)
}

/// The Nostr key `seed` signs for `r`'s signing key, as the app does.
pub(crate) fn signature(r: &MeshRouter, pair: &Keypair, pubkey: &[u8; 32]) -> [u8; 64] {
    let digest = schnorr_digest(&r.identity.signing_public(), pubkey);
    Secp256k1::new().sign_schnorr_no_aux_rand(&digest, pair).to_byte_array()
}

pub(crate) fn bind(r: &mut MeshRouter, seed: u8) -> ([u8; 32], Ingest) {
    let (pair, pubkey) = nostr_key(seed);
    let sig = signature(r, &pair, &pubkey);
    (pubkey, r.set_group_nostr(pubkey, sig).unwrap())
}

pub(crate) fn changed(ingest: &Ingest) -> bool {
    ingest.events.iter().any(|e| matches!(e, MeshEvent::Groups(_)))
}

fn my_entry(r: &MeshRouter, gid: &GroupId) -> GroupMember {
    r.group_book().group(gid).unwrap().member(&r.my_fingerprint()).unwrap().clone()
}

#[test]
fn a_binding_the_nostr_key_did_not_sign_is_refused() {
    let mut alice = router("alice");
    let (_, claimed) = nostr_key(3);
    let (other, _) = nostr_key(4);
    let sig = signature(&alice, &other, &claimed);
    assert_eq!(alice.set_group_nostr(claimed, sig).err(), Some(GroupError::Failed));
    assert!(alice.group_nostr().is_none());
}

#[test]
fn our_nostr_key_goes_into_held_and_new_rosters() {
    let mut alice = router("alice");
    let before = create(&mut alice);
    assert_eq!(my_entry(&alice, &before).nostr_pubkey, None);
    let (pubkey, out) = bind(&mut alice, 3);
    assert!(changed(&out), "the book is saved again");
    assert_eq!(my_entry(&alice, &before).nostr_pubkey, Some(pubkey));
    let after = create(&mut alice);
    assert_eq!(my_entry(&alice, &after).nostr_pubkey, Some(pubkey));
    assert!(!changed(&bind(&mut alice, 3).1), "the same key again changes nothing");
}

#[test]
fn members_learn_a_nostr_key_proven_in_a_message() {
    let (mut alice, mut bob) = (router("alice"), router("bob"));
    link(&mut alice, &mut bob);
    let gid = create(&mut alice);
    invite(&mut alice, &mut bob, &gid);
    let alice_fp = alice.my_fingerprint();
    let alice_entry = |bob: &MeshRouter| bob.group_book().group(&gid).unwrap().member(&alice_fp).cloned();

    let (unbound, _) = alice.send_group_message(&gid, "before").unwrap();
    let ingest = bob.ingest_packet(unbound);
    assert_eq!(opened(&ingest), ["alice: before"]);
    assert!(!changed(&ingest));
    assert_eq!(alice_entry(&bob).unwrap().nostr_pubkey, None);

    let (pubkey, _) = bind(&mut alice, 3);
    let (bound, _) = alice.send_group_message(&gid, "after").unwrap();
    let ingest = bob.ingest_packet(bound);
    assert_eq!(opened(&ingest), ["alice: after"]);
    assert!(changed(&ingest), "the learned key is saved");
    let entry = alice_entry(&bob).unwrap();
    assert_eq!(entry.nostr_pubkey, Some(pubkey));
    assert_eq!(bob.group_book().verified_nostr(&gid, &entry), Some(pubkey));

    let (again, _) = alice.send_group_message(&gid, "again").unwrap();
    assert!(!changed(&bob.ingest_packet(again)), "nothing new to save");
}
