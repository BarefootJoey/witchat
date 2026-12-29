//! GUI state. Messages are dispatched in `update`, worker events applied in
//! `events`, local slash commands and safety actions live in `actions`,
//! rendering in `view` and `thread`.

mod action_line;
mod actions;
mod alerts;
mod bubbles;
mod cards;
mod chrome;
mod composer;
mod contact_card;
mod copy_line;
mod debug_view;
mod diagnostics;
mod events;
mod files;
mod first_run;
mod float_menu;
mod geo_notices;
mod geo_people;
mod groups;
mod info_view;
mod location;
mod looks;
mod markup;
mod matrix;
mod mention;
mod mesh_layout;
mod mesh_map;
mod native_icon;
mod notices;
mod panel;
mod paste;
mod remote_media;
mod reset_offer;
mod route_mark;
mod route_offer;
mod saved;
mod side_menu;
mod sidebar;
mod slash;
mod slash_args;
mod status_mark;
mod thread;
mod tor_view;
mod tray;
mod update;
mod verify_view;
mod view;

use crate::inbox::{Conversation, Inbox};
use crate::mesh_worker::{self, Command, MeshHandle};
use crate::recorder::VoiceRecorder;
use crate::roster::Roster;
use crate::social::Social;
use crate::theme;
use crate::voice::VoicePlayer;
use anyhow::Result;
use files::SlashKey;
use iced::widget::text_input;
use iced::{window, Font, Subscription, Task};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The window's opening width.
const WINDOW_WIDTH: f32 = 1100.0;
const WINDOW_HEIGHT: f32 = 720.0;

/// How long the first window waits for the OS light/dark preference, so
/// a light desktop does not open on a dark frame; past it, dark it is.
const STARTUP_SCHEME_WAIT: Duration = Duration::from_millis(300);

/// Fallback window icon; `native_icon` swaps in the exe's `.ico` frames.
pub(crate) const WINDOW_ICON: &[u8] = include_bytes!("../../../../assets/witchat-256.png");

pub fn run_gui(
    radio: mesh_worker::Radio,
    nickname: Option<String>,
    background: bool,
    startup: crate::Startup,
) -> Result<()> {
    let icon = window::icon::from_file_data(WINDOW_ICON, None)
        .map_err(|err| tracing::warn!(%err, "window icon unreadable"))
        .ok();
    iced::application("witchat", App::update, App::view)
        .subscription(App::subscription)
        .theme(|_| theme::application())
        .default_font(Font::MONOSPACE)
        .window(window::Settings {
            size: iced::Size::new(WINDOW_WIDTH, WINDOW_HEIGHT),
            icon,
            visible: !background,
            exit_on_close_request: false,
            ..window::Settings::default()
        })
        .run_with(move || App::new(radio, nickname, background, startup))
        .map_err(|err| anyhow::anyhow!("{err}"))
}

struct App {
    handle: Option<MeshHandle>,
    nickname: String,
    nick_draft: String,
    peer_id: String,
    fingerprint: String,
    npub: String,
    status: String,
    draft: String,
    inbox: Inbox,
    roster: Roster,
    social: Social,
    social_path: PathBuf,
    /// Location channels the worker confirmed joined.
    joined: BTreeSet<String>,
    linking: Vec<(String, Instant)>,
    error: Option<String>,
    radio_ready: bool,
    /// The adapter is powered off; the chat pane says so across its top.
    bluetooth_off: bool,
    /// Each peer's route for a private message, from the worker.
    reach: std::collections::BTreeMap<String, crate::reach::Reach>,
    /// Bluetooth is stuck; the header offers "reset Bluetooth".
    reset_offer: reset_offer::ResetOffer,
    /// The worker reset the radio; start a fresh witchat and exit.
    relaunching: bool,
    /// `None` until Bluetooth starts (or when there is no adapter).
    advertising: Option<bool>,
    /// Advertising failed to start and the worker will try again.
    advertise_retry: bool,
    selected: Conversation,
    /// The contact card under a private chat's header.
    card: contact_card::CardState,
    /// The sidebar row whose right-click menu is open.
    side_menu: Option<side_menu::OpenMenu>,
    /// Where the last right-press happened, in window coordinates.
    pointer: iced::Point,
    /// Recent clicks on the title; three quickly = panic wipe.
    title_clicks: Vec<Instant>,
    /// A file is being dragged over the window.
    drop_hover: bool,
    voice: VoicePlayer,
    recorder: VoiceRecorder,
    /// Where the note being recorded goes (fixed when recording starts).
    record_target: Option<Conversation>,
    /// Peers streaming push-to-talk to us, since when.
    talking: HashMap<String, Instant>,
    /// Peers streaming push-to-talk to everyone in `#mesh`.
    mesh_talking: HashMap<String, Instant>,
    /// The OS's light/dark preference, when it states one.
    system_dark: Option<bool>,
    /// The window's width, for the transcript's bubble cap.
    window_width: f32,
    window_height: f32,
    /// Highlighted row in the command suggestions.
    slash_pick: usize,
    history: saved::SavedHistory,
    panel: panel::PanelState,
    location: location::LocationState,
    notices: notices::NoticesState,
    /// When `status` last changed; routine notes fade after a while.
    status_seen: (String, Instant),
    alone: first_run::Alone,
    /// Where each peer's `/ping` or `/trace` reply goes.
    diag_replies: HashMap<String, Conversation>,
    /// Toasts, tray icon and window visibility.
    background: alerts::Background,
    groups: groups::GroupsState,
}

/// Routine status notes ("scan started", "wiped") hide after this; errors stay.
const STATUS_TTL: Duration = Duration::from_secs(10);
/// Housekeeping only: worker events, tray and toast clicks wake the GUI
/// themselves (see `wake`).
const IDLE_TICK: Duration = Duration::from_secs(1);
/// Voice playback, recording and the QR camera are polled.
const BUSY_TICK: Duration = Duration::from_millis(200);

fn composer_id() -> text_input::Id {
    text_input::Id::new("composer")
}

#[derive(Debug, Clone)]
enum Message {
    Tick,
    DraftChanged(String),
    Paste(paste::PasteMsg),
    Submit,
    NickChanged(String),
    NickSubmit,
    Select(Conversation),
    OpenUnread,
    ToggleFavorite(String),
    ToggleVerified(String),
    Card(contact_card::CardMsg),
    LeaveGeo(String),
    TitleClicked,
    /// Open a saved image or file with its default Windows app.
    OpenPath(PathBuf),
    /// Show a saved file selected in Explorer.
    RevealPath(PathBuf),
    PlayVoice(PathBuf),
    PickFile,
    FilePicked(Option<PathBuf>),
    DropHover(bool),
    FileDropped(PathBuf),
    /// A command suggestion was clicked.
    SlashChosen(usize),
    SlashKey(SlashKey),
    RecordStart,
    /// Stop recording; `true` sends the note, `false` discards it.
    RecordFinish(bool),
    /// A `#geohash` tag in a message was clicked.
    JoinGeohash(String),
    /// An http(s) link in a message was clicked.
    OpenUrl(String),
    /// A Cashu or Lightning chip was clicked (`cashu:` / `lightning:`).
    OpenPayment(String),
    Panel(panel::PanelMsg),
    Debug(debug_view::DebugMsg),
    /// Turn Bluetooth off and on, then restart witchat.
    ResetBluetooth,
    Location(location::LocMsg),
    Notices(notices::NoticeMsg),
    CloseRequested(window::Id),
    Focus(bool),
    Look(looks::LookMsg),
    Resized(iced::Size),
    /// Esc: close a sidebar menu, else the contact pane when it shows.
    Escape,
    SideMenu(side_menu::MenuMsg),
}

impl App {
    fn new(
        radio: mesh_worker::Radio,
        nickname: Option<String>,
        background: bool,
        startup: crate::Startup,
    ) -> (Self, Task<Message>) {
        let crate::Startup { social, path: social_path, transport } = startup;
        let (handle, boot_error) = match mesh_worker::spawn(radio, nickname, transport) {
            Ok(handle) => (Some(handle), None),
            Err(err) => (None, Some(err.to_string())),
        };
        let error = boot_error.or_else(|| {
            social.locked().then(|| {
                "favorites, contacts and channels are locked: the keyring did not open them; \
                 they stay unchanged this session"
                    .to_string()
            })
        });
        let mut app = Self {
            handle,
            nickname: String::new(),
            nick_draft: String::new(),
            peer_id: String::new(),
            fingerprint: String::new(),
            npub: String::new(),
            status: error.clone().unwrap_or_else(|| "starting mesh…".into()),
            draft: String::new(),
            inbox: Inbox::default(),
            roster: Roster::default(),
            social,
            social_path,
            joined: BTreeSet::new(),
            linking: Vec::new(),
            error,
            radio_ready: false,
            bluetooth_off: false,
            reach: Default::default(),
            reset_offer: reset_offer::ResetOffer::default(),
            relaunching: false,
            advertising: None,
            advertise_retry: false,
            selected: Conversation::Mesh,
            card: Default::default(),
            side_menu: None,
            pointer: iced::Point::ORIGIN,
            title_clicks: Vec::new(),
            drop_hover: false,
            voice: VoicePlayer::default(),
            recorder: VoiceRecorder::default(),
            record_target: None,
            talking: HashMap::new(),
            mesh_talking: HashMap::new(),
            system_dark: crate::appearance::system_prefers_dark_within(STARTUP_SCHEME_WAIT),
            window_width: WINDOW_WIDTH,
            window_height: WINDOW_HEIGHT,
            slash_pick: 0,
            history: saved::SavedHistory::default(),
            panel: panel::PanelState::default(),
            location: location::LocationState::default(),
            notices: notices::NoticesState::default(),
            status_seen: (String::new(), Instant::now()),
            alone: first_run::Alone::default(),
            diag_replies: HashMap::new(),
            background: alerts::Background::new(),
            groups: Default::default(),
        };
        app.restore_social();
        app.background.show_muted(app.social.notifications_off);
        app.apply_look();
        app.restore_history();
        let icons = window::get_latest().and_then(|id| window::run_with_handle(id, native_icon::apply)).discard();
        // Presence heartbeats wait for a fix; without one phones never count us.
        let locate = if app.social.location_enabled { app.start_locating() } else { Task::none() };
        let start = app.start_hidden(background);
        (app, Task::batch([icons, locate, start]))
    }

    /// Offline roster rows for saved contacts, the Nostr contact list for
    /// the worker, and the location channels to rejoin.
    fn restore_social(&mut self) {
        for contact in self.social.contacts.values() {
            if contact.peer_id.is_empty() || self.social.is_blocked(&contact.fingerprint) {
                continue;
            }
            self.roster.known(&contact.peer_id, &contact.nick);
            self.roster.set_fingerprint(&contact.peer_id, contact.fingerprint.clone());
        }
        self.send(Command::Trust { verified: self.social.verified_list(), book: self.social.vouch.clone() });
        self.push_contacts();
        for cell in self.social.geohashes.clone() {
            self.joined.insert(cell.clone());
            self.send(Command::JoinGeo(cell));
        }
    }

    fn send(&self, cmd: Command) {
        if let Some(handle) = &self.handle {
            let _ = handle.tx.send(cmd);
        }
    }

    fn push_contacts(&self) {
        let mut contacts = self.social.reachable_contacts();
        contacts.extend(
            self.social
                .contacts
                .values()
                .filter(|c| c.npub.is_none() && self.social.is_favorite(&c.fingerprint))
                .cloned(),
        );
        self.send(Command::Contacts(contacts));
        self.send(Command::Blocked(self.social.blocked.iter().cloned().collect()));
        self.send(Command::BlockedGeo(self.social.blocked_geo.iter().cloned().collect()));
        self.send(Command::CourierFavorites(self.social.mutual_favorites()));
        self.send(Command::Relays(self.social.relays.clone()));
        self.send(Command::StayAwake(self.social.stay_awake));
        self.send(Command::Gateway(self.social.share_internet));
    }

    fn send_read_receipts(&mut self) {
        let peer = match &self.selected {
            Conversation::Dm(peer) => peer.clone(),
            Conversation::GeoDm { pubkey, .. } => pubkey.clone(),
            _ => return,
        };
        for message_id in self.inbox.take_unreceipted(&self.selected) {
            self.send(Command::MarkRead { peer: peer.clone(), message_id });
        }
    }

    /// Apply worker events.
    fn drain_events(&mut self) {
        let Some(handle) = &self.handle else {
            return;
        };
        let events: Vec<_> = handle.rx.try_iter().collect();
        self.linking.retain(|(_, seen)| seen.elapsed() < Duration::from_secs(20));
        for event in events {
            self.apply(event);
        }
        self.send_read_receipts();
    }

    fn save_social(&mut self) {
        if let Err(err) = self.social.save(&self.social_path) {
            self.set_error(format!("could not save favorites: {err}"));
        }
    }

    fn set_error(&mut self, err: String) {
        self.error = Some(err.clone());
        self.status = err;
    }

    fn subscription(&self) -> Subscription<Message> {
        let busy = self.voice.is_playing() || self.recorder.is_active() || self.panel.verify.camera_running();
        Subscription::batch([
            iced::time::every(if busy { BUSY_TICK } else { IDLE_TICK }).map(|_| Message::Tick),
            Subscription::run(crate::wake::wakes).map(|()| Message::Tick),
            files::window_events(),
            window::close_requests().map(Message::CloseRequested),
        ])
    }

    /// Our alias for them first (iOS `localPetname` outranks the claimed nick).
    fn display_name(&self, id: &str) -> String {
        if let Some(alias) = self.fingerprint_of(id).and_then(|fp| self.social.alias(&fp).map(str::to_string)) {
            return alias;
        }
        self.roster.display_name(id, &self.peer_id, &self.nickname)
    }

    /// A peer's line label, collision-suffixed like the sidebar. Location
    /// lines already arrive as `nick#abcd` and carry no peer id.
    fn sender_name(&self, line: &witchat_core::ChatLine) -> String {
        match &line.peer_id {
            Some(peer) if self.roster.get(&peer.hex).is_some() => self.display_name(&peer.hex),
            _ => line.from.clone(),
        }
    }

    /// The `@name` that means us: suffixed while a mesh peer shares our nick
    /// (iOS `checkForMentions` uses this token in every channel).
    fn mention_name(&self) -> String {
        self.roster.self_display_name(&self.peer_id, &self.nickname)
    }

    fn fingerprint_of(&self, id: &str) -> Option<String> {
        self.roster.get(id).and_then(|p| p.fingerprint.clone())
    }

    fn unread_dms(&self) -> usize {
        self.roster
            .online_peers()
            .chain(self.roster.offline_peers())
            .map(|p| self.inbox.attention(&Conversation::Dm(p.id.clone())))
            .chain(self.group_convs().iter().map(|c| self.inbox.attention(c)))
            .sum()
    }
}
