use super::*;
use witchat_crypto::Identity;
use witchat_protocol::packet::now_millis;
use witchat_protocol::{MessageType, Packet};

fn line(from: &MeshRouter, text: &str) -> Packet {
    let mut packet = Packet::new(MessageType::Message as u8, from.identity.sender_id(), text.as_bytes().to_vec());
    packet.timestamp = now_millis();
    packet.ttl = 7;
    witchat_crypto::sign_packet(&mut packet, from.identity.signing_key());
    packet
}

fn held(router: &MeshRouter) -> usize {
    router.sync_stats().held_messages
}

#[test]
fn blocking_purges_their_carried_lines_once() {
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    let alice = MeshRouter::new(Identity::generate("alice"));
    let carol = MeshRouter::new(Identity::generate("carol"));
    bob.remember_public(&line(&alice, "a1"));
    bob.remember_public(&line(&alice, "a2"));
    bob.remember_public(&line(&carol, "c1"));
    let _ = bob.take_public_archive();

    assert!(bob.set_blocked([alice.local_fingerprint()]), "a new block purges");
    assert_eq!(held(&bob), 1, "only carol's line is left");
    assert!(bob.take_public_archive().is_some_and(|a| a.len() == 1), "the archive must be saved again");

    // iOS purges only at block time: what they send later is carried.
    bob.remember_public(&line(&alice, "a3"));
    assert!(!bob.set_blocked([alice.local_fingerprint()]), "an old block does not purge again");
    assert_eq!(held(&bob), 2);

    assert!(!bob.set_blocked([]), "unblocking purges nothing");
    assert!(bob.set_blocked([alice.local_fingerprint()]), "blocking again does");
    assert_eq!(held(&bob), 1);
}

#[test]
fn a_block_with_nothing_carried_or_a_short_fingerprint_purges_nothing() {
    let mut bob = MeshRouter::new(Identity::generate("bob"));
    let alice = MeshRouter::new(Identity::generate("alice"));
    bob.remember_public(&line(&alice, "a1"));
    let _ = bob.take_public_archive();
    let carol = MeshRouter::new(Identity::generate("carol"));
    assert!(!bob.set_blocked([carol.local_fingerprint()]));
    let short = alice.local_fingerprint()[..15].to_string();
    assert!(!bob.set_blocked([short]));
    assert_eq!(held(&bob), 1);
    assert!(bob.take_public_archive().is_none(), "nothing changed, nothing to save");
}

#[test]
fn the_sender_id_is_the_head_of_the_fingerprint() {
    let alice = MeshRouter::new(Identity::generate("alice"));
    assert_eq!(sender_id_of(&alice.local_fingerprint()), Some(alice.identity.sender_id()));
    assert_eq!(sender_id_of("abc"), None);
}
