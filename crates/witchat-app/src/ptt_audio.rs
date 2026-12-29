//! The audio half of push-to-talk and voice notes, free of any device:
//! microphone samples are resampled to 16 kHz mono and encoded as AAC-LC at
//! 16 kbps, the settings iOS uses for both (`PTTAudioFormat`), so live frames
//! and the finished `.m4a` sound the same on every phone.

use syom::{EncodeOptions, Encoder};

/// iOS `PTTAudioFormat.sampleRate`.
pub const SAMPLE_RATE: u32 = 16_000;
/// iOS `PTTAudioFormat.bitRate`. At this rate the encoder's per-frame ceiling
/// (budget plus half a frame of credit, about 192 B) stays under the 197 B a
/// frame may take in a 210 B burst packet, so every frame goes live.
pub const BIT_RATE: u32 = 16_000;
/// One AAC-LC frame: 1024 samples, 64 ms at 16 kHz.
pub const FRAME_MS: u32 = 64;

/// Converts interleaved microphone audio at any rate to 16 kHz mono with a
/// windowed-sinc low-pass, so speech above 8 kHz does not alias into the band.
pub struct Resampler {
    channels: usize,
    /// Input samples per output sample.
    step: f64,
    /// Cutoff in cycles per input sample.
    cutoff: f64,
    /// Kernel half-width in input samples.
    half: usize,
    /// Mono input not yet consumed, with `half` samples of history in front.
    buf: Vec<f32>,
    /// Where the next output sample falls in `buf`.
    pos: f64,
}

impl Resampler {
    pub fn new(input_rate: u32, channels: u16) -> Self {
        let step = f64::from(input_rate.max(1)) / f64::from(SAMPLE_RATE);
        // 0.46 rather than 0.5 leaves room for the window's transition band.
        let cutoff = 0.46 / step.max(1.0);
        let half = (8.0 / cutoff).ceil() as usize;
        Self { channels: usize::from(channels.max(1)), step, cutoff, half, buf: vec![0.0; half], pos: half as f64 }
    }

    /// Feed interleaved samples; returns the 16 kHz mono samples now ready.
    pub fn push(&mut self, interleaved: &[f32]) -> Vec<f32> {
        let channels = self.channels;
        self.buf.extend(interleaved.chunks_exact(channels).map(|c| c.iter().sum::<f32>() / channels as f32));
        let mut out = Vec::with_capacity((interleaved.len() as f64 / self.step / channels as f64) as usize + 1);
        while self.pos + (self.half as f64) < self.buf.len() as f64 {
            out.push(self.sample_at(self.pos));
            self.pos += self.step;
        }
        let consumed = (self.pos.floor() as usize).saturating_sub(self.half);
        self.buf.drain(..consumed.min(self.buf.len()));
        self.pos -= consumed as f64;
        out
    }

    fn sample_at(&self, t: f64) -> f32 {
        let first = (t - self.half as f64).ceil().max(0.0) as usize;
        let last = ((t + self.half as f64).floor() as usize).min(self.buf.len() - 1);
        let mut acc = 0.0f64;
        for (i, x) in self.buf.iter().enumerate().take(last + 1).skip(first) {
            acc += f64::from(*x) * self.kernel(t - i as f64);
        }
        acc as f32
    }

    /// Low-pass sinc under a Blackman window.
    fn kernel(&self, d: f64) -> f64 {
        use std::f64::consts::PI;
        let x = 2.0 * self.cutoff * d;
        let sinc = if x.abs() < 1e-9 { 1.0 } else { (PI * x).sin() / (PI * x) };
        let phase = PI * d / self.half as f64;
        let blackman = 0.42 + 0.5 * phase.cos() + 0.08 * (2.0 * phase).cos();
        2.0 * self.cutoff * sinc * blackman.max(0.0)
    }
}

/// Live encoder: 16 kHz mono in, raw AAC-LC frames (no ADTS) out, one per
/// 64 ms, ready for burst packets.
pub struct FrameEncoder {
    inner: Encoder,
}

impl FrameEncoder {
    pub fn new() -> Result<Self, String> {
        let options = EncodeOptions::raw().with_bitrate_bps(BIT_RATE);
        Encoder::new(SAMPLE_RATE, 1, &options).map(|inner| Self { inner }).map_err(|e| format!("encoder: {e}"))
    }

    /// Encode what `pcm` completes; leftover samples wait for the next call.
    pub fn push(&mut self, pcm: &[f32]) -> Result<Vec<Vec<u8>>, String> {
        let pcm = clamp(pcm);
        let mut frames = Vec::new();
        self.inner
            .feed(&[pcm.as_slice()], |f| {
                frames.push(f.au.to_vec());
                Ok(())
            })
            .map_err(|e| format!("encoder: {e}"))?;
        Ok(frames)
    }

    /// The zero-padded tail and the overlap drain.
    pub fn finish(mut self) -> Result<Vec<Vec<u8>>, String> {
        let mut frames = Vec::new();
        self.inner
            .finish(|f| {
                frames.push(f.au.to_vec());
                Ok(())
            })
            .map_err(|e| format!("encoder: {e}"))?;
        Ok(frames)
    }
}

/// A finished voice note: 16 kHz mono PCM as an AAC-LC `.m4a`.
pub fn encode_note(pcm: &[f32]) -> Result<Vec<u8>, String> {
    let options = EncodeOptions::m4a().with_bitrate_bps(BIT_RATE);
    syom::encode_with(&[clamp(pcm)], SAMPLE_RATE, &options).map_err(|e| format!("encoder: {e}"))
}

/// The encoder rejects samples outside [-1, 1] and non-finite ones; a hot mic
/// can overshoot, and silence is the honest stand-in for a NaN.
fn clamp(pcm: &[f32]) -> Vec<f32> {
    pcm.iter().map(|x| if x.is_finite() { x.clamp(-1.0, 1.0) } else { 0.0 }).collect()
}

#[cfg(test)]
#[path = "ptt_audio_tests.rs"]
mod tests;
