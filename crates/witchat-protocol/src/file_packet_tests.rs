use super::*;

fn png() -> FilePacket {
    let mut content = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    content.extend_from_slice(&[0u8; 300]);
    FilePacket { name: Some("img_1.png".into()), mime: Some("image/png".into()), content }
}

#[test]
fn roundtrips_and_validates() {
    let file = png();
    let decoded = FilePacket::decode(&file.encode().unwrap()).unwrap();
    assert_eq!(decoded, file);
    assert_eq!(decoded.validate(), Some((MediaKind::Image, "png")));
}

#[test]
fn sendable_extensions_all_have_a_mime() {
    for ext in SENDABLE_EXTENSIONS {
        assert!(mime_for_extension(ext).is_some(), "{ext}");
    }
    assert!(mime_for_extension("exe").is_none());
}

#[test]
fn rejects_mismatched_magic_and_unknown_mime() {
    let mut file = png();
    file.mime = Some("image/jpeg".into());
    assert!(file.validate().is_none());
    file.mime = Some("application/x-msdownload".into());
    assert!(file.validate().is_none());
    file.mime = None;
    assert!(file.validate().is_none());
}

#[test]
fn accepts_legacy_two_byte_content_length() {
    let mut data = vec![TAG_MIME, 0, 8];
    data.extend_from_slice(b"text/raw");
    data.extend_from_slice(&[TAG_CONTENT, 0, 3, b'a', b'b', b'c']);
    let file = FilePacket::decode(&data).unwrap();
    assert_eq!(file.content, b"abc");
}

#[test]
fn rejects_oversize_and_truncated() {
    let mut big = png();
    big.content = vec![0; MAX_FILE_BYTES + 1];
    assert!(big.encode().is_none());
    assert!(FilePacket::decode(&[TAG_NAME, 0, 9, b'x']).is_none(), "value shorter than its length");
    assert!(FilePacket::decode(&[TAG_SIZE, 0, 4, 0, 0x20, 0, 0]).is_none(), "declared size over 1 MiB");
    assert!(FilePacket::decode(&[]).is_none());
}

fn content_tlv(bytes: &[u8]) -> Vec<u8> {
    let mut d = vec![TAG_CONTENT];
    d.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    d.extend_from_slice(bytes);
    d
}

#[test]
fn encode_size_limits_are_inclusive() {
    let at_cap = FilePacket { name: None, mime: None, content: vec![1; MAX_FILE_BYTES] };
    assert_eq!(FilePacket::decode(&at_cap.encode().unwrap()).unwrap(), at_cap);
    let empty = FilePacket { content: vec![], ..at_cap };
    assert!(empty.encode().is_none());
}

#[test]
fn name_and_mime_over_u16_are_left_out() {
    let mut file = png();
    file.name = Some("n".repeat(65_535));
    file.mime = Some("m".repeat(65_535));
    assert_eq!(FilePacket::decode(&file.encode().unwrap()).unwrap(), file);
    file.name = Some("n".repeat(65_536));
    file.mime = Some("m".repeat(65_536));
    let decoded = FilePacket::decode(&file.encode().unwrap()).unwrap();
    assert_eq!((decoded.name, decoded.mime), (None, None));
}

#[test]
fn four_byte_content_length_may_end_exactly_at_the_data_end() {
    // 0x0000_0003 read as 4 bytes fits exactly; as 2 bytes it would be 0.
    let d = content_tlv(b"abc");
    assert_eq!(FilePacket::decode(&d).unwrap().content, b"abc");
}

#[test]
fn four_byte_content_length_past_the_end_falls_back_to_two() {
    // [0, 4, ...] as 4 bytes is 0x0004_6162 (far too long); as 2 it is 4.
    let d = [TAG_CONTENT, 0, 4, b'a', b'b', b'c', b'd'];
    assert_eq!(FilePacket::decode(&d).unwrap().content, b"abcd");
    // Neither reading fits.
    assert!(FilePacket::decode(&[TAG_CONTENT, 0, 9, b'a']).is_none());
}

#[test]
fn four_byte_reading_just_past_the_end_still_falls_back() {
    // Content [0] with a 2-byte length, then a 65,530-byte name: 65,537
    // bytes in all. Read as 4 bytes the content length is 0x0001_0001 =
    // 65,537, longer than the 65,532 bytes left, so the 2-byte reading wins.
    let mut d = vec![TAG_CONTENT, 0, 1, 0, TAG_NAME, 0xFF, 0xFA];
    d.extend(std::iter::repeat_n(b'a', 65_530));
    assert_eq!(d.len(), 65_537);
    let f = FilePacket::decode(&d).unwrap();
    assert_eq!((f.content, f.name.map(|n| n.len())), (vec![0], Some(65_530)));
}

#[test]
fn size_tlv_over_the_cap_rejects_in_either_width() {
    let mut ok = vec![TAG_SIZE, 0, 4];
    ok.extend_from_slice(&(MAX_FILE_BYTES as u32).to_be_bytes());
    ok.extend(content_tlv(b"x"));
    assert!(FilePacket::decode(&ok).is_some(), "4-byte size at the cap");
    let mut over = vec![TAG_SIZE, 0, 4];
    over.extend_from_slice(&(MAX_FILE_BYTES as u32 + 1).to_be_bytes());
    over.extend(content_tlv(b"x"));
    assert!(FilePacket::decode(&over).is_none(), "4-byte size over the cap");

    let mut legacy = vec![TAG_SIZE, 0, 8];
    legacy.extend_from_slice(&(MAX_FILE_BYTES as u64 + 1).to_be_bytes());
    legacy.extend(content_tlv(b"x"));
    assert!(FilePacket::decode(&legacy).is_none(), "8-byte size over the cap");

    // A size TLV of any other width is not checked.
    let mut odd = vec![TAG_SIZE, 0, 3, 0xFF, 0xFF, 0xFF];
    odd.extend(content_tlv(b"x"));
    assert!(FilePacket::decode(&odd).is_some());
}

#[test]
fn split_content_is_joined_up_to_the_cap() {
    let half = vec![9u8; MAX_FILE_BYTES / 2];
    let mut d = content_tlv(&half);
    d.extend(content_tlv(&half));
    assert_eq!(FilePacket::decode(&d).unwrap().content.len(), MAX_FILE_BYTES);
    d.extend(content_tlv(b"z"));
    assert!(FilePacket::decode(&d).is_none(), "one byte over");
}

#[test]
fn no_content_means_no_file() {
    let mut d = vec![TAG_NAME, 0, 1, b'n'];
    assert!(FilePacket::decode(&d).is_none());
    d.extend_from_slice(&[0x7E, 0, 1, 0]); // unknown TLV skipped
    d.extend(content_tlv(b"c"));
    let f = FilePacket::decode(&d).unwrap();
    assert_eq!((f.name.as_deref(), f.content.as_slice()), (Some("n"), &b"c"[..]));
}

#[test]
fn media_labels() {
    assert_eq!([MediaKind::Image, MediaKind::Audio, MediaKind::File].map(MediaKind::label), ["image", "voice", "file"]);
}

#[test]
fn extension_lookup_ignores_case() {
    assert_eq!(mime_for_extension("JPG"), Some("image/jpeg"));
    let all: Vec<_> = SENDABLE_EXTENSIONS.iter().map(|e| mime_for_extension(e).unwrap()).collect();
    assert_eq!(
        all,
        [
            "image/jpeg",
            "image/jpeg",
            "image/png",
            "image/gif",
            "image/webp",
            "audio/m4a",
            "audio/mpeg",
            "audio/wav",
            "audio/ogg",
            "application/pdf"
        ]
    );
}

fn validate(mime: &str, content: &[u8]) -> Option<(MediaKind, &'static str)> {
    FilePacket { name: None, mime: Some(mime.into()), content: content.to_vec() }.validate()
}

#[test]
fn magic_bytes_per_type() {
    let riff = |tag: &[u8]| [&b"RIFF"[..], &[0; 4], tag].concat();
    assert_eq!(validate("IMAGE/JPG", &[0xFF, 0xD8, 0xFF]), Some((MediaKind::Image, "jpg")));
    assert_eq!(validate("image/gif", b"GIF87a"), Some((MediaKind::Image, "gif")));
    assert_eq!(validate("image/gif", b"GIF89a"), Some((MediaKind::Image, "gif")));
    assert_eq!(validate("image/webp", &riff(b"WEBP")), Some((MediaKind::Image, "webp")));
    assert_eq!(validate("audio/x-wav", &riff(b"WAVE")), Some((MediaKind::Audio, "wav")));
    assert_eq!(validate("audio/wav", &riff(b"WEBP")), None, "wrong RIFF tag");
    assert_eq!(validate("audio/wav", &riff(b"WAVE")[..11]), None, "RIFF header cut");
    assert_eq!(validate("audio/x-m4a", &[0; 101]), Some((MediaKind::Audio, "m4a")));
    assert_eq!(validate("audio/aac", &[0; 100]), None, "m4a needs more than 100 bytes");
    assert_eq!(validate("audio/mp3", b"ID3"), Some((MediaKind::Audio, "mp3")));
    assert_eq!(validate("audio/mpeg", &[0xFF, 0xE0]), Some((MediaKind::Audio, "mp3")), "frame sync");
    assert_eq!(validate("audio/mpeg", &[0xFF, 0xC0]), None, "sync bits incomplete");
    assert_eq!(validate("audio/mpeg", &[0xFE, 0xE0]), None);
    assert_eq!(validate("audio/mpeg", &[0xFF]), None);
    assert_eq!(validate("audio/ogg", b"OggS"), Some((MediaKind::Audio, "ogg")));
    assert_eq!(validate("application/pdf", b"%PDF"), Some((MediaKind::File, "pdf")));
    assert_eq!(validate("application/octet-stream", &[0]), Some((MediaKind::File, "bin")));
    assert_eq!(validate("audio/mp4", b"OggS"), None, "m4a too short");
}

#[test]
fn unknown_extension_never_matches() {
    assert!(!magic_matches("exe", b"MZ"));
    assert!(!magic_matches("bin", b""));
}

#[test]
fn max_file_bytes_is_one_mib() {
    assert_eq!(MAX_FILE_BYTES, 1_048_576);
}
