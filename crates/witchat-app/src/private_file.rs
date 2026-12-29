//! Private profile and media writes. Windows inherits the containing folder's
//! ACL. On Unix request owner-only access at creation, before writing a byte.

use anyhow::{Context, Result};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use uuid::Uuid;

pub fn create_dir_all(dir: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.recursive(true).create(dir)
}

/// Received files and recordings must never replace a file with the same name.
pub fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_fresh(path, bytes, false)
}

fn write_fresh(path: &Path, bytes: &[u8], sync: bool) -> io::Result<()> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.write(true).create_new(true).open(path)?;
    let result = file.write_all(bytes).and_then(|()| if sync { file.sync_all() } else { Ok(()) });
    drop(file);
    if result.is_err() {
        cleanup(path);
    }
    result
}

pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    replace_inner(path, bytes, false)
}

/// Flush keys and durable archives to disk before publishing the new file.
pub fn replace_synced(path: &Path, bytes: &[u8]) -> Result<()> {
    replace_inner(path, bytes, true)
}

fn replace_inner(path: &Path, bytes: &[u8], sync: bool) -> Result<()> {
    let parent = path.parent().context("missing parent directory")?;
    create_dir_all(parent)?;
    // A sibling keeps rename on one filesystem. Never reuse a stale temporary
    // file or delete the last good copy if the replacement fails.
    let tmp = parent.join(format!(".witchat-{}.tmp", Uuid::new_v4()));
    write_fresh(&tmp, bytes, sync)?;
    if let Err(err) = fs::rename(&tmp, path) {
        cleanup(&tmp);
        return Err(err).with_context(|| format!("replace {}", path.display()));
    }
    Ok(())
}

fn cleanup(path: &Path) {
    if let Err(err) = fs::remove_file(path) {
        tracing::warn!(%err, "could not remove unfinished file");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch() -> PathBuf {
        std::env::temp_dir().join(format!("witchat-write-{}", Uuid::new_v4()))
    }

    #[test]
    fn replaces_only_the_destination_and_never_reuses_old_temporary_files() {
        let dir = scratch();
        let path = dir.join("state.json");
        let stale = dir.join("state.json.tmp");
        replace(&path, b"old").unwrap();
        fs::write(&stale, b"unrelated").unwrap();
        replace_synced(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read(&stale).unwrap(), b"unrelated");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_replace_cleans_up_only_its_own_file() {
        let dir = scratch();
        let path = dir.join("occupied");
        create_dir_all(&path).unwrap();
        assert!(replace(&path, b"pending").is_err());
        assert!(path.is_dir());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn media_collisions_leave_existing_contents_intact() {
        let path = scratch();
        write_new(&path, b"first").unwrap();
        assert_eq!(write_new(&path, b"second").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"first");
        fs::remove_file(path).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_sharing_violation_preserves_the_previous_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = scratch();
        let path = dir.join("settings.json");
        replace(&path, b"previous").unwrap();
        let held = OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        assert!(replace_synced(&path, b"replacement").is_err());
        drop(held);
        assert_eq!(fs::read(&path).unwrap(), b"previous");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn new_directories_media_and_replacements_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch();
        let path = dir.join("state");
        let media = dir.join("media");
        replace(&path, b"first").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        replace_synced(&path, b"second").unwrap();
        write_new(&media, b"note").unwrap();
        for entry in [&dir, &path, &media] {
            assert_eq!(fs::metadata(entry).unwrap().permissions().mode() & 0o077, 0);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
