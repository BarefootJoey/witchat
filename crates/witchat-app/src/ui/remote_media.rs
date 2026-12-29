//! iOS sends DM and group photos and voice notes over Nostr as an encrypted
//! remote media marker (`[bitchat-media:v1:<base64url JSON>]`, iOS
//! `EncryptedRemoteMedia`): a Blossom URL plus the AES key. Witchat cannot
//! fetch them, so the line says what arrived instead. That also keeps the
//! key out of the chat view and saved history.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use witchat_core::ChatLine;

/// iOS `EncryptedRemoteMedia.markerPrefix` and `markerSuffix`.
const PREFIX: &str = "[bitchat-media:v1:";
const SUFFIX: &str = "]";

/// What a line that is only a remote media marker shows instead, by the
/// MIME type it names (`m`), or `None` for any other line.
pub(super) fn remote_media_note(content: &str) -> Option<&'static str> {
    let payload = content.trim().strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    if payload.is_empty() {
        return None;
    }
    let mime = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()
        .and_then(|json| serde_json::from_slice::<serde_json::Value>(&json).ok())
        .and_then(|v| v.get("m").and_then(|m| m.as_str()).map(str::to_ascii_lowercase))
        .unwrap_or_default();
    Some(if mime.starts_with("image/") {
        "sent a photo over the internet; open it on a phone, witchat cannot download it yet"
    } else if mime.starts_with("audio/") {
        "sent a voice note over the internet; open it on a phone, witchat cannot download it yet"
    } else {
        "sent media over the internet; open it on a phone, witchat cannot download it yet"
    })
}

/// A received line that is only a marker shows the note instead. Our own
/// lines never carry one (witchat sends no remote media).
pub(super) fn hide_remote_media(line: &mut ChatLine) {
    if line.is_self {
        return;
    }
    if let Some(note) = remote_media_note(&line.content) {
        line.content = note.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(content: String, is_self: bool) -> ChatLine {
        ChatLine {
            id: "x".into(),
            from: "bob".into(),
            peer_id: None,
            content,
            timestamp_ms: 1,
            is_self,
            is_private: true,
        }
    }

    #[test]
    fn only_received_marker_lines_are_replaced() {
        let raw = marker(r#"{"m":"image/jpeg"}"#);
        let mut theirs = line(raw.clone(), false);
        hide_remote_media(&mut theirs);
        assert!(theirs.content.contains("photo"));
        let mut ours = line(raw.clone(), true);
        hide_remote_media(&mut ours);
        assert_eq!(ours.content, raw);
        let mut plain = line("hello".into(), false);
        hide_remote_media(&mut plain);
        assert_eq!(plain.content, "hello");
    }

    fn marker(json: &str) -> String {
        format!("{PREFIX}{}{SUFFIX}", URL_SAFE_NO_PAD.encode(json))
    }

    #[test]
    fn a_marker_is_named_by_its_kind() {
        assert!(remote_media_note(&marker(r#"{"m":"image/jpeg","k":"x"}"#)).unwrap().contains("photo"));
        assert!(remote_media_note(&marker(r#"{"m":"AUDIO/mp4"}"#)).unwrap().contains("voice note"));
        assert!(remote_media_note(&marker(r#"{"m":"application/pdf"}"#)).unwrap().contains("sent media"));
        assert!(remote_media_note(&format!("  {}\n", marker(r#"{"m":"image/png"}"#))).unwrap().contains("photo"));
    }

    #[test]
    fn a_marker_that_does_not_parse_still_hides_its_text() {
        let note = remote_media_note("[bitchat-media:v1:not base64!]").unwrap();
        assert!(note.contains("sent media"));
        assert!(remote_media_note(&format!("{PREFIX}{}{SUFFIX}", URL_SAFE_NO_PAD.encode("[]"))).is_some());
    }

    #[test]
    fn other_lines_are_left_alone() {
        assert_eq!(remote_media_note("hello"), None);
        assert_eq!(remote_media_note("[bitchat-media:v1:]"), None, "empty payload");
        assert_eq!(remote_media_note("[bitchat-media:v1:abc"), None, "no closing bracket");
        assert_eq!(remote_media_note("see [bitchat-media:v1:abc]"), None, "not alone on the line");
        assert_eq!(remote_media_note("[bitchat-media:v2:abc]"), None);
    }
}
