//! The app info sheet, opened by clicking `witchat/` (iOS: tapping
//! `bitchat/`). `settings`: identity, verify, appearance, voice,
//! notifications, history, Tor, private-message relays and the panic wipe,
//! each in an iOS grouped card. `info` is in `info_view.rs`.

use super::cards::{self, group};
use super::view::BOLD;
use super::{App, Message};
use crate::theme;
use iced::widget::{button, column, container, row, scrollable, text, text_input, Space};
use iced::{Alignment, Element, Length, Task};
use witchat_nostr::{add_custom_relay, DM_RELAYS};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    Settings,
    Debug,
    Info,
}

#[derive(Debug, Clone)]
pub(super) enum PanelMsg {
    Open(Tab),
    Close,
    ToggleHistory,
    ToggleNotifications,
    ToggleBackground,
    ToggleAutostart,
    ToggleStayAwake,
    ToggleShareInternet,
    ToggleLiveVoice,
    RelayDraft(String),
    RelayAdd,
    RelayRemove(String),
    /// Show (true) or dismiss the wipe confirmation.
    AskWipe(bool),
    WipeNow,
    Copy(String),
    /// A chat line's text, picked by right-click (iOS context menu Copy).
    CopyMessage(String),
    Verify(super::verify_view::VerifyMsg),
    Tor(super::tor_view::TorMsg),
}

/// Panel state kept on `App`.
#[derive(Default)]
pub(super) struct PanelState {
    pub tab: Option<Tab>,
    pub confirm_wipe: bool,
    relay_draft: String,
    relay_error: Option<String>,
    pub verify: super::verify_view::VerifyState,
    pub tor: super::tor_view::TorState,
    pub debug: super::debug_view::DebugState,
}

impl App {
    pub(super) fn on_panel(&mut self, msg: PanelMsg) -> Task<Message> {
        match msg {
            PanelMsg::Open(tab) => {
                self.close_sheet();
                self.set_panel_tab(Some(tab));
            }
            PanelMsg::Close => {
                self.set_panel_tab(None);
                self.panel.confirm_wipe = false;
            }
            PanelMsg::ToggleHistory => {
                let next = if self.social.keep_history { "off" } else { "on" };
                self.set_history(next);
            }
            PanelMsg::ToggleNotifications => self.set_notifications_off(!self.social.notifications_off),
            PanelMsg::ToggleBackground => {
                self.social.quit_on_close = !self.social.quit_on_close;
                self.save_social();
            }
            PanelMsg::ToggleAutostart => self.toggle_autostart(),
            PanelMsg::ToggleStayAwake => {
                self.social.stay_awake = !self.social.stay_awake;
                self.save_social();
                self.send(crate::mesh_worker::Command::StayAwake(self.social.stay_awake));
            }
            PanelMsg::ToggleLiveVoice => {
                self.social.live_voice_off = !self.social.live_voice_off;
                self.save_social();
                if self.social.live_voice_off {
                    self.talking.clear();
                    self.mesh_talking.clear();
                }
            }
            PanelMsg::ToggleShareInternet => {
                self.social.share_internet = !self.social.share_internet;
                self.save_social();
                self.send(crate::mesh_worker::Command::Gateway(self.social.share_internet));
            }
            PanelMsg::RelayDraft(value) => {
                self.panel.relay_draft = value;
                self.panel.relay_error = None;
            }
            PanelMsg::RelayAdd => {
                let draft = std::mem::take(&mut self.panel.relay_draft);
                let tor = self.tor_on();
                match add_custom_relay(&mut self.social.relays, &draft, DM_RELAYS, tor) {
                    Ok(_) => self.relays_changed(),
                    Err(err) => {
                        self.panel.relay_draft = draft;
                        self.panel.relay_error = Some(err.to_string());
                    }
                }
            }
            PanelMsg::RelayRemove(url) => {
                self.social.relays.retain(|r| *r != url);
                self.relays_changed();
            }
            PanelMsg::AskWipe(on) => self.panel.confirm_wipe = on,
            PanelMsg::WipeNow => {
                // Drops our QR too: it names the identity being wiped.
                self.set_panel_tab(None);
                self.panel = PanelState::default();
                self.panic_wipe();
                // iOS `ClipboardHelper.clearForPanic`: a copied message
                // must not outlive the wipe.
                return iced::clipboard::write(String::new());
            }
            PanelMsg::Copy(value) => return iced::clipboard::write(value),
            PanelMsg::CopyMessage(value) => {
                self.status = "message copied".into();
                return iced::clipboard::write(value);
            }
            PanelMsg::Verify(msg) => return self.on_verify(msg),
            PanelMsg::Tor(msg) => self.on_tor(msg),
        }
        Task::none()
    }

    /// The worker streams debug snapshots only while that tab is shown.
    pub(super) fn set_panel_tab(&mut self, tab: Option<Tab>) {
        let was = self.panel.tab == Some(Tab::Debug);
        let now = tab == Some(Tab::Debug);
        self.panel.tab = tab;
        if was != now {
            self.send(crate::mesh_worker::Command::Diag(crate::worker_diag::DiagCommand::Watch(now)));
        }
    }

    fn relays_changed(&mut self) {
        self.save_social();
        self.send(crate::mesh_worker::Command::Relays(self.social.relays.clone()));
    }

    /// Shown instead of the conversation while the panel is open.
    pub(super) fn panel_view(&self, tab: Tab) -> Element<'_, Message> {
        let tab_button = |label: &'static str, which: Tab| {
            button(text(label).size(13))
                .on_press(Message::Panel(PanelMsg::Open(which)))
                .padding([3, 12])
                .style(theme::segment(tab == which))
        };
        // iOS segmented picker: the tabs share one track.
        let tabs = container(
            row![tab_button("settings", Tab::Settings), tab_button("debug", Tab::Debug), tab_button("info", Tab::Info)]
                .spacing(2),
        )
        .padding(2)
        .style(theme::segment_bar);
        let head = row![
            column![
                text("witchat/").size(20).font(BOLD).color(theme::p().green),
                text("bitchat-compatible mesh chat for the desktop").size(11).color(theme::p().gray),
            ]
            .spacing(2),
            Space::with_width(Length::Fill),
            tabs,
            button(text("DONE").size(13).font(BOLD).color(theme::p().green))
                .on_press(Message::Panel(PanelMsg::Close))
                .padding([4, 10])
                .style(theme::icon_button),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        let body = match tab {
            Tab::Settings => self.settings_tab(),
            Tab::Debug => self.debug_tab(),
            Tab::Info => super::info_view::info_tab(),
        };
        let mut page = column![
            container(head).padding([10, 18]).width(Length::Fill).style(theme::header_bar),
            super::view::hairline(),
        ];
        // Above the scroll area, so a triple-click on the title shows it at
        // once (iOS raises an alert); at the foot of settings it was out of
        // sight and the wipe seemed not to fire.
        if self.panel.confirm_wipe {
            page = page.push(container(wipe_confirm()).padding([10, 22]).width(Length::Fill));
        }
        page.push(
            scrollable(container(body).padding([12, 22]).max_width(760))
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::scrollbar),
        )
        .into()
    }

    fn settings_tab(&self) -> Element<'_, Message> {
        let panel = |m: PanelMsg| Message::Panel(m);
        // iOS `app_info.voice.live`; witchat shows who is talking live but
        // does not play the stream, so the note still plays on click.
        let live_voice = setting(
            "live voice messages",
            "streams as you speak in #mesh and to a secured peer in range; shows who is talking live. off: holding the mic records a voice note sent when you let go. voice never plays by itself; click ▶ to listen.",
            Some(cards::switch(!self.social.live_voice_off, panel(PanelMsg::ToggleLiveVoice))),
        );
        let history = setting(
            "save channel history",
            "keeps #mesh and location-channel lines across restarts, as plaintext on this PC. private messages are never saved; one you sent that has not arrived waits encrypted for up to 24 h, then is dropped.",
            Some(cards::switch(self.social.keep_history, panel(PanelMsg::ToggleHistory))),
        );
        let wipe = vec![
            cards::action_row("panic wipe", true, panel(PanelMsg::AskWipe(true))),
            note("erases all messages, keys, favorites, relays and identity. triple-clicking the witchat/ title does the same (asks to confirm)."),
        ];
        column![
            group("identity", self.identity_rows()),
            group("verify", self.verify_section()),
            group("appearance", self.appearance_section()),
            group("voice", vec![live_voice]),
            group("notifications", self.background_section()),
            group("privacy", vec![history]),
            group("tor", self.tor_section()),
            group("private message relays", self.relay_rows()),
            group("danger zone", wipe),
        ]
        .spacing(theme::GROUP_SPACING)
        .into()
    }

    fn identity_rows(&self) -> Vec<Element<'_, Message>> {
        let mut items = vec![
            copy_row("nickname", format!("@{}", self.nickname), None),
            copy_row("peer id", self.peer_id.clone(), None),
            copy_row(
                "fingerprint",
                witchat_protocol::format_fingerprint(&self.fingerprint),
                Some(self.fingerprint.clone()),
            ),
        ];
        if !self.npub.is_empty() {
            items.push(copy_row("nostr", self.npub.clone(), Some(self.npub.clone())));
        }
        items.push(note(crate::key_protect::Protection::current().describe()));
        items
    }

    fn relay_rows(&self) -> Vec<Element<'_, Message>> {
        let mut items = vec![note(
            "when the mesh can't reach a mutual favorite, private messages travel through these relays. \
             the built-in ones are well-known addresses that a network filter can block, so you can add your own.",
        )];
        for relay in DM_RELAYS {
            items.push(relay_row(relay, None));
        }
        for relay in &self.social.relays {
            items.push(relay_row(relay, Some(Message::Panel(PanelMsg::RelayRemove(relay.clone())))));
        }
        items.push(
            row![
                text_input("wss://relay.example.com", &self.panel.relay_draft)
                    .on_input(|v| Message::Panel(PanelMsg::RelayDraft(v)))
                    .on_submit(Message::Panel(PanelMsg::RelayAdd))
                    .size(13)
                    .padding([4, 8])
                    .style(theme::field),
                cards::small_button("add", Message::Panel(PanelMsg::RelayAdd)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
        );
        if let Some(err) = &self.panel.relay_error {
            items.push(text(err.clone()).size(12).color(theme::p().warn).into());
        }
        items
    }

    fn background_section(&self) -> Vec<Element<'_, Message>> {
        let mut items = Vec::new();
        if self.background.can_notify() {
            items.push(setting(
                "private messages and mentions",
                "a notification while witchat is in the background. it names the sender, never the message.",
                Some(cards::switch(!self.social.notifications_off, Message::Panel(PanelMsg::ToggleNotifications))),
            ));
        } else {
            items.push(note("notifications are not available on this system."));
        }
        if self.background.has_tray() {
            items.push(setting(
                "keep running when closed",
                "closing the window leaves witchat in the tray, still relaying for the mesh and receiving messages. quit from the tray icon.",
                Some(cards::switch(!self.social.quit_on_close, Message::Panel(PanelMsg::ToggleBackground))),
            ));
        }
        if crate::autostart::supported() {
            let about = if self.background.has_tray() {
                "witchat starts in the tray when you log in, so phones can reach this PC without opening it."
            } else {
                "witchat opens when you log in, so phones can reach this PC."
            };
            items.push(setting(
                "start at login",
                about,
                Some(cards::switch(self.background.autostart, Message::Panel(PanelMsg::ToggleAutostart))),
            ));
        }
        items.push(setting(
            "stay awake while relaying",
            "while plugged in, this PC does not fall asleep on its own, so phones nearby keep a relay. closing the lid or choosing sleep still works; on battery it sleeps as usual.",
            Some(cards::switch(self.social.stay_awake, Message::Panel(PanelMsg::ToggleStayAwake))),
        ));
        items.push(setting(
            "share internet with the mesh",
            "phones nearby with no connection of their own can post and read location channels through this PC. it carries only public location chat that is already signed on the phone; it cannot read or change it.",
            Some(cards::switch(self.social.share_internet, Message::Panel(PanelMsg::ToggleShareInternet))),
        ));
        items
    }
}

pub(super) fn note(body: &str) -> Element<'_, Message> {
    text(body).size(12).color(theme::p().gray).into()
}

pub(super) fn setting<'a>(
    title: &'a str,
    about: &'a str,
    control: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    setting_with(title, note(about), control)
}

pub(super) fn setting_with<'a>(
    title: &'a str,
    about: Element<'a, Message>,
    control: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let words = column![text(title).size(14).color(theme::p().green), about].spacing(2);
    match control {
        Some(control) => row![words.width(Length::Fill), control].spacing(16).align_y(Alignment::Center).into(),
        None => words.into(),
    }
}

/// `label  value  [copy]`; `copy` is the raw value when it differs from the shown one.
fn copy_row(label: &str, shown: String, copy: Option<String>) -> Element<'_, Message> {
    let mut line = row![
        container(text(label).size(12).color(theme::p().gray)).width(100),
        text(shown.clone()).size(13).color(theme::p().orange).width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if !shown.is_empty() {
        line = line.push(cards::small_button("copy", Message::Panel(PanelMsg::Copy(copy.unwrap_or(shown)))));
    }
    line.into()
}

fn relay_row(url: &str, remove: Option<Message>) -> Element<'_, Message> {
    let tail: Element<'_, Message> = match remove {
        Some(msg) => cards::small_button("remove", msg),
        None => text("built in").size(11).color(theme::p().gray).into(),
    };
    row![text(url).size(13).color(theme::p().green_soft).width(Length::Fill), tail].align_y(Alignment::Center).into()
}

/// The wipe question, shown under the panel header while it is pending.
fn wipe_confirm<'a>() -> Element<'a, Message> {
    row![
        text("wipe identity, chats, and peers?").size(14).font(BOLD).color(theme::p().alert),
        button(text("wipe").size(12).font(BOLD))
            .on_press(Message::Panel(PanelMsg::WipeNow))
            .padding([4, 12])
            .style(theme::accent_button),
        button(text("cancel").size(12))
            .on_press(Message::Panel(PanelMsg::AskWipe(false)))
            .padding([4, 12])
            .style(theme::accent_button),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}
