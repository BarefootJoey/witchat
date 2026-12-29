//! Board posts and tombstones on disk, so notices outlive a restart until
//! their own expiry (iOS keeps `board/posts.json`). Each entry is the raw
//! signed packet, re-verified on load; a tombstone also keeps the deadline
//! its post set. The packets are public broadcasts, so the file is not
//! sealed. A panic wipe deletes it.

use crate::app_dirs;
use crate::notice::Notice;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use witchat_core::board::BoardEntry;
use witchat_core::MeshRouter;
use witchat_protocol::{hexutil, BoardPost};

#[derive(Serialize, Deserialize)]
struct Saved {
    packet: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retain_until: Option<u64>,
}

pub fn path() -> Option<PathBuf> {
    app_dirs::data_dir().map(|dir| dir.join("board").join("posts.json"))
}

/// A missing file is empty. One this writer cannot read is empty too, and
/// the caller replaces it.
pub fn read(path: &Path) -> Option<Vec<BoardEntry>> {
    let data = fs::read(path).ok()?;
    let saved: Vec<Saved> = match serde_json::from_slice(&data) {
        Ok(saved) => saved,
        Err(err) => {
            tracing::warn!(%err, "board: posts.json is not readable");
            return None;
        }
    };
    saved
        .into_iter()
        .map(|s| Some(BoardEntry { packet: hexutil::decode(&s.packet).ok()?, retain_until: s.retain_until }))
        .collect()
}

pub fn write(path: &Path, entries: &[BoardEntry]) -> Result<()> {
    if entries.is_empty() {
        return remove(path);
    }
    let saved: Vec<Saved> =
        entries.iter().map(|e| Saved { packet: hexutil::encode(&e.packet), retain_until: e.retain_until }).collect();
    crate::private_file::replace_synced(path, &serde_json::to_vec(&saved)?)
}

fn remove(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_file(path).with_context(|| format!("delete {}", path.display()))?;
    }
    Ok(())
}

/// Put the saved board back; rewrite the file when anything was dropped.
pub fn load_into(router: &mut MeshRouter) {
    let Some(path) = path() else { return };
    if !path.exists() {
        return;
    }
    let (entries, unreadable) = match read(&path) {
        Some(entries) => (entries, false),
        None => (Vec::new(), true),
    };
    let dropped = router.restore_board(entries) || unreadable;
    let held = router.sync_stats().held_boards;
    if held > 0 {
        tracing::info!(held, "board: restored posts and deletes");
    }
    if dropped {
        router.mark_board_dirty();
        flush(router);
    }
}

/// Posts as the UI's notice list. At launch the worker sends the restored
/// board this way: the same posts arriving again are duplicates and raise
/// no event, so without it they stay hidden until something changes.
pub fn notices(router: &MeshRouter, posts: &[BoardPost]) -> Vec<Notice> {
    posts.iter().map(|p| Notice::from_post(p, router.is_own_board_post(p))).collect()
}

/// Write the board when it changed since the last write.
pub fn flush(router: &mut MeshRouter) {
    let Some(entries) = router.take_board_archive() else { return };
    let Some(path) = path() else { return };
    if let Err(err) = write(&path, &entries) {
        tracing::warn!(%err, "board: could not save posts");
        router.mark_board_dirty();
    }
}

pub fn wipe() {
    if let Some(path) = path() {
        if let Err(err) = remove(&path) {
            tracing::warn!(%err, "board: could not delete posts");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use witchat_crypto::Identity;

    #[test]
    fn a_saved_board_round_trips_and_a_bad_file_reads_as_unreadable() {
        let dir = std::env::temp_dir().join(format!("witchat-board-{}", std::process::id()));
        let path = dir.join("posts.json");
        let mut alice = MeshRouter::new(Identity::generate("alice"));
        alice.post_board("kept across a restart", "", false, Duration::from_secs(3600)).unwrap();
        let entries = alice.take_board_archive().unwrap();
        write(&path, &entries).unwrap();
        assert_eq!(read(&path), Some(entries.clone()));

        let mut after = MeshRouter::new(Identity::generate("alice"));
        assert!(!after.restore_board(read(&path).unwrap()));
        assert_eq!(after.board_posts()[0].content, "kept across a restart");
        let shown = notices(&after, &after.board_posts());
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].content, "kept across a restart");
        assert!(!shown[0].own, "another key's post cannot be deleted here");
        assert!(notices(&alice, &alice.board_posts())[0].own, "our own post can");

        fs::write(&path, b"not json").unwrap();
        assert_eq!(read(&path), None);
        write(&path, &[]).unwrap();
        assert!(!path.exists(), "an empty board leaves no file");
        fs::remove_dir_all(&dir).ok();
    }
}
