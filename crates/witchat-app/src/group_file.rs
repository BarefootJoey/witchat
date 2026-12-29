//! Our groups, their keys and owed deliveries, kept across restarts in one
//! sealed file. iOS keeps group keys in the Keychain; without an OS keystore
//! groups stay off (no bit 3, invites ignored), since a key kept in the
//! clear on disk would outlive any removal.

use crate::{app_dirs, key_protect};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use witchat_core::group::{GroupBook, StoredGroups};
use witchat_core::MeshRouter;
use zeroize::Zeroizing;

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    groups: StoredGroups,
    /// Group id (hex) to key (hex).
    #[serde(default)]
    keys: BTreeMap<String, String>,
}

pub struct GroupFile {
    path: Option<PathBuf>,
}

impl GroupFile {
    pub fn open_default() -> Self {
        let path = app_dirs::data_local_dir().map(|d| d.join("groups.sealed"));
        Self { path: path.filter(|_| key_protect::Protection::current().persists_sealed()) }
    }

    /// Turn groups on with what was kept, or leave them off without a
    /// keystore. An unreadable file is removed: nothing could open it again.
    pub fn load_into(&self, router: &mut MeshRouter) {
        let Some(path) = &self.path else {
            tracing::info!("groups: off (no OS keystore to keep group keys)");
            return;
        };
        let saved = read(path).unwrap_or_else(|| {
            tracing::warn!("groups: sealed file unreadable; discarding it");
            let _ = fs::remove_file(path);
            Saved::default()
        });
        let book = GroupBook::from_stored(&saved.groups, &saved.keys);
        tracing::info!(groups = book.groups().len(), "groups: on");
        router.enable_groups(book);
    }

    /// Called on every `MeshEvent::Groups`, which the core sends only when
    /// groups, keys or owed deliveries changed.
    pub fn save(&self, book: &GroupBook) {
        let Some(path) = &self.path else { return };
        let saved = Saved { groups: book.to_stored(), keys: book.stored_keys() };
        if let Err(err) = write(path, &saved) {
            tracing::warn!(error = %err, "groups: could not save");
        }
    }

    /// Panic wipe.
    pub fn clear(&self) {
        if let Some(path) = &self.path {
            let _ = fs::remove_file(path);
        }
    }
}

/// `None` when the file exists but cannot be opened; an absent file is empty.
fn read(path: &Path) -> Option<Saved> {
    let sealed = match fs::read(path) {
        Ok(sealed) => sealed,
        Err(_) => return Some(Saved::default()),
    };
    let plain = Zeroizing::new(key_protect::unprotect(&sealed).ok()?);
    serde_json::from_slice(&plain).ok()
}

fn write(path: &Path, saved: &Saved) -> anyhow::Result<()> {
    let plain = Zeroizing::new(serde_json::to_vec(saved)?);
    let sealed = key_protect::protect(&plain)?;
    crate::private_file::replace(path, &sealed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use witchat_crypto::Identity;

    #[test]
    fn without_a_keystore_groups_stay_off() {
        let mut router = MeshRouter::new(Identity::generate("me"));
        GroupFile { path: None }.load_into(&mut router);
        assert!(!router.groups_enabled());
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn groups_and_keys_survive_a_restart_sealed() {
        if !key_protect::Protection::current().persists_sealed() {
            return;
        }
        let path = std::env::temp_dir().join(format!("witchat-groups-{}.sealed", uuid::Uuid::new_v4()));
        let file = GroupFile { path: Some(path.clone()) };
        let stored = Identity::generate("me").to_json().unwrap();
        let identity = || Identity::from_stored(&stored).unwrap();
        let mut router = MeshRouter::new(identity());
        file.load_into(&mut router);
        assert!(router.groups_enabled(), "a missing file is an empty book");
        let (gid, _) = router.create_group("crew").unwrap();
        file.save(router.group_book());
        let raw = fs::read(&path).unwrap();
        assert!(!raw.windows(4).any(|w| w == b"crew"), "sealed, not plain JSON");

        let mut restarted = MeshRouter::new(identity());
        file.load_into(&mut restarted);
        assert_eq!(restarted.group_book().group(&gid).map(|g| g.name.as_str()), Some("crew"));
        assert_eq!(restarted.group_book().key(&gid), router.group_book().key(&gid));

        fs::write(&path, b"garbage").unwrap();
        let mut fresh = MeshRouter::new(identity());
        file.load_into(&mut fresh);
        assert!(fresh.groups_enabled() && fresh.group_book().groups().is_empty());
        assert!(!path.exists(), "unreadable files are discarded");
        file.clear();
    }
}
