use super::*;
use std::f32::consts::PI;

fn tone(hz: f32, rate: u32, secs: f32, channels: usize) -> Vec<f32> {
    let n = (rate as f32 * secs) as usize;
    (0..n).flat_map(|i| std::iter::repeat_n(0.5 * (2.0 * PI * hz * i as f32 / rate as f32).sin(), channels)).collect()
}

/// RMS of the steady middle, away from the filter's start-up edge.
fn rms(x: &[f32]) -> f32 {
    let mid = &x[x.len() / 4..x.len() * 3 / 4];
    (mid.iter().map(|s| s * s).sum::<f32>() / mid.len() as f32).sqrt()
}

fn crossings(x: &[f32]) -> usize {
    let mid = &x[x.len() / 4..x.len() * 3 / 4];
    mid.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count()
}

#[test]
fn speech_band_passes_at_the_right_pitch() {
    for (rate, channels) in [(48_000, 2), (44_100, 1), (16_000, 1)] {
        let out = Resampler::new(rate, channels as u16).push(&tone(1000.0, rate, 1.0, channels));
        assert!((out.len() as i64 - 16_000).abs() < 64, "{rate}: {} samples for 1 s", out.len());
        let level = rms(&out);
        assert!((0.33..0.38).contains(&level), "{rate}: a 0.5 sine keeps its level, got {level}");
        // 1 kHz over half a second crosses zero 1000 times.
        assert!((990..=1010).contains(&crossings(&out)), "{rate}: pitch moved: {}", crossings(&out));
    }
}

#[test]
fn sound_above_8_khz_does_not_alias_in() {
    let out = Resampler::new(48_000, 1).push(&tone(12_000.0, 48_000, 1.0, 1));
    assert!(rms(&out) < 0.01, "12 kHz would fold to 4 kHz: {}", rms(&out));
}

#[test]
fn chunking_does_not_change_the_output() {
    let input = tone(700.0, 48_000, 0.5, 2);
    let whole = Resampler::new(48_000, 2).push(&input);
    let mut r = Resampler::new(48_000, 2);
    let chunked: Vec<f32> = input.chunks(960).flat_map(|c| r.push(c)).collect();
    assert_eq!(whole.len(), chunked.len());
    assert!(whole.iter().zip(&chunked).all(|(a, b)| (a - b).abs() < 1e-5));
}

#[test]
fn live_frames_fit_one_burst_packet() {
    let speechy: Vec<f32> = tone(180.0, SAMPLE_RATE, 3.0, 1)
        .iter()
        .zip(tone(2_300.0, SAMPLE_RATE, 3.0, 1))
        .enumerate()
        .map(|(i, (a, b))| (a + 0.6 * b) * if (i / 4000) % 2 == 0 { 1.0 } else { 0.1 })
        .collect();
    let mut enc = FrameEncoder::new().unwrap();
    let mut frames: Vec<Vec<u8>> = speechy.chunks(320).flat_map(|c| enc.push(c).unwrap()).collect();
    frames.extend(enc.finish().unwrap());
    // 3 s is 47 frames, plus priming and the padded tail.
    assert!((47..=50).contains(&frames.len()), "{} frames", frames.len());
    let largest = witchat_protocol::voice_burst::MAX_BURST_CONTENT - 8 - 3 - 2;
    assert!(frames.iter().all(|f| !f.is_empty() && f.len() <= largest), "{:?}", frames.iter().map(Vec::len).max());
}

#[test]
fn out_of_range_samples_are_clamped_not_refused() {
    let mut enc = FrameEncoder::new().unwrap();
    let hot = [1.7f32, f32::NAN, -3.0, f32::INFINITY].repeat(512);
    assert!(enc.push(&hot).is_ok());
    assert!(encode_note(&hot).is_ok());
}

#[test]
fn a_note_is_a_valid_m4a_of_the_right_length() {
    let bytes = encode_note(&tone(440.0, SAMPLE_RATE, 2.0, 1)).unwrap();
    let file = witchat_protocol::FilePacket {
        name: Some("voice_0123456789abcdef.m4a".into()),
        mime: Some("audio/m4a".into()),
        content: bytes.clone(),
    };
    assert!(file.validate().is_some(), "passes the BitChat MIME/magic check");
    let ms = crate::voice::m4a_duration_ms(&bytes).expect("an mp4 movie header");
    assert!((1950..=2100).contains(&ms), "{ms} ms");
    assert!(bytes.len() < 6_000, "16 kbps: about 4 KB for 2 s, got {}", bytes.len());
}
