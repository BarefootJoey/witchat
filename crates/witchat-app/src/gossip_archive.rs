//! The public-message sync store on disk. Same layout the official app
//! writes (`BGMA`, then a count, then each raw packet), under the same
//! name, in this profile's `sync` folder. The packets are already public
//! broadcasts, so the file is not sealed. Group messages are held for sync
//! in memory only (upstream #2320); one an older build saved is dropped on
//! load and the file rewritten. A panic wipe deletes it.

use crate::app_dirs;
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use witchat_core::MeshRouter;
use witchat_protocol::Packet;

const MAGIC: u32 = 0x4247_4D41;

pub fn path() -> Option<PathBuf> {
    app_dirs::data_dir().map(|dir| dir.join("sync").join("public-messages.json"))
}

/// Read a launch archive. A missing file is empty. A file this writer did
/// not produce is empty too, and the caller replaces it.
pub fn read(path: &Path) -> Vec<Vec<u8>> {
    let Ok(data) = fs::read(path) else {
        return Vec::new();
    };
    match decode(&data) {
        Some(packets) => packets,
        None => {
            if !data.is_empty() {
                tracing::warn!("gossip cache: public-messages.json is not a readable archive");
            }
            Vec::new()
        }
    }
}

pub fn write(path: &Path, packets: &[Vec<u8>]) -> Result<()> {
    if packets.is_empty() {
        return remove(path);
    }
    crate::private_file::replace_synced(path, &encode(packets))
}

pub fn remove(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_file(path).with_context(|| format!("delete {}", path.display()))?;
    }
    Ok(())
}

/// Put the saved store back. A packet that no longer belongs is dropped and
/// the file is rewritten.
pub fn load_into(router: &mut MeshRouter) {
    let Some(path) = path() else { return };
    if !path.exists() {
        return;
    }
    let raw = read(&path);
    let mut dropped = raw.iter().any(|bytes| Packet::decode(bytes).is_none());
    let packets = raw.into_iter().filter_map(|bytes| Packet::decode(&bytes)).collect();
    dropped |= router.restore_public_messages(packets);
    let held = router.sync_stats().held_messages;
    if held > 0 {
        tracing::info!(public = held, "gossip cache: restored public messages");
    }
    if dropped {
        router.mark_public_dirty();
        flush(router);
    }
}

/// Write the store when it has changed since the last write.
pub fn flush(router: &mut MeshRouter) {
    let Some(packets) = router.take_public_archive() else { return };
    let Some(path) = path() else { return };
    if let Err(err) = write(&path, &packets) {
        tracing::warn!(%err, "gossip cache: could not save public messages");
        router.mark_public_dirty();
    }
}

pub fn wipe() {
    if let Some(path) = path() {
        if let Err(err) = remove(&path) {
            tracing::warn!(%err, "gossip cache: could not delete public messages");
        }
    }
}

fn encode(packets: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC.to_be_bytes());
    out.extend_from_slice(&(packets.len() as u32).to_be_bytes());
    for packet in packets {
        out.extend_from_slice(&(packet.len() as u32).to_be_bytes());
        out.extend_from_slice(packet);
    }
    out
}

fn decode(data: &[u8]) -> Option<Vec<Vec<u8>>> {
    if data.is_empty() {
        return Some(Vec::new());
    }
    if data.len() < 8 {
        return None;
    }
    let magic = u32::from_be_bytes(data[0..4].try_into().ok()?);
    if magic != MAGIC {
        return None;
    }
    let count = u32::from_be_bytes(data[4..8].try_into().ok()?) as usize;
    if count > (data.len() - 8) / 4 {
        return None;
    }
    let mut packets = Vec::with_capacity(count);
    let mut offset = 8;
    for _ in 0..count {
        if offset + 4 > data.len() {
            return None;
        }
        let len = u32::from_be_bytes(data[offset..offset + 4].try_into().ok()?) as usize;
        offset += 4;
        if offset + len > data.len() {
            return None;
        }
        packets.push(data[offset..offset + len].to_vec());
        offset += len;
    }
    (offset == data.len()).then_some(packets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use witchat_crypto::{sign_packet, Identity};
    use witchat_protocol::{MessageType, Packet};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("witchat-gossip-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn round_trip_empty_file_and_a_short_file() {
        let dir = scratch("round");
        let path = dir.join("public-messages.json");
        write(&path, &[vec![1, 2, 3, 4], vec![9]]).unwrap();
        assert_eq!(read(&path), vec![vec![1, 2, 3, 4], vec![9]]);
        write(&path, &[]).unwrap();
        assert!(!path.exists());
        fs::write(&path, [0x42, 0x47, 0x4d, 0x41, 0, 0, 0, 1]).unwrap();
        assert!(read(&path).is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_saved_store_reloads_the_fresh_message_only() {
        let dir = scratch("reload");
        let path = dir.join("public-messages.json");
        let alice = MeshRouter::new(Identity::generate("alice"));
        let now = witchat_protocol::packet::now_millis();
        let mut fresh = Packet::new(MessageType::Message as u8, alice.identity.sender_id(), b"fresh".to_vec());
        fresh.timestamp = now - 60_000;
        sign_packet(&mut fresh, alice.identity.signing_key());
        let mut stale = Packet::new(MessageType::Message as u8, alice.identity.sender_id(), b"stale".to_vec());
        stale.timestamp = now - 6 * 60 * 60 * 1000 - 1;
        sign_packet(&mut stale, alice.identity.signing_key());
        let bytes = [fresh.encode(false).unwrap(), stale.encode(false).unwrap()];
        write(&path, &bytes).unwrap();

        let mut restarted = MeshRouter::new(Identity::generate("restarted"));
        let packets = read(&path).into_iter().filter_map(|bytes| Packet::decode(&bytes)).collect();
        assert!(restarted.restore_public_messages(packets));
        assert_eq!(restarted.sync_stats().held_messages, 1);
        let _ = fs::remove_dir_all(dir);
    }
}
