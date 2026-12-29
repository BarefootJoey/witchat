//! PKCS#7-style padding from `MessagePadding.swift`.

pub const BLOCK_SIZES: [usize; 4] = [256, 512, 1024, 2048];

pub fn pad(data: &[u8], target_size: usize) -> Vec<u8> {
    let needed = target_size.saturating_sub(data.len());
    if needed == 0 || needed > 255 {
        return data.to_vec();
    }
    let mut out = data.to_vec();
    out.extend(std::iter::repeat_n(needed as u8, needed));
    out
}

pub fn unpad(data: &[u8]) -> Vec<u8> {
    let Some(&last) = data.last() else {
        return Vec::new();
    };
    let padding_length = last as usize;
    if padding_length == 0 || padding_length > data.len() {
        return data.to_vec();
    }
    let start = data.len() - padding_length;
    if data[start..].iter().any(|b| *b != last) {
        return data.to_vec();
    }
    data[..start].to_vec()
}

/// The 1.x rule: wire padding and the signing preimage. iOS 1.x, iOS 2.1.1
/// and later, and Android sign and verify with it (`signingBlockSize`).
pub fn optimal_block_size(data_size: usize) -> usize {
    let total = data_size + 16;
    for block in BLOCK_SIZES {
        if total <= block {
            return block;
        }
    }
    data_size
}

/// The 256-byte stride iOS 2.0.0 and 2.1.0 padded with, on the wire and in
/// the signing preimage. Only verification uses it, as a second preimage
/// (upstream permissionlesstech/bitchat#2020); we never sign or send with it.
pub fn stride_block_size(data_size: usize) -> usize {
    (1..=8).map(|k| k * 256).find(|&block| data_size <= block).unwrap_or(data_size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pad_needs_1_to_255_bytes() {
        assert_eq!(pad(&[9; 10], 10), vec![9; 10], "already at target");
        assert_eq!(pad(&[9; 10], 5), vec![9; 10], "past target");
        assert_eq!(pad(&[9; 10], 11), [vec![9; 10], vec![1]].concat());
        assert_eq!(pad(&[], 255), vec![255; 255]);
        assert_eq!(pad(&[], 256), Vec::<u8>::new(), "256 bytes of padding cannot be expressed");
    }

    #[test]
    fn unpad_may_strip_everything() {
        assert_eq!(unpad(&[3, 3, 3]), Vec::<u8>::new());
        assert_eq!(unpad(&[4, 4, 4]), vec![4, 4, 4], "claims more than is there");
    }
}
