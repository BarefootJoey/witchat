//! Admin-signed group state (iOS `GroupStatePayload`).
//!
//! Fields: 0x01 group ID (16), 0x02 name, 0x03 key (32), 0x04 epoch (u32 BE),
//! 0x05 roster, 0x06 creator fingerprint (32), 0x07 signature (64),
//! 0x08 member routing, 0x09 admins, 0x0A signer fingerprint (32),
//! 0x0B Crew Mode flag (1), 0x0C v3 signature (64).
//!
//! The signature in 0x07 uses v1 bytes for a creator-only state and v2 bytes
//! once co-admins, another signer or Crew Mode are involved. 0x0C adds a v3
//! signature that also binds the creator and the member routing; it is
//! required whenever routing is present.

use super::{
    be_u32, decode_roster, encode_roster, hex, parse, put, sha256, Fingerprint, GroupId, GroupMember, GROUP_ID_LEN,
    KEY_LEN, MAX_MEMBERS, SIGNATURE_LEN,
};

/// A member fingerprint and the x-only Nostr key routed to it.
type RoutingEntry = (Fingerprint, [u8; 32]);

const SIGNING_DOMAIN_V1: &[u8] = b"bitchat-group-v1";
const SIGNING_DOMAIN_V2: &[u8] = b"bitchat-group-v2";
const SIGNING_DOMAIN_V3: &[u8] = b"bitchat-group-v3";

const T_GROUP_ID: u8 = 0x01;
const T_NAME: u8 = 0x02;
const T_KEY: u8 = 0x03;
const T_EPOCH: u8 = 0x04;
const T_ROSTER: u8 = 0x05;
const T_CREATOR: u8 = 0x06;
const T_SIGNATURE: u8 = 0x07;
const T_ROUTING: u8 = 0x08;
const T_ADMINS: u8 = 0x09;
const T_SIGNER: u8 = 0x0A;
const T_CREW_MODE: u8 = 0x0B;
const T_SIGNATURE_V3: u8 = 0x0C;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupStatePayload {
    pub group_id: GroupId,
    pub name: String,
    /// ChaCha20-Poly1305 key for `epoch`.
    pub key: [u8; KEY_LEN],
    pub epoch: u32,
    pub members: Vec<GroupMember>,
    /// The founder, pinned for the life of the group.
    pub creator: Fingerprint,
    /// Who may change the group; `[creator]` unless co-admins were added.
    pub admins: Vec<Fingerprint>,
    /// The admin who signed this state.
    pub signer: Fingerprint,
    pub crew_mode: bool,
    pub signature: [u8; SIGNATURE_LEN],
    pub signature_v3: Option<[u8; SIGNATURE_LEN]>,
    /// Routing (0x08) was on the wire, so a v3 signature must cover it even
    /// if the roster no longer carries any Nostr key.
    pub routing_on_wire: bool,
}

impl GroupStatePayload {
    /// A state to be signed: signatures are zero until `witchat-crypto`
    /// fills them in.
    #[allow(clippy::too_many_arguments)]
    pub fn unsigned(
        group_id: GroupId,
        name: String,
        key: [u8; KEY_LEN],
        epoch: u32,
        members: Vec<GroupMember>,
        creator: Fingerprint,
        admins: Vec<Fingerprint>,
        signer: Fingerprint,
        crew_mode: bool,
    ) -> Self {
        let admins = if admins.is_empty() { vec![creator] } else { admins };
        let routing_on_wire = encode_routing(&members).is_some();
        Self {
            group_id,
            name,
            key,
            epoch,
            members,
            creator,
            admins,
            signer,
            crew_mode,
            signature: [0; SIGNATURE_LEN],
            signature_v3: None,
            routing_on_wire,
        }
    }

    /// iOS `usesV2Signing`: anything beyond a creator-only, Crew-off group.
    pub fn uses_v2_signing(&self) -> bool {
        self.signer != self.creator || self.admins != [self.creator] || self.crew_mode
    }

    /// Whether a valid v3 signature is required to accept this state.
    pub fn requires_v3(&self) -> bool {
        self.routing_on_wire || encode_routing(&self.members).is_some()
    }

    pub fn signer_member(&self) -> Option<&GroupMember> {
        self.members.iter().find(|m| m.fingerprint == self.signer)
    }

    pub fn is_admin(&self, fingerprint: &Fingerprint) -> bool {
        *fingerprint == self.creator || self.admins.contains(fingerprint)
    }

    /// The bytes the 0x07 signature covers: v1 or v2 per
    /// [`Self::uses_v2_signing`]. `None` if the roster is over the cap.
    pub fn legacy_signing_bytes(&self) -> Option<Vec<u8>> {
        let roster = encode_roster(&self.members)?;
        let mut out =
            self.common_prefix(if self.uses_v2_signing() { SIGNING_DOMAIN_V2 } else { SIGNING_DOMAIN_V1 }, &roster);
        if self.uses_v2_signing() {
            self.append_admin_fields(&mut out);
        }
        Some(out)
    }

    /// The bytes the 0x0C signature covers.
    pub fn v3_signing_bytes(&self) -> Option<Vec<u8>> {
        let roster = encode_roster(&self.members)?;
        let mut out = self.common_prefix(SIGNING_DOMAIN_V3, &roster);
        // v3 slots the creator in ahead of the v2 admin fields.
        out.extend_from_slice(&sha256(hex(&self.creator).as_bytes()));
        self.append_admin_fields(&mut out);
        out.extend_from_slice(&sha256(&encode_routing(&self.members).unwrap_or_default()));
        Some(out)
    }

    fn common_prefix(&self, domain: &[u8], roster: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(domain.len() + GROUP_ID_LEN + 4 + 32 * 8 + 1);
        out.extend_from_slice(domain);
        out.extend_from_slice(&self.group_id);
        out.extend_from_slice(&self.epoch.to_be_bytes());
        out.extend_from_slice(&sha256(&self.key));
        out.extend_from_slice(&sha256(roster));
        out.extend_from_slice(&sha256(self.name.as_bytes()));
        out
    }

    /// Sorted, comma-joined admin hex; signer hex; Crew Mode byte.
    fn append_admin_fields(&self, out: &mut Vec<u8>) {
        let mut admins: Vec<String> = self.admins.iter().map(|a| hex(a)).collect();
        admins.sort();
        out.extend_from_slice(&sha256(admins.join(",").as_bytes()));
        out.extend_from_slice(&sha256(hex(&self.signer).as_bytes()));
        out.push(u8::from(self.crew_mode));
    }

    /// `None` if the roster is over the cap or a field overflows its length.
    pub fn encode(&self) -> Option<Vec<u8>> {
        let roster = encode_roster(&self.members)?;
        let mut out = Vec::new();
        put(&mut out, T_GROUP_ID, &self.group_id)?;
        put(&mut out, T_NAME, self.name.as_bytes())?;
        put(&mut out, T_KEY, &self.key)?;
        put(&mut out, T_EPOCH, &self.epoch.to_be_bytes())?;
        put(&mut out, T_ROSTER, &roster)?;
        put(&mut out, T_CREATOR, &self.creator)?;
        put(&mut out, T_SIGNATURE, &self.signature)?;
        if let Some(routing) = encode_routing(&self.members) {
            put(&mut out, T_ROUTING, &routing)?;
        }
        if self.uses_v2_signing() {
            if let Some(admins) = encode_admins(&self.admins) {
                put(&mut out, T_ADMINS, &admins)?;
            }
            put(&mut out, T_SIGNER, &self.signer)?;
            put(&mut out, T_CREW_MODE, &[u8::from(self.crew_mode)])?;
        }
        if let Some(sig) = &self.signature_v3 {
            put(&mut out, T_SIGNATURE_V3, sig)?;
        }
        Some(out)
    }

    /// iOS `decode`: a repeated field replaces the earlier one, except that a
    /// repeated routing or v3 signature rejects the state outright.
    pub fn decode(data: &[u8]) -> Option<Self> {
        let mut d = Decoded::default();
        for (tag, value) in parse(data)? {
            d.take(tag, value)?;
        }
        d.finish()
    }
}

#[derive(Default)]
struct Decoded {
    group_id: Option<GroupId>,
    name: Option<String>,
    key: Option<[u8; KEY_LEN]>,
    epoch: Option<u32>,
    roster_seen: bool,
    members: Option<Vec<GroupMember>>,
    creator: Option<Fingerprint>,
    signature: Option<[u8; SIGNATURE_LEN]>,
    signature_v3: Option<[u8; SIGNATURE_LEN]>,
    /// The raw 0x08 bytes and the entries they decode to.
    routing: Option<(Vec<u8>, Vec<RoutingEntry>)>,
    admins: Option<Vec<Fingerprint>>,
    signer: Option<Fingerprint>,
    crew_mode: bool,
}

impl Decoded {
    /// `None` rejects the whole state.
    fn take(&mut self, tag: u8, value: &[u8]) -> Option<()> {
        match tag {
            T_GROUP_ID => set_fixed(&mut self.group_id, value),
            T_NAME => self.name = std::str::from_utf8(value).ok().map(str::to_owned),
            T_KEY => set_fixed(&mut self.key, value),
            T_EPOCH => self.epoch = be_u32(value),
            T_ROSTER => {
                self.roster_seen = true;
                self.members = decode_roster(value);
            }
            T_CREATOR => set_fixed(&mut self.creator, value),
            T_SIGNATURE => set_fixed(&mut self.signature, value),
            T_ROUTING => {
                if self.routing.is_some() {
                    return None;
                }
                let entries = decode_routing(value).filter(|e| !e.is_empty())?;
                self.routing = Some((value.to_vec(), entries));
            }
            T_ADMINS => self.admins = decode_admins(value),
            T_SIGNER => set_fixed(&mut self.signer, value),
            T_CREW_MODE if value.len() == 1 => self.crew_mode = value[0] == 0x01,
            T_SIGNATURE_V3 => {
                if value.len() != SIGNATURE_LEN || self.signature_v3.is_some() {
                    return None;
                }
                set_fixed(&mut self.signature_v3, value);
            }
            _ => {}
        }
        Some(())
    }

    fn finish(self) -> Option<GroupStatePayload> {
        let mut members = self.members.filter(|m| self.roster_seen && !m.is_empty())?;
        let creator = self.creator?;
        let routing_on_wire = self.routing.is_some();
        if let Some((raw, entries)) = self.routing {
            for member in &mut members {
                if let Some((_, key)) = entries.iter().rev().find(|(fp, _)| *fp == member.fingerprint) {
                    member.nostr_pubkey = Some(*key);
                }
            }
            // Only the canonical form for this roster, and only under v3:
            // no duplicates, no outsiders, no unsigned routing.
            if encode_routing(&members).as_deref() != Some(&raw[..]) || self.signature_v3.is_none() {
                return None;
            }
        }
        Some(GroupStatePayload {
            group_id: self.group_id?,
            name: self.name?,
            key: self.key?,
            epoch: self.epoch?,
            members,
            creator,
            admins: self.admins.unwrap_or_else(|| vec![creator]),
            signer: self.signer.unwrap_or(creator),
            crew_mode: self.crew_mode,
            signature: self.signature?,
            signature_v3: self.signature_v3,
            routing_on_wire,
        })
    }
}

/// Stores `value` only if it is exactly `N` bytes; a wrong size is ignored.
fn set_fixed<const N: usize>(slot: &mut Option<[u8; N]>, value: &[u8]) {
    if let Ok(bytes) = <[u8; N]>::try_from(value) {
        *slot = Some(bytes);
    }
}

/// Count byte, then fingerprint and x-only Nostr key per member that has
/// one, in roster order. `None` when no member has one.
fn encode_routing(members: &[GroupMember]) -> Option<Vec<u8>> {
    let entries: Vec<_> = members.iter().filter_map(|m| m.nostr_pubkey.map(|key| (m.fingerprint, key))).collect();
    if entries.is_empty() || entries.len() > MAX_MEMBERS {
        return None;
    }
    let mut out = vec![entries.len() as u8];
    for (fp, key) in entries {
        out.extend_from_slice(&fp);
        out.extend_from_slice(&key);
    }
    Some(out)
}

fn decode_routing(data: &[u8]) -> Option<Vec<RoutingEntry>> {
    let (&count, rest) = data.split_first()?;
    if usize::from(count) > MAX_MEMBERS || rest.len() != usize::from(count) * 64 {
        return None;
    }
    let (pairs, _) = rest.as_chunks::<64>();
    pairs.iter().map(|c| Some((c[..32].try_into().ok()?, c[32..].try_into().ok()?))).collect()
}

fn encode_admins(admins: &[Fingerprint]) -> Option<Vec<u8>> {
    if admins.is_empty() || admins.len() > MAX_MEMBERS {
        return None;
    }
    let mut out = vec![admins.len() as u8];
    for admin in admins {
        out.extend_from_slice(admin);
    }
    Some(out)
}

fn decode_admins(data: &[u8]) -> Option<Vec<Fingerprint>> {
    let (&count, rest) = data.split_first()?;
    if count == 0 || usize::from(count) > MAX_MEMBERS || rest.len() != usize::from(count) * 32 {
        return None;
    }
    let (admins, _) = rest.as_chunks::<32>();
    Some(admins.to_vec())
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
