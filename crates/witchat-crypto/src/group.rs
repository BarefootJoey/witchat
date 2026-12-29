//! Signing, verifying and sealing for private groups (iOS `GroupCrypto`,
//! `GroupStatePayload.verifyAuthorizedSignature`). Wire forms live in
//! `witchat_protocol::group`.
//!
//! Opening a message proves who wrote it, not that they belong: checking
//! the sender against the roster is the caller's job, as on iOS.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::rngs::OsRng;
use rand::RngCore;
use witchat_protocol::group::{
    crew_telemetry_signing_content, message_signing_content, message_signing_content_v2, Fingerprint, GroupId,
    GroupInner, GroupKeySyncRequest, GroupMessageEnvelope, GroupStatePayload, NostrBinding, CREW_CHECK_IN_LEN,
    CREW_LOCATION_LEN, GROUP_ID_LEN, KEY_LEN, MAX_MEMBERS, NONCE_LEN,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GroupCryptoError {
    /// A field is too long for its length prefix.
    #[error("group message too large to seal")]
    TooLarge,
    #[error("group message could not be decrypted")]
    Decryption,
    #[error("group message body is malformed")]
    Malformed,
    #[error("group message signature does not match its sender")]
    BadSignature,
}

/// A group message that decrypted and whose sender signatures verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedGroupMessage {
    pub message_id: String,
    pub sender_signing_key: [u8; 32],
    pub sender_nickname: String,
    pub timestamp_ms: u64,
    pub content: String,
    /// Crew Radar bytes, kept only when the telemetry signature verified.
    pub crew_location: Option<[u8; CREW_LOCATION_LEN]>,
    pub crew_check_in: Option<[u8; CREW_CHECK_IN_LEN]>,
    /// The sender's Nostr key, only when its binding verified both ways.
    pub sender_nostr_pubkey: Option<[u8; 32]>,
}

pub fn new_group_id() -> GroupId {
    let mut id = [0u8; GROUP_ID_LEN];
    OsRng.fill_bytes(&mut id);
    id
}

pub fn new_group_key() -> [u8; KEY_LEN] {
    let mut key = [0u8; KEY_LEN];
    OsRng.fill_bytes(&mut key);
    key
}

pub(crate) fn verify(signature: &[u8; 64], data: &[u8], key: &[u8; 32]) -> bool {
    let Ok(key) = VerifyingKey::from_bytes(key) else { return false };
    key.verify(data, &Signature::from_bytes(signature)).is_ok()
}

/// iOS `makeSigned`: the v1/v2 signature in 0x07 for older clients, plus
/// the v3 signature in 0x0C. `None` if the roster is over the cap.
pub fn sign_state(mut state: GroupStatePayload, signer: &SigningKey) -> Option<GroupStatePayload> {
    let legacy = state.legacy_signing_bytes()?;
    let v3 = state.v3_signing_bytes()?;
    state.signature = signer.sign(&legacy).to_bytes();
    state.signature_v3 = Some(signer.sign(&v3).to_bytes());
    Some(state)
}

/// iOS `verifyAuthorizedSignature`. The signer must be in the roster and
/// an admin: of `authorized_admins` when given (a group we hold), else of
/// the state itself. With `pinned_signer_key` (the key we already hold for
/// the signer) the roster must carry that same key.
pub fn verify_state(
    state: &GroupStatePayload,
    authorized_admins: Option<&[Fingerprint]>,
    pinned_signer_key: Option<&[u8; 32]>,
) -> bool {
    if state.members.len() > MAX_MEMBERS {
        return false;
    }
    let Some(signer) = state.signer_member() else { return false };
    let authorized = match authorized_admins {
        Some(admins) => admins.contains(&state.signer),
        None => state.is_admin(&state.signer),
    };
    if !authorized || pinned_signer_key.is_some_and(|pinned| *pinned != signer.signing_key) {
        return false;
    }
    let key = signer.signing_key;
    let Some(legacy) = state.legacy_signing_bytes() else { return false };
    if !verify(&state.signature, &legacy, &key) {
        return false;
    }
    match (&state.signature_v3, state.requires_v3()) {
        (None, true) => false,
        (None, false) => true,
        (Some(sig), _) => state.v3_signing_bytes().is_some_and(|v3| verify(sig, &v3, &key)),
    }
}

/// What to put in a group message.
pub struct Outgoing<'a> {
    pub content: &'a str,
    pub message_id: &'a str,
    pub nickname: &'a str,
    pub timestamp_ms: u64,
    /// Our signed claim to a Nostr key, so members can reach us there.
    pub nostr_binding: Option<&'a NostrBinding>,
}

/// iOS `sealMessage`: sign (v1 and v2), then encrypt under the epoch key
/// with the group ID and epoch as associated data. Returns the 0x25 payload.
pub fn seal_message(
    msg: &Outgoing<'_>,
    signer: &SigningKey,
    group_id: &GroupId,
    epoch: u32,
    key: &[u8; KEY_LEN],
) -> Result<Vec<u8>, GroupCryptoError> {
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);
    seal_with_nonce(msg, signer, group_id, epoch, key, nonce)
}

fn seal_with_nonce(
    msg: &Outgoing<'_>,
    signer: &SigningKey,
    group_id: &GroupId,
    epoch: u32,
    key: &[u8; KEY_LEN],
    nonce: [u8; NONCE_LEN],
) -> Result<Vec<u8>, GroupCryptoError> {
    let v1 = message_signing_content(group_id, epoch, msg.message_id, msg.timestamp_ms, msg.content);
    let v2 = message_signing_content_v2(group_id, epoch, msg.message_id, msg.nickname, msg.timestamp_ms, msg.content)
        .ok_or(GroupCryptoError::TooLarge)?;
    let inner = GroupInner {
        message_id: msg.message_id.to_owned(),
        sender_signing_key: signer.verifying_key().to_bytes(),
        sender_nickname: msg.nickname.to_owned(),
        timestamp_ms: msg.timestamp_ms,
        content: msg.content.to_owned(),
        signature: signer.sign(&v1).to_bytes(),
        signature_v2: Some(signer.sign(&v2).to_bytes()),
        nostr_binding: msg.nostr_binding.cloned(),
        crew_location: None,
        crew_check_in: None,
        crew_signature: None,
    }
    .encode()
    .ok_or(GroupCryptoError::TooLarge)?;
    let mut envelope =
        GroupMessageEnvelope { group_id: *group_id, epoch, nonce, ciphertext: Vec::new(), silent_telemetry: false };
    let aad = envelope.aad();
    envelope.ciphertext = ChaCha20Poly1305::new(Key::from_slice(key))
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: &inner, aad: &aad })
        .map_err(|_| GroupCryptoError::TooLarge)?;
    envelope.encode().ok_or(GroupCryptoError::TooLarge)
}

/// iOS `openMessage`: decrypt, parse, and check the v1 signature (and v2
/// when present) against the sender key inside. Crew telemetry survives
/// only under a valid telemetry signature, and the sender's Nostr key only
/// under a binding that verifies both ways.
pub fn open_message(
    envelope: &GroupMessageEnvelope,
    key: &[u8; KEY_LEN],
) -> Result<OpenedGroupMessage, GroupCryptoError> {
    if !envelope.has_body() {
        return Err(GroupCryptoError::Decryption);
    }
    let plain = ChaCha20Poly1305::new(Key::from_slice(key))
        .decrypt(Nonce::from_slice(&envelope.nonce), Payload { msg: &envelope.ciphertext, aad: &envelope.aad() })
        .map_err(|_| GroupCryptoError::Decryption)?;
    let inner = GroupInner::decode(&plain).ok_or(GroupCryptoError::Malformed)?;
    let (gid, epoch, sender) = (&envelope.group_id, envelope.epoch, &inner.sender_signing_key);
    let v1 = message_signing_content(gid, epoch, &inner.message_id, inner.timestamp_ms, &inner.content);
    if !verify(&inner.signature, &v1, sender) {
        return Err(GroupCryptoError::BadSignature);
    }
    if let Some(sig) = &inner.signature_v2 {
        let v2 = message_signing_content_v2(
            gid,
            epoch,
            &inner.message_id,
            &inner.sender_nickname,
            inner.timestamp_ms,
            &inner.content,
        );
        if !v2.is_some_and(|v2| verify(sig, &v2, sender)) {
            return Err(GroupCryptoError::BadSignature);
        }
    }
    let telemetry_ok = crew_telemetry_ok(envelope, &inner);
    let sender_nostr_pubkey = inner
        .nostr_binding
        .as_ref()
        .filter(|b| crate::group_nostr::verify_binding(b, &inner.sender_signing_key))
        .map(|b| b.pubkey);
    Ok(OpenedGroupMessage {
        sender_nostr_pubkey,
        crew_location: inner.crew_location.filter(|_| telemetry_ok),
        crew_check_in: inner.crew_check_in.filter(|_| telemetry_ok),
        message_id: inner.message_id,
        sender_signing_key: inner.sender_signing_key,
        sender_nickname: inner.sender_nickname,
        timestamp_ms: inner.timestamp_ms,
        content: inner.content,
    })
}

fn crew_telemetry_ok(envelope: &GroupMessageEnvelope, inner: &GroupInner) -> bool {
    let Some(sig) = &inner.crew_signature else { return false };
    if inner.crew_location.is_none() && inner.crew_check_in.is_none() {
        return false;
    }
    crew_telemetry_signing_content(
        &envelope.group_id,
        envelope.epoch,
        &inner.message_id,
        inner.timestamp_ms,
        inner.crew_location.as_ref().map(|l| &l[..]),
        inner.crew_check_in.as_ref().map(|c| &c[..]),
    )
    .is_some_and(|content| verify(sig, &content, &inner.sender_signing_key))
}

/// iOS `GroupKeySyncRequestPayload.makeSigned`.
pub fn sign_key_sync(
    group_id: GroupId,
    current_epoch: u32,
    observed_epoch: u32,
    requester: Fingerprint,
    timestamp_ms: u64,
    signer: &SigningKey,
) -> GroupKeySyncRequest {
    let mut request =
        GroupKeySyncRequest { group_id, current_epoch, observed_epoch, requester, timestamp_ms, signature: [0; 64] };
    request.signature = signer.sign(&request.signing_bytes()).to_bytes();
    request
}

pub fn verify_key_sync(request: &GroupKeySyncRequest, requester_key: &[u8; 32]) -> bool {
    verify(&request.signature, &request.signing_bytes(), requester_key)
}

#[cfg(test)]
#[path = "group_tests.rs"]
mod tests;
