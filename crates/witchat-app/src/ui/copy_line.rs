//! What a right-click copies from a chat line, as iOS v2.1.3
//! `MessageRowView.copyableText`: a quoted reply copies only its body, and a
//! line carrying an encrypted remote media marker copies nothing, so its
//! decryption key never reaches the system clipboard.

use iced::widget::mouse_area;
use iced::Element;

use super::panel::PanelMsg;
use super::Message;

/// iOS `EncryptedRemoteMedia.markerPrefix`.
const MEDIA_MARKER_PREFIX: &str = "[bitchat-media:v1:";

/// Wraps a chat row so a right-click copies its text. Buttons and links
/// inside the row keep their own clicks. A line that must not be copied
/// is left unwrapped.
pub(super) fn right_click_copies<'a>(row: Element<'a, Message>, content: &str) -> Element<'a, Message> {
    match copyable_text(content) {
        Some(text) => mouse_area(row).on_right_press(Message::Panel(PanelMsg::CopyMessage(text))).into(),
        None => row,
    }
}

/// The text a copy puts on the clipboard, or `None` when the line must not
/// be copied.
pub(super) fn copyable_text(content: &str) -> Option<String> {
    let candidate = reply_body(content).unwrap_or(content);
    // iOS also refuses a marker that fails to parse: any line that starts
    // with the prefix may hold a key.
    if candidate.trim().starts_with(MEDIA_MARKER_PREFIX) {
        return None;
    }
    Some(candidate.to_owned())
}

/// The body of a `> @sender: snippet\nbody` quoted reply, as iOS
/// `MessageInteractionCodec.parseReply`; `None` when `content` is not one.
fn reply_body(content: &str) -> Option<&str> {
    let rest = content.strip_prefix("> @")?;
    let (header, body) = rest.split_once('\n')?;
    let (sender, snippet) = header.split_once(": ")?;
    let body = body.trim();
    if sender.trim().is_empty() || snippet.trim().is_empty() || body.is_empty() {
        return None;
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::copyable_text;

    #[test]
    fn plain_lines_copy_as_sent() {
        assert_eq!(copyable_text("  hello mesh \n").as_deref(), Some("  hello mesh \n"));
        assert_eq!(copyable_text("").as_deref(), Some(""));
    }

    #[test]
    fn a_quoted_reply_copies_only_its_body() {
        let reply = "> @anon1234: what time is it\n  about noon \n";
        assert_eq!(copyable_text(reply).as_deref(), Some("about noon"));
    }

    #[test]
    fn a_malformed_reply_header_copies_the_whole_line() {
        for content in [
            "> @anon: no newline",
            "> @anon no colon\nbody",
            "> @anon:snippet\nbody",
            "> @ : snippet\nbody",
            "> @anon:  \nbody",
            "> @anon: snippet\n  ",
            "> anon: snippet\nbody",
        ] {
            assert_eq!(copyable_text(content).as_deref(), Some(content), "{content:?}");
        }
    }

    #[test]
    fn media_markers_never_reach_the_clipboard() {
        assert_eq!(copyable_text("[bitchat-media:v1:eyJ2IjoxfQ]"), None);
        assert_eq!(copyable_text(" \n[bitchat-media:v1:anything"), None);
        assert_eq!(copyable_text("> @anon: Photo\n[bitchat-media:v1:eyJ2IjoxfQ]"), None);
        assert_eq!(copyable_text("[bitchat-media:v2:x]").as_deref(), Some("[bitchat-media:v2:x]"));
        assert_eq!(copyable_text("see [bitchat-media:v1:x]").as_deref(), Some("see [bitchat-media:v1:x]"));
    }
}
