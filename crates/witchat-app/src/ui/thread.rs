//! The message thread and composer.

use super::actions::mentions;
use super::markup;
use super::status_mark::{status_mark, Tone};
use super::view::{BOLD, ITALIC, SYMBOL};
use super::{App, Message};
use crate::appearance::Transcript;
use crate::inbox::{Conversation, Entry, Media};
use crate::theme;
use chrono::NaiveDate;
use iced::widget::text::Span;
use iced::widget::{
    button, column, container, image, rich_text, row, scrollable, span, text, text_input, tooltip, Space,
};
use iced::{Alignment, ContentFit, Element, Font, Length};
use std::time::Duration;
use witchat_protocol::MediaKind;

/// iOS shows photos as roughly phone-width thumbnails; this fits the pane.
const PREVIEW_WIDTH: f32 = 280.0;
/// The transcript's side padding.
const THREAD_PAD_X: f32 = 16.0;
impl App {
    pub(super) fn thread(&self) -> Element<'_, Message> {
        let visible = self.inbox.visible(&self.selected);
        if visible.is_empty() {
            let hint = match self.selected {
                Conversation::Mesh => "* no #mesh messages yet - say hi to everyone nearby",
                Conversation::Dm(_) => "* just type - witchat secures the chat and sends once ready",
                Conversation::Geo(_) => "* nobody has posted in this area yet - messages go to Nostr relays near it",
                Conversation::GeoDm { .. } => {
                    "* private between your key for this area and theirs - gift-wrapped over Nostr, not linked to your mesh identity"
                }
                Conversation::Group(_) => {
                    "* sealed with the group's key; every node carries it, only members read it. members in range get each new key"
                }
            };
            return container(text(hint).size(13).color(theme::p().gray).font(ITALIC))
                .padding(16)
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }
        let bubbles = self.social.transcript == Transcript::Bubbles;
        // The thread fills the window beside the sidebar.
        let pane_width = self.window_width - super::view::SIDEBAR_WIDTH;
        let stamps: Vec<u64> = visible.iter().map(|e| e.line.timestamp_ms).collect();
        let today = chrono::Local::now().date_naive();
        let max_width = super::bubbles::max_width(pane_width - 2.0 * THREAD_PAD_X);
        let mut rows: Vec<Element<'static, Message>> = Vec::with_capacity(visible.len());
        let mut previous: Option<&Entry> = None;
        for (entry, day) in visible.into_iter().zip(day_breaks(&stamps, today)) {
            if let Some(day) = day {
                rows.push(day_separator(day, today));
            }
            let show_name = super::bubbles::starts_run(previous, entry, day.is_some());
            let row = self.line_row(entry, bubbles, show_name, max_width);
            rows.push(super::copy_line::right_click_copies(row, &entry.line.content));
            previous = Some(entry);
        }
        let spacing = if bubbles { 6 } else { 3 };
        scrollable(column(rows).spacing(spacing).padding([12.0, THREAD_PAD_X]))
            .anchor_bottom()
            .height(Length::Fill)
            .style(theme::scrollbar)
            .into()
    }

    /// `<@nick> content [HH:MM:SS]`, like iOS `ChatMessageFormatter`, or
    /// a bubble. `show_name` heads a run of one sender's bubbles.
    fn line_row(&self, entry: &Entry, bubbles: bool, show_name: bool, max_width: f32) -> Element<'static, Message> {
        let line = &entry.line;
        let stamp = format!(" [{}]", format_stamp(line.timestamp_ms));
        if entry.system {
            let spans: Vec<Span<'static, Message>> = vec![
                span(format!("* {}", line.content)).color(theme::p().gray).font(ITALIC),
                span(stamp).color(theme::p().gray).size(10),
            ];
            return rich(spans).size(14).into();
        }
        // A private /hug or /slap reads as a notice; a public one stays
        // under its sender's name in italics (iOS, upstream #1662).
        let action = super::action_line::parse(&line.content, &line.from, line.is_private);
        if let (true, Some(action)) = (line.is_private, &action) {
            let mut spans: Vec<Span<'static, Message>> = vec![
                span(format!("* {} *", action.content)).color(theme::p().gray).font(ITALIC),
                span(stamp).color(theme::p().gray).size(10),
            ];
            spans.extend(self.status_spans(line));
            return rich(spans).size(14).into();
        }
        let parts = self.line_parts(entry, action.as_ref());
        if bubbles {
            super::bubbles::bubble_row(parts, show_name, max_width)
        } else {
            super::matrix::matrix_row(parts)
        }
    }

    /// The pieces of a chat line both transcript styles lay out.
    fn line_parts(&self, entry: &Entry, action: Option<&super::action_line::Action>) -> super::matrix::LineParts {
        let line = &entry.line;
        let stamp = format!(" [{}]", format_stamp(line.timestamp_ms));
        let (name, color, font) = if line.is_self {
            (self.self_label(), theme::p().orange, BOLD)
        } else {
            (self.sender_name(line), theme::peer_color(color_seed(&self.selected, line)), Font::MONOSPACE)
        };
        let mut tail = vec![span(stamp).color(theme::p().gray).size(10)];
        tail.extend(self.status_spans(line));
        let voice = entry.media.as_ref().filter(|m| m.kind == MediaKind::Audio).map(|media| {
            let playing = self.voice.playing() == Some(media.path.as_path());
            (voice_button(media, playing), reveal_link(media))
        });
        let mut body = Vec::new();
        let (mut chips, mut attachment) = (None, None);
        if voice.is_none() {
            let me = self.mention_name();
            let mentioned = !line.is_self && mentions(&line.content, &me);
            if let Some(action) = action {
                body.push(span(action.body.clone()).color(theme::p().green).font(ITALIC));
            } else if !crate::pay::is_payment_only(&line.content) {
                body.extend(markup::body_spans(&line.content, theme::p().green, &me, mentioned));
            }
            chips = Some(line.content.clone());
            attachment = entry.media.clone();
        }
        super::matrix::LineParts { is_self: line.is_self, name, color, font, body, tail, voice, chips, attachment }
    }

    /// Upload progress, or the DM delivery mark, for our own lines.
    fn status_spans(&self, line: &witchat_core::ChatLine) -> Vec<Span<'static, Message>> {
        let sending = if line.is_self { self.inbox.sending(&line.id) } else { None };
        let delivery = if line.is_self && line.is_private { self.inbox.delivery(&line.id) } else { None };
        let Some(mark) = status_mark(line.is_self, line.is_private, sending, delivery) else {
            return Vec::new();
        };
        let color = match mark.tone {
            Tone::Gray => theme::p().gray,
            Tone::Alert => theme::p().alert,
            Tone::GreenDim => theme::p().green_dim,
            Tone::Green => theme::p().green,
        };
        let mut spans = span(mark.text).color(color).size(11);
        if mark.symbol {
            spans = spans.font(SYMBOL);
        }
        vec![spans]
    }

    pub(super) fn composer(&self) -> Element<'_, Message> {
        let placeholder = match &self.selected {
            Conversation::Mesh => "type a message…  (/ for commands)".to_string(),
            Conversation::Dm(id) => format!("private message to {}…", self.display_name(id)),
            Conversation::Geo(cell) => format!("message everyone in #{cell}…"),
            Conversation::GeoDm { cell, pubkey } => format!("private message to {}…", self.geo_dm_name(cell, pubkey)),
            Conversation::Group(id) => format!("message {}…", self.group_name(id)),
        };
        let me = text(format!("<@{}>", self.self_label())).size(15).font(BOLD).color(theme::p().orange);
        if let Some(elapsed) = self.recorder.elapsed() {
            return container(recording_bar(me, elapsed, self.recorder.is_live()).padding([10, 14]))
                .width(Length::Fill)
                .style(theme::header_bar)
                .into();
        }
        let can_attach =
            !matches!(self.selected, Conversation::Geo(_) | Conversation::GeoDm { .. } | Conversation::Group(_));
        let attach = button(text("+").size(18).font(BOLD))
            .on_press_maybe(can_attach.then_some(Message::PickFile))
            .padding([4, 12])
            .style(theme::accent_button);
        // Floor courtesy (iOS): someone is live in #mesh. Recording still
        // works; a mesh has no arbiter, so this only discourages talk-over.
        let busy = matches!(self.selected, Conversation::Mesh).then(|| self.mesh_talkers()).flatten();
        let mic_glyph = text("🎤").size(15).font(SYMBOL);
        let mic = button(if busy.is_some() { mic_glyph.color(theme::p().orange) } else { mic_glyph })
            .on_press_maybe(can_attach.then_some(Message::RecordStart))
            .padding([5, 10])
            .style(theme::accent_button);
        let mic: Element<'_, Message> = match busy {
            Some(who) => super::chrome::tip(mic, format!("{who} is talking"), tooltip::Position::Top),
            None => mic.into(),
        };
        let input_row = row![
            me,
            attach,
            mic,
            text_input(&placeholder, &self.draft)
                .id(super::composer_id())
                .on_input(Message::DraftChanged)
                .on_paste(|v| Message::Paste(super::paste::PasteMsg::Pasted(v)))
                .on_submit(Message::Submit)
                .padding(10)
                .size(15)
                .style(theme::composer),
            button(text("send").size(14)).on_press(Message::Submit).padding([8, 14]).style(theme::accent_button),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        container(column![self.suggestion_list(), input_row].spacing(6).padding([10, 14]))
            .width(Length::Fill)
            .style(theme::header_bar)
            .into()
    }

    /// Shown instead of the thread while a file is dragged over the window.
    pub(super) fn drop_target(&self) -> Element<'_, Message> {
        let label = match &self.selected {
            Conversation::Mesh => "drop to send to everyone in #mesh".to_string(),
            Conversation::Dm(id) => format!("drop to send privately to {}", self.display_name(id)),
            Conversation::Geo(_) | Conversation::GeoDm { .. } => "location chats are text only".to_string(),
            Conversation::Group(_) => "group chats are text only".to_string(),
        };
        container(text(label).size(16).color(theme::p().green)).center(Length::Fill).style(theme::badge_outline).into()
    }
}

/// Replaces the input while a voice note records: timer, cancel, send.
/// `live` when listeners hear it as it is captured (push-to-talk).
fn recording_bar<'a>(me: text::Text<'a>, elapsed: Duration, live: bool) -> iced::widget::Row<'a, Message> {
    let max = crate::recorder::MAX_RECORDING;
    let shown = elapsed.min(max).as_millis() as u64;
    row![
        me,
        text("●").size(15).font(SYMBOL).color(theme::p().alert),
        text(format!(
            "{} {} / {}",
            if live { "live" } else { "recording" },
            crate::voice::format_duration(shown),
            crate::voice::format_duration(max.as_millis() as u64)
        ))
        .size(15)
        .color(theme::p().alert),
        Space::with_width(Length::Fill),
        button(text("cancel").size(14))
            .on_press(Message::RecordFinish(false))
            .padding([8, 14])
            .style(theme::accent_button),
        button(text("send").size(14))
            .on_press(Message::RecordFinish(true))
            .padding([8, 14])
            .style(theme::accent_button),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
}

/// Cashu / Lightning chips under a chat line. Tap hands the string to a
/// registered wallet (`cashu:` / `lightning:`) or the Cashu web redeem page.
pub(super) fn payment_chips(content: &str, indent: f32) -> Option<Element<'static, Message>> {
    let chips = crate::pay::chips(content);
    if chips.is_empty() {
        return None;
    }
    let buttons: Vec<Element<'static, Message>> = chips
        .into_iter()
        .map(|chip| {
            let url = chip.open_url();
            let copy = chip.copy_text();
            let label = match &chip {
                crate::pay::Chip::Cashu { label, memo, .. } => match memo {
                    Some(memo) => format!("{label} · {memo}"),
                    None => label.clone(),
                },
                crate::pay::Chip::Lightning { label, .. } => label.clone(),
            };
            row![
                button(text(label).size(12).color(theme::p().green))
                    .on_press(Message::OpenPayment(url))
                    .padding([6, 12])
                    .style(theme::chip_button),
                button(text("copy").size(11).color(theme::p().gray))
                    .on_press(Message::Panel(super::panel::PanelMsg::Copy(copy)))
                    .padding(0)
                    .style(theme::icon_button),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
        })
        .collect();
    Some(container(row(buttons).spacing(8)).padding(iced::Padding { left: indent, ..iced::Padding::ZERO }).into())
}

/// Inline preview for images (click opens the full file) or an "open file"
/// button, and a link to the file in Explorer for dragging elsewhere.
pub(super) fn attachment(media: &Media, indent: f32) -> Element<'static, Message> {
    let path = media.path.clone();
    let (body, padding): (Element<'static, Message>, u16) = match media.kind {
        MediaKind::Image => (
            image(image::Handle::from_path(&media.path))
                .width(Length::Fixed(PREVIEW_WIDTH))
                .content_fit(ContentFit::Contain)
                .into(),
            0,
        ),
        _ => (text("open file").size(13).color(theme::p().green).into(), 6),
    };
    container(
        row![
            button(body).on_press(Message::OpenPath(path)).padding(padding).style(theme::accent_button),
            reveal_link(media)
        ]
        .spacing(10)
        .align_y(Alignment::End),
    )
    .padding(iced::Padding { left: indent, ..iced::Padding::ZERO })
    .into()
}

/// Play/stop with the note's length. Never starts on its own: there is no
/// auto-play until a user-facing on/off setting exists.
fn voice_button(media: &Media, playing: bool) -> Element<'static, Message> {
    button(text(voice_label(playing, media.duration_ms)).size(13).font(SYMBOL).color(theme::p().green))
        .on_press(Message::PlayVoice(media.path.clone()))
        .padding([3, 8])
        .style(theme::accent_button)
        .into()
}

fn reveal_link(media: &Media) -> Element<'static, Message> {
    button(text("show in folder").size(11).color(theme::p().gray))
        .on_press(Message::RevealPath(media.path.clone()))
        .padding(0)
        .style(theme::icon_button)
        .into()
}

fn voice_label(playing: bool, duration_ms: Option<u64>) -> String {
    let icon = if playing { "■ stop" } else { "▶ play" };
    match duration_ms {
        Some(ms) => format!("{icon}  {}", crate::voice::format_duration(ms)),
        None => format!("{icon} voice note"),
    }
}

pub(super) fn rich(spans: Vec<Span<'static, Message>>) -> text::Rich<'static, Message, iced::Theme, iced::Renderer> {
    rich_text(spans).wrapping(text::Wrapping::WordOrGlyph)
}

fn local_day(ms: u64) -> Option<NaiveDate> {
    (ms > 0)
        .then(|| chrono::DateTime::from_timestamp_millis(ms as i64))
        .flatten()
        .map(|dt| dt.with_timezone(&chrono::Local).date_naive())
}

/// Where a day label goes: before the first line unless it is from today,
/// and wherever the day changes (threads span days with saved history).
fn day_breaks(stamps: &[u64], today: NaiveDate) -> Vec<Option<NaiveDate>> {
    let mut previous = Some(today);
    stamps
        .iter()
        .map(|ms| {
            let day = local_day(*ms);
            let shown = day.filter(|d| Some(*d) != previous);
            if day.is_some() {
                previous = day;
            }
            shown
        })
        .collect()
}

fn day_separator(day: NaiveDate, today: NaiveDate) -> Element<'static, Message> {
    let label = match (today - day).num_days() {
        0 => "today".to_string(),
        1 => "yesterday".to_string(),
        _ => day.format("%A, %b %-d, %Y").to_string(),
    };
    container(text(format!("— {label} —")).size(11).color(theme::p().gray))
        .center_x(Length::Fill)
        .padding([6, 0])
        .into()
}

fn format_stamp(ms: u64) -> String {
    if ms == 0 {
        return "--:--:--".into();
    }
    chrono::DateTime::from_timestamp_millis(ms as i64)
        .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M:%S").to_string())
        .unwrap_or_else(|| "--:--:--".into())
}

/// Whose color a received line's name takes. A private thread has one other
/// person, so its lines take the header's color; a location DM line carries
/// only its message id, which used to give each line its own color (iOS keys
/// the color on the sender, #1939).
fn color_seed<'a>(selected: &'a Conversation, line: &'a witchat_core::ChatLine) -> &'a str {
    match selected {
        Conversation::Dm(id) => id,
        Conversation::GeoDm { pubkey, .. } => pubkey,
        _ => line.peer_id.as_ref().map_or(line.id.as_str(), |p| p.hex.as_str()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration as Days, Local, TimeZone};

    fn noon(day: NaiveDate) -> u64 {
        let dt = Local.from_local_datetime(&day.and_hms_opt(12, 0, 0).unwrap()).unwrap();
        dt.timestamp_millis() as u64
    }

    #[test]
    fn day_labels_mark_only_changes() {
        let today = Local::now().date_naive();
        let yesterday = today - Days::days(1);
        let stamps = [noon(yesterday), noon(yesterday), noon(today), noon(today), 0];
        assert_eq!(day_breaks(&stamps, today), [Some(yesterday), None, Some(today), None, None]);
        assert_eq!(day_breaks(&[noon(today)], today), [None], "a fresh session shows no label");
    }

    #[test]
    fn a_private_thread_colors_every_line_like_its_header() {
        let line = |id: &str| witchat_core::ChatLine {
            id: id.into(),
            from: "anon#beef".into(),
            peer_id: None,
            content: "hi".into(),
            timestamp_ms: 0,
            is_self: false,
            is_private: true,
        };
        let geo = Conversation::GeoDm { cell: "9q8y".into(), pubkey: "beef".into() };
        assert_eq!(color_seed(&geo, &line("m1")), color_seed(&geo, &line("m2")));
        assert_eq!(color_seed(&geo, &line("m1")), "beef", "the header's seed");
        let dm = Conversation::Dm("aabbccddeeff0011".into());
        assert_eq!(color_seed(&dm, &line("m1")), "aabbccddeeff0011");
    }
}
