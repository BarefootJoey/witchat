//! What the worker tells the GUI.

use std::path::PathBuf;
use witchat_core::ChatLine;
use witchat_protocol::MediaKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Delivered,
    Read,
    Failed,
    /// Not acknowledged yet; kept and sent again when the peer is back.
    Queued,
    /// Queued, and a sealed copy is with nearby couriers. `forward_secret`:
    /// sealed to one of the recipient's one-time prekeys.
    Couriered {
        forward_secret: bool,
    },
}

/// One sign of life in a location cell, for its people list and count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeoSighting {
    pub geohash: String,
    /// The sender's per-cell Nostr key, hex.
    pub pubkey: String,
    /// `nick#abcd` from a post; heartbeats carry none.
    pub nickname: Option<String>,
    pub teleported: bool,
    /// Our own key for this cell.
    pub mine: bool,
    /// Unix seconds the activity happened, for replayed history; None for
    /// a live event, which counts on arrival.
    pub history_at: Option<u64>,
}

#[derive(Clone, Debug)]
pub enum UiEvent {
    Status(String),
    /// Bluetooth is up; `advertising` says whether phones can also connect
    /// in, and `retrying` that a failed start will be tried again.
    Radio {
        advertising: bool,
        retrying: bool,
    },
    Me {
        id: String,
        nick: String,
        fingerprint: String,
        npub: String,
    },
    Peer {
        id: String,
        nick: String,
    },
    /// Seen via sync replay only; not reachable right now.
    Known {
        id: String,
        nick: String,
    },
    PeerLost(String),
    Fingerprint {
        id: String,
        fingerprint: String,
    },
    /// Session-delivered signing key matched the announce.
    Authenticated {
        id: String,
        ok: bool,
    },
    /// We (un)favorited a peer.
    Favorite {
        id: String,
        fingerprint: Option<String>,
        on: bool,
    },
    /// A peer's verified npub, learned over Noise (`0x22`), for its contact.
    NostrRoute {
        id: String,
        fingerprint: String,
        npub: String,
    },
    /// A peer (un)favorited us, possibly telling us its Nostr key.
    FavoritedBy {
        id: String,
        fingerprint: Option<String>,
        on: bool,
        npub: Option<String>,
    },
    Linking {
        id: String,
        name: String,
    },
    /// A link finished coming up. The scan screen names it; the window
    /// only clears the "connecting" row.
    LinkUp {
        id: String,
        name: String,
    },
    /// A link that was up has gone down.
    LinkDown(String),
    Line(ChatLine),
    /// An image, voice note or file saved at `path` (received or sent).
    File {
        line: ChatLine,
        path: PathBuf,
        kind: MediaKind,
    },
    /// A location-channel message; `line.id` is the sender's Nostr key.
    GeoLine {
        geohash: String,
        line: ChatLine,
    },
    /// A private message between our `cell` key and `pubkey` (iOS GeoDM).
    GeoDm {
        cell: String,
        pubkey: String,
        line: ChatLine,
    },
    /// Someone (maybe us) posted or sent presence in a location cell.
    GeoSeen(GeoSighting),
    GeoJoined(String),
    GeoLeft(String),
    /// A system line for a location channel.
    GeoNotice {
        geohash: String,
        text: String,
    },
    /// Take the `#mesh` row with this id away: a bridged line whose radio
    /// copy arrived.
    Unshow(String),
    /// Noise session state for a peer: `handshaking`, `secured`, or `failed`.
    Session {
        id: String,
        state: String,
    },
    /// Delivery state for one of our DMs.
    Receipt {
        message_id: String,
        state: Delivery,
    },
    /// How much of a file we are sending has left (chat line id, 0-100).
    Progress {
        id: String,
        percent: u8,
    },
    /// A file finished going to the radio (chat line id); replaces 100%.
    FileQueued {
        id: String,
        queued: crate::outbound::Queued,
    },
    /// A peer is (or stopped) talking live (push-to-talk), to us or in `#mesh`.
    Talking {
        id: String,
        on: bool,
        public: bool,
    },
    /// Our signed `bitchat://verify` string for the "verify me" QR.
    MyQr(String),
    /// We challenged the owner of a checked QR and await the answer.
    QrRequested {
        id: String,
        nick: String,
    },
    /// A pasted or opened QR was rejected before any challenge.
    QrRejected(String),
    /// A peer answered the challenge for its scanned QR.
    QrVerified {
        id: String,
        fingerprint: String,
        npub: Option<String>,
    },
    /// A peer scanned our QR and we answered its challenge.
    QrChallenged {
        id: String,
        fingerprint: Option<String>,
    },
    /// The peer's answer did not match the scanned QR's signing key.
    QrMismatch(String),
    /// With Tor on: whether relay traffic can get through it.
    Tor(witchat_nostr::TorHealth),
    /// A `/ping` or `/trace` reply about the peer `id` (or the typed name).
    Diagnostic {
        id: String,
        text: String,
    },
    /// Debug-tab state, every couple of seconds while the tab is open.
    Diag(Box<crate::diag::Snapshot>),
    /// A redacted diagnostics report, ready for the clipboard.
    DiagReport(String),
    /// Every live board notice, after any change.
    Notices(Vec<crate::notice::Notice>),
    /// A notice newly stored, for the badge and urgent alerts.
    NoticeArrived(crate::notice::Notice),
    /// The open notes cell's list, newest first; `loaded` once a relay
    /// finished its stored notes.
    LocationNotes {
        cell: String,
        notes: Vec<crate::notice::NoteRow>,
        loaded: bool,
    },
    /// The vouch book changed; the UI seals it with `social`.
    VouchBook(witchat_core::VouchBook),
    /// Our groups; `enabled` is false without an OS keystore.
    Groups {
        enabled: bool,
        list: Vec<crate::worker_groups::GroupSummary>,
    },
    /// A message in one of our groups (group id hex), ours included.
    GroupLine {
        group: String,
        line: ChatLine,
    },
    GroupCreated {
        group: String,
        name: String,
    },
    GroupJoined {
        group: String,
        name: String,
        inviter: String,
    },
    GroupRemoved {
        group: String,
        name: String,
    },
    /// The outcome of a `/group` command, for that group's thread.
    GroupNotice {
        group: Option<String>,
        text: String,
    },
    Error(String),
    /// Once a minute from the health tick, for the tray's status line:
    /// phones in direct Bluetooth range, and whether any Nostr relay is
    /// working (None when none is in use).
    Health {
        nearby: usize,
        relays_online: Option<bool>,
    },
    /// Each peer's route for a private message now, by peer id hex.
    Reach(std::collections::BTreeMap<String, crate::reach::Reach>),
    /// Bluetooth is stuck; offer [`Command::ResetBluetooth`].
    NeedsReset(String),
    /// The radio was reset and the worker has stopped; start a fresh
    /// witchat and exit.
    Relaunch,
}
