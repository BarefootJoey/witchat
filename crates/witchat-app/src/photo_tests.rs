use super::*;
use image::{GenericImageView, Rgba, RgbaImage};

fn png(image: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    image.write_to(&mut Cursor::new(&mut out), ImageFormat::Png).unwrap();
    out
}

fn jpeg(image: &RgbaImage, quality: u8) -> Vec<u8> {
    let rgb = DynamicImage::ImageRgba8(image.clone()).to_rgb8();
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, quality).encode_image(&rgb).unwrap();
    out
}

fn gradient(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, 255]))
}

/// Pseudo-random pixels: hard to compress, so the quality search runs out.
fn noise(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let v = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(2_246_822_519);
        Rgba([(v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8, 255])
    })
}

fn sent(bytes: &[u8]) -> DynamicImage {
    image::load_from_memory_with_format(bytes, ImageFormat::Jpeg).expect("a JPEG goes out")
}

#[test]
fn a_big_photo_goes_out_as_a_small_jpeg_at_most_448_px() {
    let out = shrink(&png(&gradient(2000, 1500))).unwrap();
    assert!(out.len() <= TARGET_BYTES, "{} bytes", out.len());
    assert_eq!(sent(&out).dimensions(), (448, 336));

    let out = shrink(&jpeg(&gradient(1500, 2000), 95)).unwrap();
    assert_eq!(sent(&out).dimensions(), (336, 448), "a JPEG source is shrunk too");
}

#[test]
fn a_small_photo_is_reencoded_but_never_enlarged() {
    let source = png(&gradient(448, 100));
    let out = shrink(&source).unwrap();
    assert_eq!(sent(&out).dimensions(), (448, 100));
    let out = shrink(&png(&gradient(120, 80))).unwrap();
    assert_eq!(sent(&out).dimensions(), (120, 80));
}

/// A fake encoder: `size(q)` bytes, each byte the quality in percent, so the
/// output says which quality was kept. Records every quality asked for.
fn fake<'a>(size: impl Fn(u8) -> usize + 'a, asked: &'a mut Vec<u8>) -> impl FnMut(f32) -> Result<Vec<u8>> + 'a {
    move |q| {
        let pct = (q * 100.0).round() as u8;
        asked.push(pct);
        Ok(vec![pct; size(pct)])
    }
}

#[test]
fn the_first_encode_is_kept_when_it_fits() {
    let mut asked = Vec::new();
    let out = search_quality(fake(|_| TARGET_BYTES, &mut asked)).unwrap();
    assert_eq!((out[0], out.len(), asked), (82, TARGET_BYTES, vec![82]), "exactly the target fits");
}

#[test]
fn the_search_halves_three_times_and_keeps_the_best_that_fits() {
    // Fits at or below 0.60: 0.82 no, 0.56 yes, 0.69 no, 0.625 no.
    let mut asked = Vec::new();
    let out = search_quality(fake(|q| if q <= 60 { 40_000 } else { 50_000 }, &mut asked)).unwrap();
    assert_eq!(asked, [82, 56, 69, 63]);
    assert_eq!(out[0], 56);

    // Fits only low: 0.56 no, 0.43 no, 0.365 yes.
    let mut asked = Vec::new();
    let out = search_quality(fake(|q| if q <= 40 { 40_000 } else { 50_000 }, &mut asked)).unwrap();
    assert_eq!(asked, [82, 56, 43, 37]);
    assert_eq!(out[0], 37);
}

#[test]
fn when_nothing_fits_the_smallest_encode_goes_out() {
    // Sizes fall with quality: the 0.30 floor is the smallest.
    let mut asked = Vec::new();
    let out = search_quality(fake(|q| 50_000 + usize::from(q) * 10, &mut asked)).unwrap();
    assert_eq!(asked, [82, 56, 43, 37, 30]);
    assert_eq!(out[0], 30);

    // An odd encoder whose mid quality beats the floor: the smallest wins.
    let mut asked = Vec::new();
    let out = search_quality(fake(|q| if q == 43 { 46_000 } else { 60_000 - usize::from(q) }, &mut asked)).unwrap();
    assert_eq!(out[0], 43);

    // A tie with the floor keeps the earlier encode, as iOS (`<`, not `<=`).
    let mut asked = Vec::new();
    let out = search_quality(fake(|q| if q == 82 { 60_000 } else { 50_000 }, &mut asked)).unwrap();
    assert_eq!(out[0], 56);
}

#[test]
fn a_real_noisy_photo_still_goes_out_within_reach() {
    let image = DynamicImage::ImageRgba8(noise(448, 448)).to_rgb8();
    let out = search_quality(|q| encode(&image, q)).unwrap();
    assert!(out.len() <= encode(&image, QUALITY).unwrap().len());
    assert!(out.starts_with(&[0xFF, 0xD8]));
}

#[test]
fn transparent_pixels_come_out_black_as_on_ios() {
    let mut image = RgbaImage::from_pixel(2, 1, Rgba([255, 255, 255, 0]));
    image.put_pixel(1, 0, Rgba([200, 100, 50, 255]));
    let rgb = opaque(&DynamicImage::ImageRgba8(image));
    assert_eq!(rgb.get_pixel(0, 0).0, [0, 0, 0]);
    assert_eq!(rgb.get_pixel(1, 0).0, [200, 100, 50]);
    let half = opaque(&DynamicImage::ImageRgba8(RgbaImage::from_pixel(1, 1, Rgba([255, 255, 255, 128]))));
    assert_eq!(half.get_pixel(0, 0).0, [128, 128, 128]);
}

#[test]
fn anything_but_a_photo_is_refused() {
    assert!(shrink(b"not an image at all").is_err());
    assert!(shrink(b"%PDF-1.4 hello").is_err());
}

/// A JPEG with an EXIF APP1 segment carrying only an orientation tag.
fn with_orientation(jpeg: &[u8], orientation: u16, big_endian: bool) -> Vec<u8> {
    let w16 = |v: u16| if big_endian { v.to_be_bytes() } else { v.to_le_bytes() };
    let w32 = |v: u32| if big_endian { v.to_be_bytes() } else { v.to_le_bytes() };
    let mut tiff = Vec::new();
    tiff.extend_from_slice(if big_endian { b"MM" } else { b"II" });
    tiff.extend_from_slice(&w16(42));
    tiff.extend_from_slice(&w32(8));
    tiff.extend_from_slice(&w16(3)); // three entries, orientation last
    for (tag, value) in [(0x010F_u16, 7_u16), (0x0110, 9), (0x0112, orientation)] {
        tiff.extend_from_slice(&w16(tag));
        tiff.extend_from_slice(&w16(3)); // SHORT
        tiff.extend_from_slice(&w32(1));
        tiff.extend_from_slice(&w16(value));
        tiff.extend_from_slice(&[0, 0]);
    }
    // No next-IFD offset: the segment ends right after the orientation value,
    // so a segment read even 2 bytes short loses it.
    let mut body = b"Exif\0\0".to_vec();
    body.extend_from_slice(&tiff);
    let len = u16::try_from(body.len() + 2).unwrap();
    let mut out = jpeg[..2].to_vec();
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&body);
    out.extend_from_slice(&jpeg[2..]);
    out
}

#[test]
fn the_exif_orientation_is_read_in_either_byte_order() {
    let plain = jpeg(&gradient(8, 4), 90);
    assert_eq!(exif_orientation(&plain), 1, "no EXIF: upright");
    assert_eq!(exif_orientation(&with_orientation(&plain, 6, true)), 6);
    assert_eq!(exif_orientation(&with_orientation(&plain, 8, false)), 8);
    assert_eq!(exif_orientation(b"\x89PNG"), 1);
    assert_eq!(exif_orientation(&[0xFF, 0xD8, 0xFF, 0xE1, 0x00]), 1, "a cut-off segment is ignored");
}

#[test]
fn the_exif_segment_is_found_only_where_it_really_is() {
    let app1 = with_orientation(&[0xFF, 0xD8], 6, true);
    assert_eq!(exif_orientation(&app1), 6, "the segment ends the buffer exactly");
    let app0 = [0xFF, 0xE0, 0x00, 0x06, b'J', b'F', b'I', b'F'];
    let after_app0 = [&[0xFF, 0xD8][..], &app0, &app1[2..]].concat();
    assert_eq!(exif_orientation(&after_app0), 6, "found past an earlier segment");
    for stop in [0xDA, 0xD9] {
        let late = [&[0xFF, 0xD8, 0xFF, stop, 0x00, 0x02][..], &app1[2..]].concat();
        assert_eq!(exif_orientation(&late), 1, "nothing after marker {stop:#x} is metadata");
    }
}

#[test]
fn a_sideways_phone_photo_goes_out_upright() {
    let source = with_orientation(&jpeg(&gradient(800, 600), 90), 6, true);
    assert_eq!(sent(&shrink(&source).unwrap()).dimensions(), (336, 448));
}

#[test]
fn every_orientation_turns_the_right_way() {
    // A 3x2 image, red only in the top-left corner, so all eight differ.
    let mut image = RgbaImage::from_pixel(3, 2, Rgba([0, 0, 255, 255]));
    image.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
    let base = DynamicImage::ImageRgba8(image);
    let red = |img: &DynamicImage| -> (u32, u32, (u32, u32)) {
        let at = (0..img.width())
            .flat_map(|x| (0..img.height()).map(move |y| (x, y)))
            .find(|&(x, y)| img.get_pixel(x, y).0[0] == 255)
            .unwrap();
        (img.width(), img.height(), at)
    };
    let expected = [
        (1, (3, 2, (0, 0))),
        (2, (3, 2, (2, 0))),
        (3, (3, 2, (2, 1))),
        (4, (3, 2, (0, 1))),
        (5, (2, 3, (0, 0))),
        (6, (2, 3, (1, 0))),
        (7, (2, 3, (1, 2))),
        (8, (2, 3, (0, 2))),
    ];
    for (orientation, want) in expected {
        assert_eq!(red(&upright(base.clone(), orientation)), want, "orientation {orientation}");
    }
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let body = [&kind[..], data].concat();
    let crc = body.iter().fold(!0u32, |mut crc, &byte| {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
        crc
    });
    let len = u32::try_from(data.len()).unwrap();
    [&len.to_be_bytes()[..], &body, &(!crc).to_be_bytes()].concat()
}

/// A PNG signature, header and an empty data chunk: the dimensions can be
/// read, the pixels cannot.
fn png_header(width: u32, height: u32) -> Vec<u8> {
    let ihdr = [&width.to_be_bytes()[..], &height.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
    [&b"\x89PNG\r\n\x1a\n"[..], &png_chunk(b"IHDR", &ihdr), &png_chunk(b"IDAT", &[])].concat()
}

#[test]
fn more_than_100_million_pixels_is_refused_before_decoding() {
    let too_many = shrink(&png_header(10_001, 10_000)).unwrap_err().to_string();
    assert!(too_many.contains("too large"), "{too_many}");
    let at_limit = shrink(&png_header(10_000, 10_000)).unwrap_err().to_string();
    assert!(!at_limit.contains("too large"), "exactly 100 M passes the size check: {at_limit}");
    let narrow = shrink(&png_header(16_000, 2)).unwrap_err().to_string();
    assert!(!narrow.contains("too large"), "few pixels, long side within limit: {narrow}");
    assert_eq!(MAX_SOURCE_BYTES, 10_485_760);
}

#[test]
fn a_picture_past_the_ios_limits_is_refused() {
    // Width over 16,384 px.
    let wide = png(&RgbaImage::new(MAX_SOURCE_SIDE + 1, 1));
    assert!(shrink(&wide).is_err());
    let edge = png(&RgbaImage::new(MAX_SOURCE_SIDE, 1));
    assert!(shrink(&edge).is_ok(), "exactly the limit is fine");
}
