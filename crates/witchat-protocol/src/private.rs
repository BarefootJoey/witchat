//! Private-message TLV from `PrivateMessagePacket`.

const TLV_MESSAGE_ID: u8 = 0x00;
const TLV_CONTENT: u8 = 0x01;
/// iOS 2.2 `extendedContent`: a two-byte big-endian length. Sent only over
/// Nostr, for a lone `[bitchat-media:v1:…]` marker that outgrows 255 bytes.
const TLV_EXTENDED_CONTENT: u8 = 0x02;
/// One-byte TLV length; official clients reject longer DM bodies.
pub const MAX_PRIVATE_CONTENT_BYTES: usize = 255;
/// iOS `PrivateMessagePacket.maxExtendedContentUTF8Bytes`.
pub const MAX_EXTENDED_CONTENT_BYTES: usize = 16_000;

/// Most pieces one DM may split into (about 4 KB). Witchat splits where iOS
/// refuses anything over 255 bytes; past this a paste becomes a flood that
/// overruns the per-peer outbox and the Bluetooth link (lab, 18 Dec 2026).
pub const MAX_PRIVATE_PARTS: usize = 16;

/// True when `content` splits into at most [`MAX_PRIVATE_PARTS`] pieces.
pub fn private_fits(content: &str) -> bool {
    split_private_content(content).len() <= MAX_PRIVATE_PARTS
}

/// Split DM text into official-size chunks on UTF-8 boundaries, preferring
/// to break after whitespace so words stay whole.
pub fn split_private_content(content: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut rest = content;
    while rest.len() > MAX_PRIVATE_CONTENT_BYTES {
        let mut cut = MAX_PRIVATE_CONTENT_BYTES;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        if let Some(space) = rest[..cut].rfind(char::is_whitespace) {
            if space > 0 {
                cut = space + rest[space..].chars().next().map_or(1, char::len_utf8);
            }
        }
        chunks.push(rest[..cut].trim_end().to_string());
        rest = &rest[cut..];
    }
    let tail = rest.trim_end();
    if !tail.is_empty() || chunks.is_empty() {
        chunks.push(tail.to_string());
    }
    chunks
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateMessage {
    pub message_id: String,
    pub content: String,
}

impl PrivateMessage {
    pub fn encode(&self) -> Option<Vec<u8>> {
        let id = self.message_id.as_bytes();
        let content = self.content.as_bytes();
        if id.len() > 255 || content.len() > 255 {
            return None;
        }
        let mut data = Vec::new();
        data.push(TLV_MESSAGE_ID);
        data.push(id.len() as u8);
        data.extend_from_slice(id);
        data.push(TLV_CONTENT);
        data.push(content.len() as u8);
        data.extend_from_slice(content);
        Some(data)
    }

    /// iOS 2.2 `PrivateMessagePacket.decode`: tags `0x00` and `0x01` with a
    /// one-byte length, `0x02` with two bytes (at most 16,000). A lone byte
    /// after the last field ends the walk; an unknown tag, a field that runs
    /// past the end, bad UTF-8, or a second id or content is refused.
    pub fn decode(data: &[u8]) -> Option<Self> {
        let mut offset = 0;
        let mut message_id = None;
        let mut content = None;
        while offset + 2 <= data.len() {
            let typ = data[offset];
            offset += 1;
            let length = match typ {
                TLV_MESSAGE_ID | TLV_CONTENT => {
                    offset += 1;
                    data[offset - 1] as usize
                }
                TLV_EXTENDED_CONTENT => {
                    let bytes = data.get(offset..offset + 2)?;
                    offset += 2;
                    let length = u16::from_be_bytes([bytes[0], bytes[1]]) as usize;
                    if length > MAX_EXTENDED_CONTENT_BYTES {
                        return None;
                    }
                    length
                }
                _ => return None,
            };
            let value = data.get(offset..offset + length)?;
            offset += length;
            let text = String::from_utf8(value.to_vec()).ok()?;
            let slot = if typ == TLV_MESSAGE_ID { &mut message_id } else { &mut content };
            if slot.replace(text).is_some() {
                return None;
            }
        }
        Some(Self { message_id: message_id?, content: content? })
    }
}

#[cfg(test)]
#[path = "private_tests.rs"]
mod tests;
