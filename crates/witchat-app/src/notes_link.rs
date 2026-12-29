//! Worker side of location notes (iOS `LocationNotesManager` and the
//! `BoardManager` Nostr bridge): one task that holds the open cell's feed,
//! posts and deletes our notes, and publishes the Nostr copy of a geohash
//! board post so people online see it, retracting it with the post.
//!
//! Relay round trips run in spawned tasks, so a slow relay never holds the
//! feed or the mesh loop.

use crate::mesh_worker::UiEvent;
use crate::notice::{bridged_copy, NoteRow, Notice};
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use witchat_nostr::{derive_geo_keys, FeedItem, LocationNote, NewNote, NotesChannel, NotesFeed, Transport};
use witchat_protocol::hexutil;
use witchat_protocol::BoardPost;

/// How long a one-shot connection (a bridged copy for a cell that is not
/// open) waits for a relay.
const CONNECT_WAIT: Duration = Duration::from_secs(20);
/// iOS re-checks NIP-40 expiry every minute while notes expire.
const PRUNE_EVERY: Duration = Duration::from_secs(60);

pub enum NotesCmd {
    /// Read this cell and its neighbors; replaces the open cell.
    Open(String),
    Close,
    /// A note in the open cell; `expires_at` is NIP-40 Unix seconds.
    Post {
        content: String,
        nickname: String,
        expires_at: Option<u64>,
    },
    /// NIP-09 delete of one of our notes in the open cell.
    Delete(String),
    /// Publish the Nostr copy of our geohash board post.
    Bridge(BoardPost),
    /// Retract the Nostr copy of our deleted geohash board post.
    Unbridge(Notice),
    Transport(Transport),
}

/// The handle the worker keeps. Dropping it ends the task.
pub struct NotesLink {
    tx: UnboundedSender<NotesCmd>,
}

impl NotesLink {
    pub fn spawn(seed: [u8; 32], transport: Transport, evt_tx: Sender<UiEvent>) -> Self {
        let (tx, rx) = unbounded_channel();
        tokio::spawn(run(Actor::new(seed, transport, evt_tx), rx));
        Self { tx }
    }

    pub fn send(&self, cmd: NotesCmd) {
        if self.tx.send(cmd).is_err() {
            tracing::warn!("notes: task is gone");
        }
    }
}

/// Results of relay round trips, back to the task.
enum Done {
    Posted { cell: String, note: LocationNote },
    Bridged { post_id: String, cell: String, note: LocationNote },
}

struct Open {
    cell: String,
    channel: Arc<NotesChannel>,
    feed: NotesFeed,
    rx: UnboundedReceiver<FeedItem>,
    own: String,
    loaded: bool,
}

struct Actor {
    seed: [u8; 32],
    transport: Transport,
    evt_tx: Sender<UiEvent>,
    open: Option<Open>,
    /// Bridged copies by board post id: event id and cell. In memory only,
    /// as iOS; after a restart the copy is found among our own notes.
    bridged: HashMap<String, (String, String)>,
    done_tx: UnboundedSender<Done>,
    done_rx: UnboundedReceiver<Done>,
}

async fn run(mut actor: Actor, mut cmds: UnboundedReceiver<NotesCmd>) {
    let mut prune = tokio::time::interval(PRUNE_EVERY);
    loop {
        tokio::select! {
            cmd = cmds.recv() => match cmd {
                Some(cmd) => actor.handle(cmd).await,
                None => break,
            },
            Some(done) = actor.done_rx.recv() => actor.on_done(done),
            item = next_item(&mut actor.open) => match item {
                Some(item) => actor.on_item(item),
                None => actor.close(),
            },
            _ = prune.tick() => actor.prune(),
        }
    }
    actor.close();
}

async fn next_item(open: &mut Option<Open>) -> Option<FeedItem> {
    match open {
        Some(open) => open.rx.recv().await,
        None => std::future::pending().await,
    }
}

fn now_secs() -> u64 {
    witchat_protocol::packet::now_millis() / 1000
}

impl Actor {
    fn new(seed: [u8; 32], transport: Transport, evt_tx: Sender<UiEvent>) -> Self {
        let (done_tx, done_rx) = unbounded_channel();
        Self { seed, transport, evt_tx, open: None, bridged: HashMap::new(), done_tx, done_rx }
    }

    async fn handle(&mut self, cmd: NotesCmd) {
        match cmd {
            NotesCmd::Open(cell) => self.open(&cell).await,
            NotesCmd::Close => self.close(),
            NotesCmd::Post { content, nickname, expires_at } => self.post(content, nickname, expires_at),
            NotesCmd::Delete(id) => self.delete(&id),
            NotesCmd::Bridge(post) => self.bridge(post).await,
            NotesCmd::Unbridge(post) => self.unbridge(&post),
            NotesCmd::Transport(transport) => {
                self.transport = transport;
                if let Some(cell) = self.open.as_ref().map(|o| o.cell.clone()) {
                    self.close();
                    self.open(&cell).await;
                }
            }
        }
    }

    async fn open(&mut self, cell: &str) {
        if self.open.as_ref().is_some_and(|o| o.cell == cell) {
            self.emit();
            return;
        }
        self.close();
        let keys = derive_geo_keys(&self.seed, cell);
        let own = keys.public_key().to_hex();
        let channel = match NotesChannel::open(cell, keys, self.transport).await {
            Ok(channel) => Arc::new(channel),
            Err(err) => return self.error(format!("location notes: {err}")),
        };
        let rx = match channel.subscribe(now_secs).await {
            Ok(rx) => rx,
            Err(err) => return self.error(format!("location notes: {err}")),
        };
        tracing::info!(%cell, "notes: reading");
        let cell = cell.to_string();
        self.open = Some(Open { cell, channel, feed: NotesFeed::default(), rx, own, loaded: false });
        self.emit();
    }

    fn close(&mut self) {
        if let Some(open) = self.open.take() {
            tracing::info!(cell = %open.cell, "notes: closed");
            disconnect(open.channel);
        }
    }

    fn on_item(&mut self, item: FeedItem) {
        let Some(open) = self.open.as_mut() else { return };
        let changed = match item {
            FeedItem::Event(event) => open.feed.ingest(event),
            FeedItem::Loaded => !std::mem::replace(&mut open.loaded, true),
        };
        if changed {
            self.emit();
        }
    }

    fn on_done(&mut self, done: Done) {
        let (cell, note) = match done {
            Done::Posted { cell, note } => (cell, note),
            Done::Bridged { post_id, cell, note } => {
                self.bridged.insert(post_id, (note.id.clone(), cell.clone()));
                (cell, note)
            }
        };
        if let Some(open) = self.open.as_mut().filter(|o| o.cell == cell) {
            if open.feed.echo(note) {
                self.emit();
            }
        }
    }

    fn prune(&mut self) {
        if self.open.as_mut().is_some_and(|o| o.feed.prune_expired(now_secs())) {
            self.emit();
        }
    }

    fn post(&mut self, content: String, nickname: String, expires_at: Option<u64>) {
        let Some(open) = &self.open else {
            return self.error("location notes are not open".into());
        };
        let (channel, cell, done, errors) =
            (open.channel.clone(), open.cell.clone(), self.done_tx.clone(), self.evt_tx.clone());
        tokio::spawn(async move {
            let new = NewNote { content: &content, nickname: &nickname, expires_at, urgent: false, teleported: false };
            match channel.post(new, now_secs()).await {
                Ok((note, sent)) => {
                    tracing::info!(accepted = sent.accepted.len(), refused = sent.refused.len(), "notes: posted");
                    let _ = done.send(Done::Posted { cell, note });
                }
                Err(err) => {
                    let _ = errors.send(UiEvent::Error(format!("location note not posted: {err}")));
                }
            }
        });
    }

    fn delete(&mut self, id: &str) {
        let Some(open) = self.open.as_mut() else { return };
        let Some(note) = open.feed.notes().iter().find(|n| n.id == id && n.pubkey == open.own).cloned() else {
            return self.error("only your own notes can be deleted".into());
        };
        open.feed.retract(&note.id);
        spawn_delete(open.channel.clone(), note.id, note.geohash, self.evt_tx.clone());
        self.emit();
    }

    /// iOS `BoardManager.createPost`: the copy expires with the post (NIP-40
    /// from its expiry, whole seconds) and carries `t=urgent` if it is.
    async fn bridge(&mut self, post: BoardPost) {
        if post.geohash.is_empty() {
            return;
        }
        let channel = match self.channel_for(&post.geohash, "notice not copied to Nostr").await {
            Some(channel) => channel,
            None => return,
        };
        let (done, errors) = (self.done_tx.clone(), self.evt_tx.clone());
        tokio::spawn(async move {
            if !channel.wait_connected(CONNECT_WAIT).await {
                tracing::info!(cell = %post.geohash, "notes: no relay for the bridged copy");
                return disconnect(channel);
            }
            let new = NewNote {
                content: &post.content,
                nickname: &post.nickname,
                expires_at: Some(post.expires_at / 1000),
                urgent: post.is_urgent(),
                teleported: false,
            };
            match channel.post(new, now_secs()).await {
                Ok((note, _)) => {
                    let post_id = hexutil::encode(&post.post_id);
                    tracing::info!(cell = %post.geohash, "notes: board post bridged");
                    let _ = done.send(Done::Bridged { post_id, cell: post.geohash.clone(), note });
                }
                Err(err) => {
                    let _ = errors.send(UiEvent::Error(format!("notice not copied to Nostr: {err}")));
                }
            }
            disconnect(channel);
        });
    }

    /// iOS `BoardManager.deletePost`: the exact copy when we published it
    /// this run, otherwise a search among our own notes in the open cell.
    fn unbridge(&mut self, post: &Notice) {
        if post.geohash.is_empty() {
            return;
        }
        let target = match self.bridged.remove(&post.id) {
            Some((event_id, _)) => Some(event_id),
            None => self
                .open
                .as_ref()
                .filter(|o| o.cell == post.geohash)
                .and_then(|o| copy_in_feed(post, o.feed.notes(), &o.own)),
        };
        let Some(event_id) = target else {
            tracing::info!("notes: no Nostr copy found for the deleted notice");
            return;
        };
        let geohash = post.geohash.clone();
        if let Some(open) = self.open.as_mut().filter(|o| o.cell == geohash) {
            open.feed.retract(&event_id);
            spawn_delete(open.channel.clone(), event_id, geohash, self.evt_tx.clone());
            self.emit();
            return;
        }
        let (seed, transport, errors) = (self.seed, self.transport, self.evt_tx.clone());
        tokio::spawn(async move {
            let Ok(channel) = NotesChannel::open(&geohash, derive_geo_keys(&seed, &geohash), transport).await else {
                return;
            };
            let channel = Arc::new(channel);
            if channel.wait_connected(CONNECT_WAIT).await {
                spawn_delete(channel, event_id, geohash, errors);
            } else {
                disconnect(channel);
            }
        });
    }

    /// The open connection for `cell`, or a new one the caller disconnects.
    /// A failure is reported under `failure`.
    async fn channel_for(&self, cell: &str, failure: &str) -> Option<Arc<NotesChannel>> {
        if let Some(open) = self.open.as_ref().filter(|o| o.cell == cell) {
            return Some(open.channel.clone());
        }
        match NotesChannel::open(cell, derive_geo_keys(&self.seed, cell), self.transport).await {
            Ok(channel) => Some(Arc::new(channel)),
            Err(err) => {
                self.error(format!("{failure}: {err}"));
                None
            }
        }
    }

    fn emit(&self) {
        let Some(open) = &self.open else { return };
        let notes =
            open.feed.notes().iter().map(|note| NoteRow { own: note.pubkey == open.own, note: note.clone() }).collect();
        let _ = self.evt_tx.send(UiEvent::LocationNotes { cell: open.cell.clone(), notes, loaded: open.loaded });
    }

    fn error(&self, text: String) {
        tracing::warn!(%text, "notes");
        let _ = self.evt_tx.send(UiEvent::Error(text));
    }
}

/// The Nostr copy of `post` among the notes `own` signed (iOS searches
/// only our own notes: someone else's same text is not ours to retract).
fn copy_in_feed(post: &Notice, notes: &[LocationNote], own: &str) -> Option<String> {
    let mine: Vec<LocationNote> = notes.iter().filter(|n| n.pubkey == own).cloned().collect();
    bridged_copy(post, &mine).map(|n| n.id.clone())
}

fn spawn_delete(channel: Arc<NotesChannel>, event_id: String, geohash: String, errors: Sender<UiEvent>) {
    tokio::spawn(async move {
        if let Err(err) = channel.delete(&event_id, &geohash).await {
            let _ = errors.send(UiEvent::Error(format!("note delete not sent: {err}")));
        }
        disconnect(channel);
    });
}

/// Disconnects once the last holder lets go; the open feed keeps its own.
fn disconnect(channel: Arc<NotesChannel>) {
    if let Ok(channel) = Arc::try_unwrap(channel) {
        tokio::spawn(channel.disconnect());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_copy_is_retracted() {
        let post = Notice {
            id: "00".repeat(16),
            geohash: "dqcjqcpe".into(),
            content: "soup at noon".into(),
            nickname: "ana".into(),
            created_at: 1_700_000_000_000,
            expires_at: 1_700_003_600_000,
            urgent: false,
            own: true,
        };
        let copy = |id: &str, pubkey: &str| LocationNote {
            id: id.into(),
            pubkey: pubkey.into(),
            content: post.content.clone(),
            created_at: 1_700_000_000,
            nickname: Some("ana".into()),
            geohash: post.geohash.clone(),
            expires_at: Some(1_700_003_600),
            teleported: false,
        };
        let notes = [copy("theirs", "bb"), copy("mine", "aa")];
        assert_eq!(copy_in_feed(&post, &notes, "aa").as_deref(), Some("mine"));
        assert_eq!(copy_in_feed(&post, &notes[..1], "aa"), None, "a stranger's identical note stays");
    }
}
