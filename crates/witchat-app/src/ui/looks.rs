//! Settings → APPEARANCE: the light/dark choice, applied to the palette,
//! and the OS preference re-read whenever witchat regains focus (the
//! user changed it in system settings and came back).

use super::panel::setting_with;
use super::{App, Message};
use crate::appearance::{self, Scheme, Transcript};
use crate::theme;
use iced::widget::{button, row, text};
use iced::{Element, Task};

#[derive(Debug, Clone)]
pub(super) enum LookMsg {
    Pick(Scheme),
    Layout(Transcript),
    /// The OS preference, read off the GUI thread.
    System(Option<bool>),
}

impl App {
    /// Draw with the palette the choice and the OS preference call for.
    pub(super) fn apply_look(&self) {
        theme::set_dark(self.social.appearance.is_dark(self.system_dark));
    }

    /// Re-read the OS preference, when it matters.
    pub(super) fn reread_system_scheme(&self) -> Task<Message> {
        if self.social.appearance != Scheme::System {
            return Task::none();
        }
        Task::perform(
            async { tokio::task::spawn_blocking(appearance::system_prefers_dark).await.ok().flatten() },
            |dark| Message::Look(LookMsg::System(dark)),
        )
    }

    pub(super) fn on_look(&mut self, msg: LookMsg) -> Task<Message> {
        match msg {
            LookMsg::Pick(scheme) => {
                self.social.appearance = scheme;
                self.save_social();
                self.apply_look();
                return self.reread_system_scheme();
            }
            LookMsg::Layout(transcript) => {
                self.social.transcript = transcript;
                self.save_social();
            }
            LookMsg::System(dark) => {
                self.system_dark = dark;
                self.apply_look();
            }
        }
        Task::none()
    }

    pub(super) fn appearance_section(&self) -> Vec<Element<'_, Message>> {
        let schemes = Scheme::ALL.map(|s| (s.label(), s == self.social.appearance, LookMsg::Pick(s)));
        let layouts = Transcript::ALL.map(|t| (t.label(), t == self.social.transcript, LookMsg::Layout(t)));
        vec![
            setting_with(
                "theme",
                super::panel::note("system follows your computer's light or dark setting."),
                Some(chips(schemes)),
            ),
            setting_with(
                "style",
                super::panel::note("matrix is the terminal stream. bubbles puts your messages on the right and everyone else's on the left, each in its author's color."),
                Some(chips(layouts)),
            ),
        ]
    }
}

/// One chip per option, the current one marked.
fn chips<const N: usize>(options: [(&'static str, bool, LookMsg); N]) -> Element<'static, Message> {
    let mut chips = row![].spacing(6);
    for (label, current, msg) in options {
        let chip = button(text(label).size(12)).padding([3, 10]).on_press(Message::Look(msg));
        chips = chips.push(chip.style(theme::conv_button(current)));
    }
    chips.into()
}
