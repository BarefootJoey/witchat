//! Routers in range, sessions, and group plumbing for the group tests.

use super::*;
use crate::events::MeshEvent;
use witchat_crypto::group::{seal_message, Outgoing};
use witchat_crypto::Identity;
use witchat_protocol::group::GroupStatePayload;
use witchat_protocol::group::{GroupMember, KEY_LEN};
use witchat_protocol::{MessageType, NoisePayloadType};

/// A router with groups on, as the app makes one with an OS keystore.
pub(crate) fn router(name: &str) -> MeshRouter {
    let mut router = MeshRouter::new(Identity::generate(name));
    router.enable_groups(GroupBook::default());
    router
}

/// Deliver packets back and forth until both outboxes drain.
pub(crate) fn pump(a: &mut MeshRouter, b: &mut MeshRouter, first: Vec<Packet>) -> (Vec<MeshEvent>, Vec<MeshEvent>) {
    let (mut a_events, mut b_events) = (Vec::new(), Vec::new());
    let (mut to_b, mut to_a) = (first, Vec::new());
    for _ in 0..10 {
        for pkt in std::mem::take(&mut to_b) {
            let ing = b.ingest_packet(pkt);
            b_events.extend(ing.events);
            to_a.extend(ing.outbox);
        }
        for pkt in std::mem::take(&mut to_a) {
            let ing = a.ingest_packet(pkt);
            a_events.extend(ing.events);
            to_b.extend(ing.outbox);
        }
        if to_b.is_empty() {
            break;
        }
    }
    (a_events, b_events)
}

/// In range of each other: direct announces both ways.
pub(crate) fn meet(a: &mut MeshRouter, b: &mut MeshRouter) {
    a.ingest_packet(b.build_announce().unwrap());
    b.ingest_packet(a.build_announce().unwrap());
}

/// In range with a ready Noise session.
pub(crate) fn link(a: &mut MeshRouter, b: &mut MeshRouter) {
    meet(a, b);
    let hs = a.ensure_session(&b.local_peer_id()).unwrap();
    pump(a, b, vec![hs]);
    assert!(a.sessions.is_ready(&b.local_peer_id()) && b.sessions.is_ready(&a.local_peer_id()));
}

pub(crate) fn create(admin: &mut MeshRouter) -> GroupId {
    admin.create_group("  crew  ").unwrap().0
}

/// Packets addressed to `to`, and the rest.
pub(crate) fn split(packets: Vec<Packet>, to: &MeshRouter) -> (Vec<Packet>, Vec<Packet>) {
    let id = to.local_peer_id().routing_bytes();
    packets.into_iter().partition(|p| p.recipient_id == id)
}

/// `admin` invites `member` (already linked), which gets its invite; the
/// key updates for everyone else come back undelivered.
pub(crate) fn invite(admin: &mut MeshRouter, member: &mut MeshRouter, gid: &GroupId) -> (Vec<MeshEvent>, Vec<Packet>) {
    let out = admin.invite_to_group(gid, &member.local_peer_id()).unwrap();
    let (mine, rest) = split(out.outbox, member);
    (pump(admin, member, mine).1, rest)
}

pub(crate) fn joined(events: &[MeshEvent]) -> Option<(&str, &str)> {
    events.iter().find_map(|e| match e {
        MeshEvent::GroupJoined { name, inviter, .. } => Some((name.as_str(), inviter.as_str())),
        _ => None,
    })
}

pub(crate) fn opened(ingest: &Ingest) -> Vec<String> {
    ingest
        .events
        .iter()
        .filter_map(|e| match e {
            MeshEvent::GroupMessage { line, .. } => Some(format!("{}: {}", line.from, line.content)),
            _ => None,
        })
        .collect()
}

pub(crate) fn epoch(r: &MeshRouter, gid: &GroupId) -> Option<u32> {
    r.group_book().group(gid).map(|g| g.epoch)
}

/// State for `group` under `key`, signed by `signer` and sent to `to`.
pub(crate) fn forged_state(signer: &mut MeshRouter, to: &MeshRouter, state: GroupStatePayload, invite: bool) -> Packet {
    let signed = witchat_crypto::group::sign_state(state, signer.identity.signing_key()).unwrap().encode().unwrap();
    let typ = if invite { NoisePayloadType::GroupInvite } else { NoisePayloadType::GroupKeyUpdate };
    signer.encrypt_typed(&to.local_peer_id(), typ, &signed).unwrap()
}

pub(crate) struct Crew {
    pub(crate) alice: MeshRouter,
    pub(crate) bob: MeshRouter,
    pub(crate) carol: MeshRouter,
    pub(crate) gid: GroupId,
}

/// Alice created the group; Bob and Carol are members, all linked.
pub(crate) fn crew() -> Crew {
    let (mut alice, mut bob, mut carol) = (router("alice"), router("bob"), router("carol"));
    link(&mut alice, &mut bob);
    link(&mut alice, &mut carol);
    link(&mut bob, &mut carol);
    let gid = create(&mut alice);
    invite(&mut alice, &mut bob, &gid);
    let (_, to_bob) = invite(&mut alice, &mut carol, &gid);
    pump(&mut alice, &mut bob, to_bob);
    Crew { alice, bob, carol, gid }
}

/// As [`crew`], with Bob promoted to co-admin at epoch 4.
pub(crate) fn co_admin_crew() -> Crew {
    let mut c = crew();
    let mut g = c.alice.group_book().group(&c.gid).unwrap().clone();
    g.epoch += 1;
    g.admins = vec![c.alice.my_fingerprint(), c.bob.my_fingerprint()];
    assert!(c.alice.groups.book.upsert(g.clone(), [44; KEY_LEN]));
    let mut out = Ingest::default();
    c.alice.distribute_state(&g, None, &mut out);
    let (to_bob, to_carol) = split(out.outbox, &c.bob);
    pump(&mut c.alice, &mut c.bob, to_bob);
    pump(&mut c.alice, &mut c.carol, to_carol);
    assert!(c.carol.group_book().group(&c.gid).is_some_and(|g| g.is_admin(&c.bob.my_fingerprint())));
    c
}

pub(crate) fn next_state(c: &Crew, signer: &MeshRouter) -> GroupStatePayload {
    let mut g = c.alice.group_book().group(&c.gid).unwrap().clone();
    g.epoch += 1;
    g.to_state([55; KEY_LEN], signer.my_fingerprint())
}

pub(crate) fn member_of(r: &MeshRouter) -> GroupMember {
    GroupMember {
        fingerprint: r.my_fingerprint(),
        signing_key: r.identity.signing_public(),
        nickname: r.identity.nickname.clone(),
        nostr_pubkey: None,
    }
}

pub(crate) fn sealed_packet(
    by: &MeshRouter,
    gid: &GroupId,
    epoch: u32,
    key: &[u8; KEY_LEN],
    timestamp_ms: u64,
) -> Packet {
    let msg = Outgoing { content: "hello", message_id: "M1", nickname: "x", timestamp_ms, nostr_binding: None };
    let sealed = seal_message(&msg, by.identity.signing_key(), gid, epoch, key).unwrap();
    let mut packet = Packet::new(MessageType::GroupMessage as u8, by.identity.sender_id(), sealed);
    packet.ttl = 3;
    packet
}

pub(crate) fn held_count(r: &MeshRouter, gid: &GroupId) -> usize {
    r.groups.receive.by_group.get(gid).map_or(0, Vec::len)
}
