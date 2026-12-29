//! The notices geo tab in the worker: board posts with a geohash go out on
//! the mesh here (the router signs them) and the notes task copies them to
//! Nostr, as iOS `NoticesView.send` and `BoardManager`. Notes that stay
//! until deleted go to Nostr only.

use crate::commands::NotesCommand;
use crate::mesh_worker::{UiEvent, Worker};
use crate::notes_link::NotesCmd;
use crate::notice::Notice;
use witchat_protocol::board::POST_ID_LEN;
use witchat_protocol::{hexutil, BoardWire};

impl Worker {
    pub(crate) fn handle_notes(&mut self, cmd: NotesCommand) {
        match cmd {
            NotesCommand::Open(cell) => self.geo.notes.send(NotesCmd::Open(cell)),
            NotesCommand::Close => self.geo.notes.send(NotesCmd::Close),
            NotesCommand::Post { cell: _, content, lifetime: None } => {
                let nickname = self.router.identity.nickname.clone();
                self.geo.notes.send(NotesCmd::Post { content, nickname, expires_at: None });
            }
            NotesCommand::Post { cell, content, lifetime: Some(lifetime) } => {
                // iOS: urgency is a mesh-tab choice; geo posts are never urgent.
                let sent = self.router.post_board(&content, &cell, false, lifetime);
                let post = sent.as_ref().ok().and_then(|(packet, _)| match BoardWire::decode(&packet.payload) {
                    Some(BoardWire::Post(post)) => Some(post),
                    _ => None,
                });
                self.send_notice(sent);
                if let Some(post) = post {
                    self.geo.notes.send(NotesCmd::Bridge(post));
                }
            }
            NotesCommand::Delete(id) if id.len() == POST_ID_LEN * 2 => self.delete_geo_notice(&id),
            NotesCommand::Delete(id) => self.geo.notes.send(NotesCmd::Delete(id)),
        }
    }

    /// A board post's tombstone, then its Nostr copy.
    fn delete_geo_notice(&mut self, id: &str) {
        let Some(post_id) = hexutil::decode(id).ok().and_then(|b| <[u8; POST_ID_LEN]>::try_from(b).ok()) else {
            return self.emit_error("not a notice id");
        };
        let post = self.router.board_posts().into_iter().find(|p| p.post_id == post_id);
        let sent = self.router.delete_board(&post_id);
        let deleted = sent.is_ok();
        self.send_notice(sent);
        if let Some(post) = post.filter(|_| deleted) {
            let own = self.router.is_own_board_post(&post);
            self.geo.notes.send(NotesCmd::Unbridge(Notice::from_post(&post, own)));
        }
    }

    fn emit_error(&self, text: &str) {
        crate::mesh_worker::send(&self.evt_tx, UiEvent::Error(text.into()));
    }
}
