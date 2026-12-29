//! An optional passphrase for Linux boxes with no session keyring (a Pi
//! running `--relay`). Without it the identity is an owner-only plaintext
//! file, readable by anyone holding the SD card.
//!
//! `passphrase.json` beside the identity holds a random 32-byte data key,
//! sealed with a key Argon2id derives from the passphrase. Identity, outbox
//! and the other sealed files use the data key, exactly as they use the
//! keyring's wrap key. Panic wipe swaps the data key for a new one, so files
//! a wipe missed cannot be opened again, and the passphrase stays the same.
//! The passphrase itself is never stored, and is dropped once derived.
// Linux code; Windows builds it only for its tests.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use anyhow::{anyhow, bail, Context, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub(crate) const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const SALT_LEN: usize = 16;
/// Short passphrases are refused when one is set up, not when one is used.
pub(crate) const MIN_LEN: usize = 8;
const KDF: &str = "argon2id";

pub(crate) type SecretKey = Zeroizing<[u8; KEY_LEN]>;

/// Argon2id cost. 64 MiB and 3 passes take about a second on a Pi 4 and
/// are above the OWASP floor (19 MiB, 2 passes). Stored with the file, so
/// later builds can raise it without breaking an older file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Cost {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

pub(crate) const COST: Cost = Cost { m_kib: 64 * 1024, t: 3, p: 1 };
const _: () = assert!(COST.m_kib >= 19 * 1024 && COST.t >= 2 && COST.p >= 1, "below the OWASP floor");

/// `passphrase.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stored {
    pub kdf: String,
    #[serde(flatten)]
    pub cost: Cost,
    pub salt: String,
    /// The data key, sealed with the derived key.
    pub key: String,
}

/// What an unlocked passphrase file gives: the data key that seals files,
/// and the derived key, kept to seal a new data key on panic wipe.
pub(crate) struct Unlocked {
    pub data: SecretKey,
    derived: SecretKey,
    salt: Vec<u8>,
    cost: Cost,
}

impl Unlocked {
    /// Panic wipe: a fresh data key under the same passphrase.
    pub(crate) fn rekey(&mut self) -> Result<Stored> {
        self.data = random_key();
        seal_stored(&self.derived, &self.salt, self.cost, &self.data)
    }
}

/// Sets up a new passphrase: a random salt and data key.
pub(crate) fn create(passphrase: &str, cost: Cost) -> Result<(Stored, Unlocked)> {
    if passphrase.chars().count() < MIN_LEN {
        bail!("the passphrase needs at least {MIN_LEN} characters");
    }
    let mut salt = vec![0u8; SALT_LEN];
    rand::thread_rng().fill_bytes(&mut salt);
    let derived = derive(passphrase.as_bytes(), &salt, cost)?;
    let data = random_key();
    let stored = seal_stored(&derived, &salt, cost, &data)?;
    Ok((stored, Unlocked { data, derived, salt, cost }))
}

/// Opens `passphrase.json`. A wrong passphrase fails the AEAD tag.
pub(crate) fn unlock(stored: &Stored, passphrase: &str) -> Result<Unlocked> {
    if stored.kdf != KDF {
        bail!("passphrase.json uses an unknown key derivation {:?}", stored.kdf);
    }
    let salt = B64.decode(stored.salt.trim()).context("passphrase.json: bad salt")?;
    let sealed = B64.decode(stored.key.trim()).context("passphrase.json: bad key")?;
    let derived = derive(passphrase.as_bytes(), &salt, stored.cost)?;
    let plain = Zeroizing::new(open(&derived, &sealed).map_err(|_| anyhow!("wrong passphrase"))?);
    let data: [u8; KEY_LEN] =
        plain.as_slice().try_into().map_err(|_| anyhow!("passphrase.json: the data key has the wrong length"))?;
    Ok(Unlocked { data: Zeroizing::new(data), derived, salt, cost: stored.cost })
}

/// ChaCha20-Poly1305, `nonce || ciphertext`, as the keyring wrap uses.
pub(crate) fn seal(key: &[u8; KEY_LEN], plain: &[u8]) -> Result<Vec<u8>> {
    if plain.is_empty() {
        bail!("nothing to protect");
    }
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    let mut nonce = [0u8; NONCE_LEN];
    rand::thread_rng().fill_bytes(&mut nonce);
    let sealed = cipher.encrypt(Nonce::from_slice(&nonce), plain).map_err(|err| anyhow!("seal: {err}"))?;
    let mut out = Vec::with_capacity(NONCE_LEN + sealed.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

pub(crate) fn open(key: &[u8; KEY_LEN], sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() <= NONCE_LEN {
        bail!("empty or truncated sealed blob");
    }
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    cipher
        .decrypt(Nonce::from_slice(&sealed[..NONCE_LEN]), &sealed[NONCE_LEN..])
        .map_err(|_| anyhow!("sealed data did not open (wrong key or changed file)"))
}

fn derive(passphrase: &[u8], salt: &[u8], cost: Cost) -> Result<SecretKey> {
    let params = Params::new(cost.m_kib, cost.t, cost.p, Some(KEY_LEN)).map_err(|err| anyhow!("argon2 cost: {err}"))?;
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase, salt, key.as_mut())
        .map_err(|err| anyhow!("argon2: {err}"))?;
    Ok(key)
}

fn random_key() -> SecretKey {
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    rand::thread_rng().fill_bytes(key.as_mut());
    key
}

fn seal_stored(derived: &[u8; KEY_LEN], salt: &[u8], cost: Cost, data: &[u8; KEY_LEN]) -> Result<Stored> {
    Ok(Stored { kdf: KDF.into(), cost, salt: B64.encode(salt), key: B64.encode(seal(derived, data)?) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cheap enough for a test run; the shipped cost is checked separately.
    const QUICK: Cost = Cost { m_kib: 64, t: 1, p: 1 };

    #[test]
    fn the_right_passphrase_opens_the_data_key_and_a_wrong_one_does_not() {
        let (stored, made) = create("correct horse", QUICK).unwrap();
        let opened = unlock(&stored, "correct horse").unwrap();
        assert_eq!(*opened.data, *made.data);
        let err = unlock(&stored, "correct horsf").err().unwrap();
        assert_eq!(err.to_string(), "wrong passphrase");
    }

    #[test]
    fn a_short_passphrase_is_refused() {
        assert!(create("1234567", QUICK).is_err());
        assert!(create("12345678", QUICK).is_ok());
        // Characters, not bytes: four two-byte letters are still short.
        assert!(create("éééé", QUICK).is_err());
    }

    #[test]
    fn the_file_keeps_its_cost_and_a_stranger_kdf_is_refused() {
        let (stored, _) = create("correct horse", QUICK).unwrap();
        let json = serde_json::to_string(&stored).unwrap();
        assert!(json.contains("\"m_kib\":64") && json.contains("\"kdf\":\"argon2id\""), "{json}");
        let back: Stored = serde_json::from_str(&json).unwrap();
        assert!(unlock(&back, "correct horse").is_ok());
        let other = Stored { kdf: "scrypt".into(), ..back };
        assert!(unlock(&other, "correct horse").is_err());
    }

    #[test]
    fn rekey_keeps_the_passphrase_and_retires_the_old_data_key() {
        let (_, mut made) = create("correct horse", QUICK).unwrap();
        let old = *made.data;
        let sealed_before = seal(&old, b"outbox").unwrap();
        let stored = made.rekey().unwrap();
        let opened = unlock(&stored, "correct horse").unwrap();
        assert_eq!(*opened.data, *made.data);
        assert_ne!(*opened.data, old);
        assert!(open(&opened.data, &sealed_before).is_err());
    }

    #[test]
    fn sealed_data_round_trips_and_a_changed_byte_fails() {
        let key = random_key();
        let sealed = seal(&key, b"secret key material").unwrap();
        assert_ne!(&sealed[NONCE_LEN..], b"secret key material");
        assert_eq!(open(&key, &sealed).unwrap(), b"secret key material");
        let mut changed = sealed.clone();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        assert!(open(&key, &changed).is_err());
        assert!(open(&key, &sealed[..NONCE_LEN]).is_err());
        assert!(seal(&key, b"").is_err());
    }

    #[test]
    fn the_same_passphrase_and_salt_give_the_same_key() {
        let a = derive(b"correct horse", b"0123456789abcdef", QUICK).unwrap();
        let b = derive(b"correct horse", b"0123456789abcdef", QUICK).unwrap();
        let c = derive(b"correct horse", b"0123456789abcdeg", QUICK).unwrap();
        assert_eq!(*a, *b);
        assert_ne!(*a, *c);
    }
}
