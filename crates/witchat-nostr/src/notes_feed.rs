//! The notes one cell's feed holds, as iOS `LocationNotesManager` keeps
//! them: newest first, deduplicated, author-checked deletes (also for a
//! delete that arrives before its note, which relay backfill does), NIP-40
//! expiry, and caps so a relay cannot grow it without bound.

use crate::bounded_set::BoundedSet;
use crate::notes::{LocationNote, NoteEvent};
use std::collections::{HashMap, HashSet, VecDeque};

/// iOS `maxNotesInMemory`.
pub const MAX_NOTES: usize = 500;
/// iOS `maxTrackedDeletions`, for retracted ids and early deletes alike.
const MAX_TRACKED_DELETIONS: usize = 2_000;
/// iOS keeps at most this many deleters waiting on one unseen target.
const MAX_PENDING_DELETERS: usize = 8;

#[derive(Default)]
pub struct NotesFeed {
    notes: Vec<LocationNote>,
    /// Note and reply ids already read, so a replay is not read twice.
    seen: HashSet<String>,
    deleted: BoundedSet<String, MAX_TRACKED_DELETIONS>,
    /// Deletes whose target has not arrived: target id to deleter keys.
    pending: HashMap<String, HashSet<String>>,
    pending_order: VecDeque<String>,
}

impl NotesFeed {
    /// Newest first.
    pub fn notes(&self) -> &[LocationNote] {
        &self.notes
    }

    /// Applies one event; true when the visible list changed.
    pub fn ingest(&mut self, event: NoteEvent) -> bool {
        match event {
            NoteEvent::Note(note) => self.add(note),
            NoteEvent::Reply { id } => {
                self.remember(id);
                false
            }
            NoteEvent::Deletion { pubkey, targets } => {
                let mut changed = false;
                for target in targets {
                    changed |= self.delete(&pubkey, target);
                }
                changed
            }
        }
    }

    /// Our own note, shown at once; the relay echo is then a duplicate.
    pub fn echo(&mut self, note: LocationNote) -> bool {
        self.add(note)
    }

    /// Drops a note we deleted (or whose bridged board post we deleted), so
    /// a replay cannot bring it back before relays honor the delete.
    pub fn retract(&mut self, id: &str) -> bool {
        let id = id.to_ascii_lowercase();
        self.deleted.insert(id.clone());
        let before = self.notes.len();
        self.notes.retain(|n| n.id != id);
        self.notes.len() != before
    }

    /// Drops notes whose NIP-40 expiry has passed. Their ids stay seen.
    pub fn prune_expired(&mut self, now_secs: u64) -> bool {
        let before = self.notes.len();
        self.notes.retain(|n| n.expires_at.is_none_or(|at| at > now_secs));
        self.notes.len() != before
    }

    fn add(&mut self, note: LocationNote) -> bool {
        if self.seen.contains(&note.id) || self.deleted.contains(&note.id) {
            return false;
        }
        if self.pending.get(&note.id).is_some_and(|deleters| deleters.contains(&note.pubkey)) {
            self.pending.remove(&note.id);
            self.deleted.insert(note.id);
            return false;
        }
        self.remember(note.id.clone());
        let at = self.notes.partition_point(|n| n.created_at >= note.created_at);
        self.notes.insert(at, note);
        self.notes.truncate(MAX_NOTES);
        true
    }

    fn delete(&mut self, deleter: &str, target: String) -> bool {
        if let Some(at) = self.notes.iter().position(|n| n.id == target) {
            if self.notes[at].pubkey != deleter {
                return false;
            }
            self.notes.remove(at);
            self.deleted.insert(target);
            return true;
        }
        if !self.seen.contains(&target) {
            self.add_pending(target, deleter);
        }
        false
    }

    fn add_pending(&mut self, target: String, deleter: &str) {
        let deleters = match self.pending.get_mut(&target) {
            Some(deleters) => deleters,
            None => {
                if self.pending_order.len() >= MAX_TRACKED_DELETIONS {
                    if let Some(oldest) = self.pending_order.pop_front() {
                        self.pending.remove(&oldest);
                    }
                }
                self.pending_order.push_back(target.clone());
                self.pending.entry(target).or_default()
            }
        };
        if deleters.len() < MAX_PENDING_DELETERS || deleters.contains(deleter) {
            deleters.insert(deleter.to_string());
        }
    }

    /// iOS `recordNoteID`: past four times the note cap, forget all but the
    /// ids still visible.
    fn remember(&mut self, id: String) {
        self.seen.insert(id);
        if self.seen.len() > MAX_NOTES * 4 {
            self.seen = self.notes.iter().map(|n| n.id.clone()).collect();
        }
    }
}

#[cfg(test)]
#[path = "notes_feed_tests.rs"]
mod tests;
