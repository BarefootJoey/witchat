//! Persisted favorites, verification, blocks, Nostr contacts and joined
//! location channels, keyed by Noise fingerprint so they survive peer-id
//! rotation. Messages stay ephemeral unless `/history on` (see `history`).
//!
//! With an OS keystore, who you know and where you chat is sealed in
//! `social.sealed`; only plain settings stay in `social.json`. Settings are
//! never sealed so a locked keyring cannot start witchat without Tor.

use crate::{app_dirs, key_protect, private_file};
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const PLAIN_KEYS: &[&str] = &[
    "tor_proxy",
    "notifications_off",
    "quit_on_close",
    "verbose_logs",
    "location_enabled",
    "keep_history",
    "live_voice_off",
    "appearance",
    "transcript",
];

/// What we remember about a favorite, so we can reach them over Nostr
/// after a restart, while they are out of Bluetooth range.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Contact {
    pub fingerprint: String,
    pub nick: String,
    /// Last mesh peer id seen for this fingerprint.
    pub peer_id: String,
    /// Their `npub1…`, learned from a `[FAVORITED]:npub…` notice.
    #[serde(default)]
    pub npub: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Social {
    /// Peers we favorited.
    #[serde(default)]
    pub favorites: BTreeSet<String>,
    /// Peers that told us they favorited us.
    #[serde(default)]
    pub favorited_by: BTreeSet<String>,
    /// Peers whose fingerprint we compared out of band.
    #[serde(default)]
    pub verified: BTreeSet<String>,
    /// When each was verified (ms); the newest are vouched for first.
    #[serde(default)]
    pub verified_at: BTreeMap<String, u64>,
    /// Vouches our verified peers gave, as the mesh worker last reported.
    #[serde(default)]
    pub vouch: witchat_core::VouchBook,
    /// Mesh peers whose messages we hide, by fingerprint.
    #[serde(default)]
    pub blocked: BTreeSet<String>,
    /// Location-channel senders we hide, by Nostr pubkey hex.
    #[serde(default)]
    pub blocked_geo: BTreeSet<String>,
    #[serde(default)]
    pub contacts: BTreeMap<String, Contact>,
    /// Chats that raise no notification: people by fingerprint (iOS contact
    /// card "Mute Notifications"), groups as `group:<id>` (iOS inbox
    /// "Mute"; see `social_local`).
    #[serde(default)]
    pub muted: BTreeSet<String>,
    /// Chats kept at the top of their sidebar section (iOS inbox "Pin"):
    /// fingerprints, and groups as `group:<id>` (see `social_local`).
    #[serde(default)]
    pub pinned: BTreeSet<String>,
    /// Names we gave people, by fingerprint; shown instead of the nickname
    /// they claim (iOS `localPetname`; see `social_local`).
    #[serde(default)]
    pub aliases: BTreeMap<String, String>,
    /// Location channels to rejoin on start.
    #[serde(default)]
    pub geohashes: BTreeSet<String>,
    /// Bookmarked location channels (iOS "bookmarked"), joined or not.
    #[serde(default)]
    pub bookmarks: BTreeSet<String>,
    /// The user allowed location channels to take a position fix; the
    /// sheet then refreshes on open, like iOS once permission is granted.
    #[serde(default)]
    pub location_enabled: bool,
    /// `/history on`: keep channel lines across restarts (off by default).
    #[serde(default)]
    pub keep_history: bool,
    /// Private-message relays added in settings, normalized.
    #[serde(default)]
    pub relays: Vec<String>,
    /// Tor SOCKS proxy (`127.0.0.1:9150`) all relay traffic goes through;
    /// None sends it directly. Survives a panic wipe.
    #[serde(default)]
    pub tor_proxy: Option<String>,
    /// No toasts for private messages and mentions.
    #[serde(default)]
    pub notifications_off: bool,
    /// Light, dark (the default), or the OS's choice.
    #[serde(default)]
    pub appearance: crate::appearance::Scheme,
    /// Matrix (the default) or Bubbles.
    #[serde(default)]
    pub transcript: crate::appearance::Transcript,
    /// iOS `ptt.liveVoiceEnabled` turned off (it defaults to on): holds
    /// record a classic voice note and inbound live bursts are ignored.
    #[serde(default)]
    pub live_voice_off: bool,
    /// Closing the window quits instead of hiding to the tray.
    #[serde(default)]
    pub quit_on_close: bool,
    /// Hold off idle sleep while relaying on mains power.
    #[serde(default)]
    pub stay_awake: bool,
    /// Share this PC's internet with the mesh (gateway, bit 2). Off by
    /// default; a panic wipe turns it off.
    #[serde(default)]
    pub share_internet: bool,
    /// Debug tab: per-packet and per-advertisement log detail.
    #[serde(default)]
    pub verbose_logs: bool,
    /// The sealed half exists but did not open (keyring locked or gone):
    /// people data is empty this session and the file is never overwritten.
    #[serde(skip)]
    locked: bool,
}

impl Social {
    pub fn default_path() -> Option<PathBuf> {
        app_dirs::data_dir().map(|d| d.join("social.json"))
    }

    pub fn sealed_path(path: &Path) -> PathBuf {
        path.with_extension("sealed")
    }

    pub fn locked(&self) -> bool {
        self.locked
    }

    /// Diagnostics can inspect preferences without unlocking contacts or
    /// migrating a legacy store while the desktop app may be running.
    pub fn preferences(path: &Path) -> Result<Self> {
        let mut plain = read_plain(path)?;
        plain.retain(|key, _| PLAIN_KEYS.contains(&key.as_str()));
        Ok(serde_json::from_value(Value::Object(plain))?)
    }

    /// Missing files mean a fresh store; a corrupt plain file is an error so
    /// the caller can decide not to overwrite it. A plain file from before
    /// sealing is split on first load.
    pub fn load(path: &Path) -> Result<Self> {
        let plain = read_plain(path)?;
        let legacy = plain.keys().any(|k| !PLAIN_KEYS.contains(&k.as_str()));
        let mut merged = plain;
        let mut locked = false;
        let sealed = Self::sealed_path(path);
        if sealed.try_exists()? {
            match read_sealed(&sealed) {
                Ok(people) => merged.extend(people),
                Err(err) => {
                    tracing::warn!(error = %format!("{err:#}"), "social: sealed file did not open; left untouched");
                    locked = true;
                }
            }
        }
        let mut social: Social =
            serde_json::from_value(Value::Object(merged)).with_context(|| format!("parse {}", path.display()))?;
        social.locked = locked;
        if legacy && !locked && key_protect::Protection::current().persists_sealed() {
            social.save(path)?;
            tracing::info!("social: favorites, contacts and channels moved to sealed storage");
        }
        Ok(social)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let Value::Object(all) = serde_json::to_value(self)? else {
            return Err(anyhow!("social settings did not serialize to an object"));
        };
        let sealing = key_protect::Protection::current().persists_sealed();
        let (plain, people): (Map<String, Value>, Map<String, Value>) =
            all.into_iter().partition(|(k, _)| PLAIN_KEYS.contains(&k.as_str()));
        if sealing && !self.locked {
            private_file::replace(&Self::sealed_path(path), &key_protect::protect(&serde_json::to_vec(&people)?)?)?;
        }
        let mut plain = plain;
        if !sealing && !self.locked {
            plain.extend(people);
        }
        private_file::replace(path, &serde_json::to_vec_pretty(&plain)?)
    }

    /// Keep the Tor setting continuously present, even if the replacement
    /// cannot be saved. A wipe does not need to unlock or reseal contacts.
    pub fn wipe(path: &Path, tor_proxy: Option<&str>) -> Result<()> {
        let sealed = remove_if_present(&Self::sealed_path(path));
        if let Some(proxy) = tor_proxy {
            let plain = serde_json::json!({ "tor_proxy": proxy });
            private_file::replace_synced(path, &serde_json::to_vec_pretty(&plain)?)?;
        } else {
            remove_if_present(path)?;
        }
        sealed
    }

    pub fn set(set: &mut BTreeSet<String>, key: &str, on: bool) -> bool {
        if on {
            set.insert(key.to_string())
        } else {
            set.remove(key)
        }
    }

    /// Mark `fingerprint` (un)verified, stamping when; true if it changed.
    pub fn set_verified(&mut self, fingerprint: &str, on: bool, now_ms: u64) -> bool {
        if on {
            self.verified_at.entry(fingerprint.to_string()).or_insert(now_ms);
        } else {
            self.verified_at.remove(fingerprint);
        }
        Self::set(&mut self.verified, fingerprint, on)
    }

    /// Who we verified and when (0 for verifications older than the stamp),
    /// for the mesh worker's vouch rules.
    pub fn verified_list(&self) -> Vec<(String, u64)> {
        self.verified.iter().map(|fp| (fp.clone(), self.verified_at.get(fp).copied().unwrap_or(0))).collect()
    }

    /// Not verified by us, but by someone we verified (iOS `isVouched`).
    pub fn is_vouched(&self, fingerprint: &str, now_ms: u64) -> bool {
        let verified = self.verified_list().into_iter().collect();
        self.vouch.is_vouched(fingerprint, now_ms, &verified)
    }

    pub fn is_favorite(&self, fingerprint: &str) -> bool {
        self.favorites.contains(fingerprint)
    }

    pub fn is_verified(&self, fingerprint: &str) -> bool {
        self.verified.contains(fingerprint)
    }

    /// Block or unblock `fingerprint`; true if anything changed. A block
    /// forgets their npub, as iOS deletes the Nostr route: once unblocked
    /// they are reachable over Nostr again only after sending a new route.
    /// It also clears the favorite both ways, as iOS
    /// `markIdentityBlockedAndClearFavorites`, without telling them.
    pub fn set_blocked(&mut self, fingerprint: &str, on: bool) -> bool {
        let mut changed = Self::set(&mut self.blocked, fingerprint, on);
        if on {
            changed |= self.favorites.remove(fingerprint);
            changed |= self.favorited_by.remove(fingerprint);
            if let Some(contact) = self.contacts.get_mut(fingerprint) {
                changed |= contact.npub.take().is_some();
            }
        }
        changed
    }

    pub fn is_blocked(&self, fingerprint: &str) -> bool {
        self.blocked.contains(fingerprint)
    }

    /// Fingerprints that favorited us and that we favorite, minus blocks.
    pub fn mutual_favorites(&self) -> Vec<String> {
        self.favorites.intersection(&self.favorited_by).filter(|fp| !self.blocked.contains(*fp)).cloned().collect()
    }

    /// They favorited us and we have not reciprocated (iOS shows a moon).
    pub fn awaits_us(&self, fingerprint: &str) -> bool {
        self.favorited_by.contains(fingerprint) && !self.favorites.contains(fingerprint)
    }

    /// Record or refresh a contact. `npub: None` keeps a known npub, and a
    /// blocked contact's npub is not stored (see `set_blocked`).
    /// Returns true when something changed.
    pub fn upsert_contact(&mut self, fingerprint: &str, nick: &str, peer_id: &str, npub: Option<String>) -> bool {
        let npub = npub.filter(|_| !self.is_blocked(fingerprint));
        let entry = self.contacts.entry(fingerprint.to_string()).or_insert_with(|| Contact {
            fingerprint: fingerprint.to_string(),
            nick: String::new(),
            peer_id: String::new(),
            npub: None,
        });
        let before = entry.clone();
        entry.nick = nick.to_string();
        entry.peer_id = peer_id.to_string();
        if npub.is_some() {
            entry.npub = npub;
        }
        *entry != before
    }

    /// Contacts we can reach over Nostr: they gave us a verified npub (a
    /// signed `[FAVORITED]` or a route over Noise, as iOS `NostrPeerRouteStore`)
    /// and we have not blocked them. No favorite needed since iOS 2.x.
    pub fn reachable_contacts(&self) -> Vec<Contact> {
        self.contacts.values().filter(|c| c.npub.is_some() && !self.is_blocked(&c.fingerprint)).cloned().collect()
    }

    /// The npub we know for `fingerprint`, for the contact card.
    pub fn npub_of(&self, fingerprint: &str) -> Option<&str> {
        self.contacts.get(fingerprint).and_then(|c| c.npub.as_deref())
    }

    /// The fingerprint of the contact holding `npub`, if any.
    pub fn npub_owner(&self, npub: &str) -> Option<&str> {
        self.contacts.values().find(|c| c.npub.as_deref() == Some(npub)).map(|c| c.fingerprint.as_str())
    }
}

fn remove_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            Err(err).with_context(|| format!("delete {}", path.display()))
        }
        _ => Ok(()),
    }
}

fn read_plain(path: &Path) -> Result<Map<String, Value>> {
    let json = match fs::read_to_string(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        result => result.with_context(|| format!("read {}", path.display()))?,
    };
    match serde_json::from_str(&json).with_context(|| format!("parse {}", path.display()))? {
        Value::Object(map) => Ok(map),
        _ => Err(anyhow!("parse {}: not an object", path.display())),
    }
}

fn read_sealed(path: &Path) -> Result<Map<String, Value>> {
    let plain = key_protect::unprotect(&fs::read(path)?)?;
    Ok(serde_json::from_slice(&plain)?)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn temp_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("witchat-social-{tag}-{}", uuid::Uuid::new_v4()));
        dir.join("social.json")
    }

    #[test]
    fn roundtrips_and_tolerates_missing_fields() {
        let path = temp_path("roundtrip");
        assert_eq!(Social::load(&path).unwrap(), Social::default());

        let mut social = Social::default();
        assert!(Social::set(&mut social.favorites, "ab", true));
        assert!(Social::set(&mut social.favorited_by, "cd", true));
        social.tor_proxy = Some("127.0.0.1:9150".into());
        social.save(&path).unwrap();
        let loaded = Social::load(&path).unwrap();
        assert_eq!(loaded, social);
        assert!(loaded.is_favorite("ab"));
        assert!(loaded.awaits_us("cd"));
        assert!(!loaded.awaits_us("ab"));

        Social::wipe(&path, None).unwrap();
        fs::write(&path, r#"{"verified":["ef"]}"#).unwrap();
        assert!(Social::load(&path).unwrap().is_verified("ef"));
        Social::wipe(&path, None).unwrap();
        fs::write(&path, "not json").unwrap();
        assert!(Social::load(&path).is_err());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn people_are_sealed_and_settings_stay_readable() {
        if !key_protect::Protection::current().persists_sealed() {
            return;
        }
        let path = temp_path("sealed");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"favorites":["fav-fp"],"tor_proxy":"127.0.0.1:9150"}"#).unwrap();
        let migrated = Social::load(&path).unwrap();
        assert!(migrated.is_favorite("fav-fp"));
        let plain = fs::read_to_string(&path).unwrap();
        assert!(!plain.contains("fav-fp"), "people moved out of the plain file");
        assert!(plain.contains("9150"), "Tor stays readable without the keystore");
        assert!(!fs::read(Social::sealed_path(&path)).unwrap().windows(6).any(|w| w == b"fav-fp"));
        assert!(Social::load(&path).unwrap().is_favorite("fav-fp"));

        fs::write(Social::sealed_path(&path), b"not sealed").unwrap();
        let locked = Social::load(&path).unwrap();
        assert!(locked.locked() && locked.favorites.is_empty());
        assert_eq!(locked.tor_proxy.as_deref(), Some("127.0.0.1:9150"));
        locked.save(&path).unwrap();
        assert_eq!(fs::read(Social::sealed_path(&path)).unwrap(), b"not sealed", "never overwritten while locked");

        Social::wipe(&path, None).unwrap();
        assert!(!path.exists() && !Social::sealed_path(&path).exists());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn vouches_and_verification_times_persist_and_stay_out_of_the_plain_file() {
        let path = temp_path("vouch");
        let mut social = Social::default();
        assert!(social.set_verified("alice-fp", true, 7));
        assert!(!social.set_verified("alice-fp", true, 9), "verifying again keeps the first stamp");
        social.verified.insert("legacy-fp".into());
        assert_eq!(social.verified_list(), [("alice-fp".to_string(), 7), ("legacy-fp".to_string(), 0)]);
        let now = 1_765_000_000_000;
        let verified = social.verified_list().into_iter().collect();
        assert!(social.vouch.record("carol-fp", "alice-fp", now, now, &verified));
        assert!(social.is_vouched("carol-fp", now));
        social.save(&path).unwrap();
        let loaded = Social::load(&path).unwrap();
        assert_eq!(loaded, social);
        if key_protect::Protection::current().persists_sealed() {
            assert!(!fs::read_to_string(&path).unwrap().contains("carol-fp"), "who vouches for whom is sealed");
        }
        let mut unverified = loaded;
        assert!(unverified.set_verified("alice-fp", false, now));
        assert!(!unverified.verified_at.contains_key("alice-fp"));
        assert!(!unverified.is_vouched("carol-fp", now), "the voucher's vouches lapse with it");
        Social::wipe(&path, None).unwrap();
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn contacts_need_an_npub_and_no_block() {
        let mut social = Social::default();
        assert!(social.upsert_contact("fp", "bob", "aa", None));
        assert!(social.reachable_contacts().is_empty(), "no npub yet");
        assert_eq!(social.npub_owner("npub1x"), None);
        social.upsert_contact("fp", "bob", "aa", Some("npub1x".into()));
        assert!(!social.upsert_contact("fp", "bob", "aa", None), "None keeps the npub");
        assert_eq!(social.reachable_contacts().len(), 1, "a learned route needs no favorite");
        assert_eq!(social.npub_owner("npub1x"), Some("fp"));
        assert_eq!(social.npub_of("fp"), Some("npub1x"));
        assert_eq!(social.npub_of("other"), None);
        assert_eq!(social.npub_owner("npub1y"), None);
        Social::set(&mut social.blocked, "fp", true);
        assert!(social.reachable_contacts().is_empty());
    }

    #[test]
    fn a_block_forgets_the_npub_and_refuses_a_new_one() {
        let mut social = Social::default();
        social.upsert_contact("fp", "bob", "aa", Some("npub1x".into()));
        social.upsert_contact("other", "carol", "bb", Some("npub1y".into()));
        assert!(social.set_blocked("fp", true));
        assert_eq!(social.contacts["fp"].npub, None, "the route is deleted");
        assert_eq!(social.contacts["other"].npub.as_deref(), Some("npub1y"), "only theirs");
        assert!(!social.set_blocked("fp", true), "nothing left to change");
        assert!(!social.upsert_contact("fp", "bob", "aa", Some("npub1x".into())), "not while blocked");
        assert!(social.set_blocked("fp", false));
        assert!(social.reachable_contacts().iter().all(|c| c.fingerprint != "fp"), "unblock does not restore it");
        assert!(social.upsert_contact("fp", "bob", "aa", Some("npub1x".into())), "a new route is stored");
        assert!(social.set_blocked("nobody", true), "a block without a contact still counts");
        social.upsert_contact("plain", "dan", "cc", None);
        assert!(social.set_blocked("plain", true), "a contact without an npub is still blocked");
        // A block saved by an older build, with the npub still stored.
        social.contacts.get_mut("plain").unwrap().npub = Some("npub1z".into());
        assert!(social.set_blocked("plain", true), "blocking again forgets it");
        assert_eq!(social.contacts["plain"].npub, None);
    }

    #[test]
    fn a_block_clears_the_favorite_both_ways() {
        let mut social = Social::default();
        Social::set(&mut social.favorites, "fp", true);
        Social::set(&mut social.favorited_by, "fp", true);
        Social::set(&mut social.favorites, "other", true);
        Social::set(&mut social.favorited_by, "other", true);
        assert!(social.set_blocked("fp", true));
        assert!(!social.is_favorite("fp") && !social.favorited_by.contains("fp"));
        assert!(social.is_favorite("other") && social.favorited_by.contains("other"), "only theirs");
        assert!(social.set_blocked("fp", false));
        assert!(!social.is_favorite("fp"), "unblock does not restore it");
        // Each clear alone counts as a change, so it gets saved.
        social.blocked.insert("fp".into());
        Social::set(&mut social.favorites, "fp", true);
        assert!(social.set_blocked("fp", true), "a legacy block that kept our favorite");
        Social::set(&mut social.favorited_by, "fp", true);
        assert!(social.set_blocked("fp", true), "a legacy block that kept theirs");
        assert!(social.set_blocked("fp", false));
        assert!(!social.set_blocked("fp", false), "unblocking twice changes nothing");
        // An unblock leaves favorites alone.
        Social::set(&mut social.favorites, "fp", true);
        social.set_blocked("fp", false);
        assert!(social.is_favorite("fp"));
    }
}
