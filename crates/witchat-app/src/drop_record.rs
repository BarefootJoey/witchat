//! The bridge courier's dedup record, kept across restarts (iOS
//! `BridgeDropDedupStore`): which of our drops a relay took and which
//! fetched drops were handled, for the day relays hold them. Sealed like
//! the carried mail; with no OS keystore it lives in memory only.

use crate::{app_dirs, key_protect};
use std::fs;
use std::path::{Path, PathBuf};
use witchat_nostr::bridge_courier::Snapshot;

pub struct DropRecordFile {
    path: Option<PathBuf>,
}

impl DropRecordFile {
    pub fn open_default() -> Self {
        let path = app_dirs::data_local_dir().map(|d| d.join("bridge_drops.sealed"));
        Self { path: path.filter(|_| key_protect::Protection::current().persists_sealed()) }
    }

    /// An unreadable file is removed: nothing could ever open it again.
    pub fn load(&self) -> Snapshot {
        let Some(path) = &self.path else { return Snapshot::default() };
        let Ok(sealed) = fs::read(path) else { return Snapshot::default() };
        let parsed = key_protect::unprotect(&sealed).ok().and_then(|plain| serde_json::from_slice(&plain).ok());
        parsed.unwrap_or_else(|| {
            tracing::warn!("bridge courier: sealed record unreadable; discarding it");
            let _ = fs::remove_file(path);
            Snapshot::default()
        })
    }

    pub fn save(&self, record: &Snapshot) {
        let Some(path) = &self.path else { return };
        if let Err(err) = write(path, record) {
            tracing::warn!(error = %err, "bridge courier: could not save the record");
        }
    }

    /// Panic wipe.
    pub fn clear(&self) {
        if let Some(path) = &self.path {
            let _ = fs::remove_file(path);
        }
    }
}

fn write(path: &Path, record: &Snapshot) -> anyhow::Result<()> {
    if record.published.is_empty() && record.seen.is_empty() {
        let _ = fs::remove_file(path);
        return Ok(());
    }
    let sealed = key_protect::protect(&serde_json::to_vec(record)?)?;
    crate::private_file::replace(path, &sealed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn survives_a_restart_sealed_and_an_empty_record_leaves_no_file() {
        if !key_protect::Protection::current().persists_sealed() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("witchat-drops-{}", std::process::id()));
        let file = DropRecordFile { path: Some(dir.join("bridge_drops.sealed")) };
        let mut record = Snapshot::default();
        record.published.insert("v2:abc".into(), 5);
        record.seen.insert("e1".into(), 6);
        file.save(&record);
        assert_eq!(file.load(), record);
        file.save(&Snapshot::default());
        assert!(!dir.join("bridge_drops.sealed").exists());
        file.save(&record);
        file.clear();
        assert_eq!(file.load(), Snapshot::default());
        let _ = fs::remove_dir_all(dir);
    }
}
