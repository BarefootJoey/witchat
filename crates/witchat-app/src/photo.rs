//! Photos are shrunk before sending, as iOS `ImageUtils.processImage`
//! (v2.2.2): turned upright, at most 448 px on the long side, and re-encoded
//! as a JPEG of about 45 KB. A photo that size goes in about 100 pieces, well
//! under the 256 that Android reassembles; the full-size original did not.
//! Re-encoding also drops the source's metadata (EXIF, GPS), as iOS does.

use anyhow::{bail, Context, Result};
use image::codecs::jpeg::{JpegDecoder, JpegEncoder};
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, RgbImage};
use std::io::Cursor;

/// iOS `maxSourceImageBytes`: the most a picked photo may weigh before shrinking.
pub(crate) const MAX_SOURCE_BYTES: usize = 10 * 1024 * 1024;
/// iOS `processImage(maxDimension: 448)`.
const MAX_SIDE: u32 = 448;
/// iOS `maxSourceDimensionPixels` and `maxSourceTotalPixels`.
const MAX_SOURCE_SIDE: u32 = 16_384;
const MAX_SOURCE_PIXELS: u64 = 100_000_000;
/// iOS `targetImageBytes`, `compressionQuality`, and the search floor.
const TARGET_BYTES: usize = 45_000;
const QUALITY: f32 = 0.82;
const FLOOR_QUALITY: f32 = 0.30;

/// A JPEG or PNG in, the JPEG to send out.
pub(crate) fn shrink(source: &[u8]) -> Result<Vec<u8>> {
    let image = decode(source)?;
    let image = upright(image, exif_orientation(source));
    let image = if image.width().max(image.height()) > MAX_SIDE {
        image.resize(MAX_SIDE, MAX_SIDE, FilterType::Lanczos3)
    } else {
        image
    };
    let rgb = opaque(&image);
    search_quality(|quality| encode(&rgb, quality))
}

fn decode(source: &[u8]) -> Result<DynamicImage> {
    let reader = image::io::Reader::new(Cursor::new(source)).with_guessed_format().context("not an image")?;
    let format = reader.format();
    let (width, height) = reader.into_dimensions().context("not a readable image")?;
    if width.max(height) > MAX_SOURCE_SIDE || u64::from(width) * u64::from(height) > MAX_SOURCE_PIXELS {
        bail!("{width}x{height} is too large a picture");
    }
    match format {
        // Decode a big phone photo at 1/2 to 1/8 scale: memory stays small.
        Some(ImageFormat::Jpeg) => {
            let mut decoder = JpegDecoder::new(Cursor::new(source)).context("not a readable JPEG")?;
            let side = u16::try_from(MAX_SIDE).unwrap_or(u16::MAX);
            decoder.scale(side, side).context("not a readable JPEG")?;
            DynamicImage::from_decoder(decoder).context("not a readable JPEG")
        }
        Some(ImageFormat::Png) => {
            image::load_from_memory_with_format(source, ImageFormat::Png).context("not a readable PNG")
        }
        _ => bail!("only JPEG and PNG photos can be shrunk"),
    }
}

/// iOS draws onto an opaque canvas, so transparent pixels come out black.
fn opaque(image: &DynamicImage) -> RgbImage {
    let rgba = image.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let over = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
        image::Rgb([over(r), over(g), over(b)])
    })
}

/// iOS: encode at 0.82; if over target, binary-search [0.30, 0.82] in three
/// encodes and keep the best that fits, else the smallest seen (or 0.30).
/// `encode` is passed in so the search can be tested with known sizes.
fn search_quality(mut encode: impl FnMut(f32) -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    let first = encode(QUALITY)?;
    if first.len() <= TARGET_BYTES {
        return Ok(first);
    }
    let (mut lo, mut hi) = (FLOOR_QUALITY, QUALITY);
    let mut best_fitting = None;
    let mut smallest = first;
    for _ in 0..3 {
        let mid = (lo + hi) * 0.5;
        let candidate = encode(mid)?;
        if candidate.len() <= TARGET_BYTES {
            best_fitting = Some(candidate);
            lo = mid;
        } else {
            if candidate.len() < smallest.len() {
                smallest = candidate;
            }
            hi = mid;
        }
    }
    if let Some(fits) = best_fitting {
        return Ok(fits);
    }
    let floor = encode(FLOOR_QUALITY)?;
    Ok(if floor.len() < smallest.len() { floor } else { smallest })
}

fn encode(image: &RgbImage, quality: f32) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let q = (quality * 100.0).round().clamp(1.0, 100.0) as u8;
    JpegEncoder::new_with_quality(&mut out, q).encode_image(image).context("could not encode the photo")?;
    Ok(out)
}

/// iOS decodes "with transform": a phone photo stored sideways is sent upright.
fn upright(image: DynamicImage, orientation: u16) -> DynamicImage {
    match orientation {
        2 => image.fliph(),
        3 => image.rotate180(),
        4 => image.flipv(),
        5 => image.rotate90().fliph(),
        6 => image.rotate90(),
        7 => image.rotate270().fliph(),
        8 => image.rotate270(),
        _ => image,
    }
}

/// The EXIF orientation (tag 0x0112 in IFD0 of a JPEG's APP1), 1 if none.
fn exif_orientation(jpeg: &[u8]) -> u16 {
    exif_segment(jpeg).and_then(orientation_in_tiff).unwrap_or(1)
}

fn exif_segment(jpeg: &[u8]) -> Option<&[u8]> {
    let mut at = 2;
    if jpeg.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    while let [0xFF, marker, hi, lo, ..] = *jpeg.get(at..)? {
        // Start of scan or end of image: no more metadata segments.
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        let len = usize::from(u16::from_be_bytes([hi, lo]));
        let body = jpeg.get(at + 4..at + 2 + len)?;
        if marker == 0xE1 {
            if let Some(tiff) = body.strip_prefix(b"Exif\0\0") {
                return Some(tiff);
            }
        }
        at += 2 + len;
    }
    None
}

fn orientation_in_tiff(tiff: &[u8]) -> Option<u16> {
    let big = match tiff.get(..2)? {
        b"MM" => true,
        b"II" => false,
        _ => return None,
    };
    let u16_at = |i: usize| -> Option<u16> {
        let b: [u8; 2] = tiff.get(i..i + 2)?.try_into().ok()?;
        Some(if big { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) })
    };
    let u32_at = |i: usize| -> Option<usize> {
        let b: [u8; 4] = tiff.get(i..i + 4)?.try_into().ok()?;
        usize::try_from(if big { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }).ok()
    };
    let ifd = u32_at(4)?;
    let count = usize::from(u16_at(ifd)?);
    (0..count).map(|n| ifd + 2 + n * 12).find(|&e| u16_at(e) == Some(0x0112)).and_then(|e| u16_at(e + 8))
}

#[cfg(test)]
#[path = "photo_tests.rs"]
mod tests;
