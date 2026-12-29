//! In-memory conversation state for the GUI: message lines, unread counts,
//! DM delivery state, and which received DMs still need a read receipt.

use crate::mesh_worker::Delivery;
use crate::outbound::Queued;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use witchat_core::ChatLine;
use witchat_protocol::{MediaKind, PeerId};

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Conversation {
    Mesh,
    Dm(String),
    /// A location channel, by geohash.
    Geo(String),
    /// A private chat between our key in `cell` and someone's (iOS GeoDM).
    GeoDm {
        cell: String,
        pubkey: String,
    },
    /// A private group, by group id (hex).
    Group(String),
}

impl Conversation {
    /// Mesh or DM, from the line itself. Location lines are filed explicitly.
    pub fn of(line: &ChatLine) -> Self {
        match (&line.peer_id, line.is_private) {
            (Some(peer), true) => Self::Dm(peer.hex.clone()),
            _ => Self::Mesh,
        }
    }
}

/// A file saved on disk that a line refers to.
#[derive(Debug, Clone)]
pub struct Media {
    pub path: PathBuf,
    pub kind: MediaKind,
    /// Voice notes: length shown on the play button.
    pub duration_ms: Option<u64>,
}

impl Media {
    /// Reads voice notes once to learn their length (files are ≤ 1 MiB).
    pub fn load(path: PathBuf, kind: MediaKind) -> Self {
        let duration_ms = match kind {
            MediaKind::Audio => std::fs::read(&path).ok().and_then(|b| crate::voice::m4a_duration_ms(&b)),
            _ => None,
        };
        Self { path, kind, duration_ms }
    }
}

/// A chat line, or a gray `* nick connected`-style notice.
#[derive(Debug, Clone)]
pub struct Entry {
    pub conv: Conversation,
    pub line: ChatLine,
    pub system: bool,
    pub media: Option<Media>,
}

/// An outgoing file: still going out, or how much of it reached the radio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sending {
    Percent(u8),
    Done(Queued),
}

#[derive(Default)]
pub struct Inbox {
    lines: Vec<Entry>,
    unread: HashMap<Conversation, usize>,
    /// Chats marked unread by hand (iOS inbox "Mark as Unread"), until
    /// opened. In memory only, like the counts.
    marked: HashSet<Conversation>,
    delivery: HashMap<String, Delivery>,
    /// How far an outgoing file is in reaching the radio, by line id.
    sending: HashMap<String, Sending>,
    read_sent: HashSet<String>,
    /// Bumped whenever lines change, so saved history knows when to write.
    revision: u64,
}

impl Inbox {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.lines.iter()
    }

    /// Put saved lines ahead of this session's; they never count as unread.
    pub fn restore(&mut self, mut saved: Vec<Entry>) {
        saved.append(&mut self.lines);
        self.lines = saved;
    }

    /// Store a mesh or DM line. Returns true when it is an incoming message
    /// the user has not seen yet (it landed outside the selected conversation).
    pub fn push(&mut self, line: ChatLine, selected: &Conversation) -> bool {
        let conv = Conversation::of(&line);
        self.push_in(conv, line, selected)
    }

    pub fn push_in(&mut self, conv: Conversation, line: ChatLine, selected: &Conversation) -> bool {
        self.push_entry(conv, line, None, selected)
    }

    /// A mesh or DM line with an attached file.
    pub fn push_media(&mut self, line: ChatLine, media: Media, selected: &Conversation) -> bool {
        let conv = Conversation::of(&line);
        self.push_entry(conv, line, Some(media), selected)
    }

    fn push_entry(
        &mut self,
        conv: Conversation,
        line: ChatLine,
        media: Option<Media>,
        selected: &Conversation,
    ) -> bool {
        let unseen = !line.is_self && conv != *selected;
        if unseen {
            *self.unread.entry(conv.clone()).or_default() += 1;
        }
        let incoming = !line.is_self;
        self.revision += 1;
        let at = self.slot(&conv, line.timestamp_ms);
        self.lines.insert(at, Entry { conv, line, system: false, media });
        incoming && unseen
    }

    /// Where a line goes: just after the last line of `conv` that is not
    /// newer, as iOS `insertionIndex`, so lines that come late by sync sit
    /// in time order and equal times keep arrival order. A line newer than
    /// the conversation's last goes at the end, as before.
    fn slot(&self, conv: &Conversation, timestamp_ms: u64) -> usize {
        let mut at = self.lines.len();
        for (i, entry) in self.lines.iter().enumerate().rev().filter(|(_, e)| e.conv == *conv) {
            if entry.line.timestamp_ms <= timestamp_ms {
                break;
            }
            at = i;
        }
        at
    }

    /// A notice worth attention: like `push_system`, but unread unless `conv`
    /// is open. Returns true when it was unseen.
    pub fn push_notice(&mut self, conv: &Conversation, text: String, selected: &Conversation) -> bool {
        self.push_system(conv, text);
        let unseen = conv != selected;
        if unseen {
            *self.unread.entry(conv.clone()).or_default() += 1;
        }
        unseen
    }

    /// Both sides wrote in `conv`, notices aside (iOS `hasMutualDMConversation`).
    pub fn has_mutual_dm(&self, conv: &Conversation) -> bool {
        let (mut ours, mut theirs) = (false, false);
        for entry in self.lines.iter().filter(|e| e.conv == *conv && !e.system) {
            if entry.line.is_self {
                ours = true;
            } else {
                theirs = true;
            }
        }
        ours && theirs
    }

    /// Gray notice in `conv`; never unread, never read-receipted.
    pub fn push_system(&mut self, conv: &Conversation, text: String) {
        let (peer_id, is_private) = match conv {
            Conversation::Dm(hex) => (Some(PeerId::from_hex(hex.clone())), true),
            _ => (None, false),
        };
        let line = ChatLine {
            id: String::new(),
            from: String::new(),
            peer_id,
            content: text,
            timestamp_ms: witchat_protocol::packet::now_millis(),
            is_self: false,
            is_private,
        };
        self.lines.push(Entry { conv: conv.clone(), line, system: true, media: None });
    }

    pub fn open(&mut self, conv: &Conversation) {
        self.unread.remove(conv);
        self.marked.remove(conv);
    }

    pub fn unread(&self, conv: &Conversation) -> usize {
        self.unread.get(conv).copied().unwrap_or(0)
    }

    pub fn mark_unread(&mut self, conv: &Conversation) {
        self.marked.insert(conv.clone());
    }

    /// Unread lines, or marked unread by hand.
    pub fn is_unread(&self, conv: &Conversation) -> bool {
        self.unread(conv) > 0 || self.marked.contains(conv)
    }

    /// How much `conv` adds to the unread total: its count, or one for a
    /// chat marked by hand.
    pub fn attention(&self, conv: &Conversation) -> usize {
        self.unread(conv).max(usize::from(self.marked.contains(conv)))
    }

    /// The sidebar badge: the count, a dot for a chat marked by hand, or
    /// nothing.
    pub fn badge(&self, conv: &Conversation) -> Option<String> {
        match self.unread(conv) {
            0 if self.marked.contains(conv) => Some("•".into()),
            0 => None,
            n => Some(n.to_string()),
        }
    }

    /// Delivery only moves forward, except a late ack overrides a failure.
    /// Queued and failed swap freely: the outbox can give up on a queued
    /// message, and a mesh retry failure can leave it queued. A copy with
    /// couriers stays noted until delivery or failure.
    pub fn set_delivery(&mut self, message_id: String, state: Delivery) {
        let rank = |d: Delivery| match d {
            Delivery::Failed | Delivery::Queued | Delivery::Couriered { .. } => 0,
            Delivery::Delivered => 1,
            Delivery::Read => 2,
        };
        let entry = self.delivery.entry(message_id).or_insert(state);
        let keeps_courier = matches!(*entry, Delivery::Couriered { .. }) && state == Delivery::Queued;
        if rank(state) >= rank(*entry) && !keeps_courier {
            *entry = state;
        }
    }

    pub fn delivery(&self, message_id: &str) -> Option<Delivery> {
        self.delivery.get(message_id).copied()
    }

    pub fn set_sending(&mut self, line_id: String, percent: u8) {
        self.sending.insert(line_id, Sending::Percent(percent.min(99)));
    }

    pub fn set_queued(&mut self, line_id: String, queued: Queued) {
        self.sending.insert(line_id, Sending::Done(queued));
    }

    pub fn sending(&self, line_id: &str) -> Option<Sending> {
        self.sending.get(line_id).copied()
    }

    pub fn visible(&self, conv: &Conversation) -> Vec<&Entry> {
        self.lines.iter().filter(|e| e.conv == *conv).collect()
    }

    /// Location DM conversations with any line, most recently active first.
    pub fn geo_dms(&self) -> Vec<Conversation> {
        let mut seen = Vec::new();
        for e in self.lines.iter().rev() {
            if matches!(e.conv, Conversation::GeoDm { .. }) && !seen.contains(&e.conv) {
                seen.push(e.conv.clone());
            }
        }
        seen
    }

    /// Latest real message in `conv`, for previews.
    pub fn last(&self, conv: &Conversation) -> Option<&ChatLine> {
        self.lines.iter().rev().filter(|e| !e.system && e.conv == *conv).map(|e| &e.line).next()
    }

    /// `/clear`: forget everything shown in `conv`.
    pub fn clear(&mut self, conv: &Conversation) {
        self.lines.retain(|e| e.conv != *conv);
        self.unread.remove(conv);
        self.marked.remove(conv);
        self.revision += 1;
    }

    /// Drop non-system lines matching `pred` (used when blocking a sender).
    pub fn remove_where(&mut self, pred: impl Fn(&Entry) -> bool) {
        self.lines.retain(|e| e.system || !pred(e));
        self.revision += 1;
    }

    /// Received DMs in `conv` that still need a read receipt; marks them sent.
    pub fn take_unreceipted(&mut self, conv: &Conversation) -> Vec<String> {
        if !matches!(conv, Conversation::Dm(_) | Conversation::GeoDm { .. }) {
            return Vec::new();
        }
        let ids: Vec<String> = self
            .lines
            .iter()
            .filter(|e| !e.system && e.conv == *conv)
            .map(|e| &e.line)
            .filter(|l| !l.is_self && !l.id.starts_with("local") && !self.read_sent.contains(&l.id))
            .map(|l| l.id.clone())
            .collect();
        self.read_sent.extend(ids.iter().cloned());
        ids
    }

    /// Sender ids in `conv` whose name is `nick` or `nick#suffix`, newest
    /// first, for `/block nick` lookups.
    pub fn sender_ids(&self, conv: &Conversation, nick: &str) -> Vec<String> {
        let nick = nick.trim_start_matches('@');
        let matches = |from: &str| {
            from.eq_ignore_ascii_case(nick)
                || from.split('#').next().is_some_and(|base| base.eq_ignore_ascii_case(nick))
        };
        let mut ids: Vec<String> = Vec::new();
        for e in self.lines.iter().rev().filter(|e| !e.system && !e.line.is_self && e.conv == *conv) {
            if matches(&e.line.from) && !ids.contains(&e.line.id) {
                ids.push(e.line.id.clone());
            }
        }
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(id: &str, peer: Option<&str>, is_self: bool, private: bool) -> ChatLine {
        ChatLine {
            id: id.into(),
            from: "x".into(),
            peer_id: peer.map(|p| PeerId::from_hex(p.to_string())),
            content: "hi".into(),
            timestamp_ms: 1,
            is_self,
            is_private: private,
        }
    }

    fn at(id: &str, ms: u64) -> ChatLine {
        ChatLine { timestamp_ms: ms, ..line(id, None, false, false) }
    }

    fn order(inbox: &Inbox, conv: &Conversation) -> Vec<String> {
        inbox.entries().filter(|e| e.conv == *conv).map(|e| e.line.id.clone()).collect()
    }

    #[test]
    fn a_late_line_takes_its_place_in_time() {
        let mut inbox = Inbox::default();
        let mesh = Conversation::Mesh;
        inbox.push(at("t10", 10), &mesh);
        assert_eq!(inbox.revision(), 1, "a new line is saved with history");
        inbox.push(at("t30", 30), &mesh);
        inbox.push_in(Conversation::Geo("u4".into()), at("geo5", 5), &mesh);
        inbox.push(at("t20", 20), &mesh);
        inbox.push(at("t5", 5), &mesh);
        inbox.push(at("t20b", 20), &mesh);
        inbox.push(at("t40", 40), &mesh);
        assert_eq!(order(&inbox, &mesh), ["t5", "t10", "t20", "t20b", "t30", "t40"], "equal times keep arrival order");
        assert_eq!(order(&inbox, &Conversation::Geo("u4".into())), ["geo5"], "other rooms do not count");
        let all: Vec<_> = inbox.entries().map(|e| e.line.id.as_str()).collect();
        assert_eq!(all, ["t5", "t10", "t20", "t20b", "t30", "geo5", "t40"], "only lines of the same room move");
    }

    #[test]
    fn a_chat_marked_unread_shows_a_dot_until_opened_or_cleared() {
        let mut inbox = Inbox::default();
        let dm = Conversation::Dm("aa".into());
        assert_eq!((inbox.badge(&dm), inbox.attention(&dm), inbox.is_unread(&dm)), (None, 0, false));
        inbox.mark_unread(&dm);
        assert_eq!((inbox.badge(&dm).as_deref(), inbox.attention(&dm), inbox.is_unread(&dm)), (Some("•"), 1, true));
        inbox.push(line("1", Some("aa"), false, true), &Conversation::Mesh);
        inbox.push(line("2", Some("aa"), false, true), &Conversation::Mesh);
        assert_eq!((inbox.badge(&dm).as_deref(), inbox.attention(&dm)), (Some("2"), 2), "a count wins over the dot");
        inbox.open(&dm);
        assert_eq!((inbox.badge(&dm), inbox.attention(&dm), inbox.is_unread(&dm)), (None, 0, false));
        inbox.push(line("3", Some("aa"), false, true), &Conversation::Mesh);
        assert!(inbox.is_unread(&dm), "a count alone is unread");
        inbox.mark_unread(&dm);
        inbox.clear(&dm);
        assert!(!inbox.is_unread(&dm));
    }

    #[test]
    fn unread_counts_only_incoming_outside_selection() {
        let mut inbox = Inbox::default();
        let dm = Conversation::Dm("aa".into());
        assert!(inbox.push(line("1", Some("aa"), false, true), &Conversation::Mesh));
        assert!(!inbox.push(line("2", Some("aa"), false, true), &dm));
        assert!(!inbox.push(line("3", Some("aa"), true, true), &Conversation::Mesh));
        assert_eq!(inbox.unread(&dm), 1);
        inbox.open(&dm);
        assert_eq!(inbox.unread(&dm), 0);
    }

    #[test]
    fn notices_are_unread_only_when_elsewhere() {
        let mut inbox = Inbox::default();
        let dm = Conversation::Dm("aa".into());
        assert!(inbox.push_notice(&dm, "verified".into(), &Conversation::Mesh));
        assert!(!inbox.push_notice(&dm, "again".into(), &dm));
        assert_eq!(inbox.unread(&dm), 1);
        assert!(inbox.take_unreceipted(&dm).is_empty(), "notices never send read receipts");
    }

    #[test]
    fn delivery_moves_forward_and_late_ack_beats_failure() {
        let mut inbox = Inbox::default();
        inbox.set_delivery("m".into(), Delivery::Failed);
        inbox.set_delivery("m".into(), Delivery::Delivered);
        assert_eq!(inbox.delivery("m"), Some(Delivery::Delivered));
        inbox.set_delivery("m".into(), Delivery::Read);
        inbox.set_delivery("m".into(), Delivery::Delivered);
        assert_eq!(inbox.delivery("m"), Some(Delivery::Read));
    }

    #[test]
    fn a_couriered_copy_outlives_retries_but_not_delivery_or_failure() {
        let mut inbox = Inbox::default();
        let carried = Delivery::Couriered { forward_secret: true };
        inbox.set_delivery("m".into(), Delivery::Queued);
        inbox.set_delivery("m".into(), carried);
        inbox.set_delivery("m".into(), Delivery::Queued);
        assert_eq!(inbox.delivery("m"), Some(carried));
        inbox.set_delivery("m".into(), Delivery::Delivered);
        assert_eq!(inbox.delivery("m"), Some(Delivery::Delivered));
        inbox.set_delivery("n".into(), carried);
        inbox.set_delivery("n".into(), Delivery::Failed);
        assert_eq!(inbox.delivery("n"), Some(Delivery::Failed));
    }

    #[test]
    fn read_receipts_are_taken_once() {
        let mut inbox = Inbox::default();
        let dm = Conversation::Dm("aa".into());
        inbox.push(line("1", Some("aa"), false, true), &dm);
        inbox.push(line("2", Some("aa"), true, true), &dm);
        inbox.push(line("local-file-x", Some("aa"), false, true), &dm);
        assert_eq!(inbox.take_unreceipted(&dm), vec!["1".to_string()], "local ids mean nothing to the phone");
        assert!(inbox.take_unreceipted(&dm).is_empty());
        assert!(inbox.take_unreceipted(&Conversation::Mesh).is_empty());
    }

    #[test]
    fn system_notices_show_but_never_count() {
        let mut inbox = Inbox::default();
        let dm = Conversation::Dm("aa".into());
        inbox.push(line("1", Some("aa"), false, true), &dm);
        inbox.take_unreceipted(&dm);
        inbox.push_system(&dm, "* bob favorited you".into());
        assert_eq!(inbox.visible(&dm).len(), 2);
        assert_eq!(inbox.unread(&dm), 0);
        assert_eq!(inbox.last(&dm).unwrap().id, "1");
        assert!(inbox.take_unreceipted(&dm).is_empty());
    }

    #[test]
    fn geo_lines_are_filed_by_channel_and_clear_is_scoped() {
        let mut inbox = Inbox::default();
        let geo = Conversation::Geo("9q8yy".into());
        assert!(inbox.push_in(geo.clone(), line("pk1", None, false, false), &Conversation::Mesh));
        inbox.push(line("m", None, false, false), &Conversation::Mesh);
        assert_eq!(inbox.visible(&geo).len(), 1);
        assert_eq!(inbox.visible(&Conversation::Mesh).len(), 1);
        assert_eq!(inbox.sender_ids(&geo, "X"), vec!["pk1".to_string()]);
        inbox.clear(&geo);
        assert!(inbox.visible(&geo).is_empty());
        assert_eq!(inbox.unread(&geo), 0);
        assert_eq!(inbox.visible(&Conversation::Mesh).len(), 1);
        inbox.remove_where(|e| e.line.id == "m");
        assert!(inbox.visible(&Conversation::Mesh).is_empty());
    }

    #[test]
    fn location_dms_list_newest_first_and_take_read_receipts() {
        let mut inbox = Inbox::default();
        let a = Conversation::GeoDm { cell: "dn".into(), pubkey: "aaaa".into() };
        let b = Conversation::GeoDm { cell: "dn".into(), pubkey: "bbbb".into() };
        assert!(inbox.push_in(a.clone(), line("G1", None, false, true), &Conversation::Mesh));
        inbox.push_in(b.clone(), line("G2", None, true, true), &Conversation::Mesh);
        assert_eq!(inbox.geo_dms(), vec![b, a.clone()]);
        assert_eq!(inbox.take_unreceipted(&a), vec!["G1".to_string()]);
    }

    #[test]
    fn a_file_shows_as_done_only_from_its_outcome() {
        let mut inbox = Inbox::default();
        inbox.set_sending("f".into(), 100);
        assert_eq!(inbox.sending("f"), Some(Sending::Percent(99)), "a percent is never the outcome");
        inbox.set_queued("f".into(), Queued::Partly);
        assert_eq!(inbox.sending("f"), Some(Sending::Done(Queued::Partly)));
        assert_eq!(inbox.sending("g"), None);
    }
}
