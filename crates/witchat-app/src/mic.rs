//! Raw microphone samples for push-to-talk and voice notes. Windows uses an
//! `AudioGraph` frame output node (no extra dependency); Linux reads the ALSA
//! `default` capture device, which PipeWire and PulseAudio both serve, so it
//! records from whichever microphone the desktop has picked.

/// Interleaved f32 samples as the device delivers them.
pub type Chunk = Vec<f32>;

/// The device's format, which the resampler converts from.
#[derive(Debug, Clone, Copy)]
pub struct Format {
    pub rate: u32,
    pub channels: u16,
}

pub use platform::Mic;

#[cfg(windows)]
mod platform {
    use super::{Chunk, Format};
    use std::sync::mpsc;
    use windows::core::{IInspectable, Interface, Ref};
    use windows::Foundation::TypedEventHandler;
    use windows::Media::Audio::{
        AudioDeviceNodeCreationStatus, AudioFrameOutputNode, AudioGraph, AudioGraphCreationStatus, AudioGraphSettings,
    };
    use windows::Media::Capture::MediaCategory;
    use windows::Media::{AudioBufferAccessMode, AudioFrame};
    use windows::Win32::System::WinRT::IMemoryBufferByteAccess;

    pub struct Mic {
        graph: AudioGraph,
    }

    impl Mic {
        /// Opens the default microphone; each audio quantum (about 10 ms)
        /// arrives on `tx`.
        pub fn open(tx: mpsc::Sender<Chunk>) -> Result<(Self, Format), String> {
            let settings = AudioGraphSettings::Create(windows::Media::Render::AudioRenderCategory::Speech)
                .map_err(|e| format!("audio: {e}"))?;
            let created =
                AudioGraph::CreateAsync(&settings).and_then(|op| op.get()).map_err(|e| format!("audio: {e}"))?;
            if created.Status().map_err(|e| format!("audio: {e}"))? != AudioGraphCreationStatus::Success {
                return Err("audio: no audio graph on this machine".into());
            }
            let graph = created.Graph().map_err(|e| format!("audio: {e}"))?;
            let input = graph
                .CreateDeviceInputNodeAsync(MediaCategory::Speech)
                .and_then(|op| op.get())
                .map_err(|e| format!("could not open the microphone: {e}"))?;
            match input.Status().map_err(|e| format!("audio: {e}"))? {
                AudioDeviceNodeCreationStatus::Success => {}
                AudioDeviceNodeCreationStatus::AccessDenied => {
                    let _ = graph.Close();
                    return Err("microphone blocked: Settings > Privacy & security > Microphone > \
                                allow desktop apps to access your microphone"
                        .into());
                }
                AudioDeviceNodeCreationStatus::DeviceNotAvailable => {
                    let _ = graph.Close();
                    return Err("no microphone found".into());
                }
                other => {
                    let _ = graph.Close();
                    return Err(format!("could not open the microphone ({})", other.0));
                }
            }
            let result = wire(&graph, &input, tx);
            if result.is_err() {
                let _ = graph.Close();
            }
            result.map(|format| (Self { graph }, format))
        }
    }

    fn wire(
        graph: &AudioGraph,
        input: &windows::Media::Audio::CreateAudioDeviceInputNodeResult,
        tx: mpsc::Sender<Chunk>,
    ) -> Result<Format, String> {
        let err = |e: windows::core::Error| format!("audio: {e}");
        let output = graph.CreateFrameOutputNode().map_err(err)?;
        input.DeviceInputNode().map_err(err)?.AddOutgoingConnection(&output).map_err(err)?;
        let props = graph.EncodingProperties().map_err(err)?;
        let format =
            Format { rate: props.SampleRate().map_err(err)?, channels: props.ChannelCount().map_err(err)? as u16 };
        // AudioGraph always runs in 32-bit float.
        let handler = TypedEventHandler::new(move |_: Ref<'_, AudioGraph>, _: Ref<'_, IInspectable>| {
            if let Some(chunk) = read(&output) {
                let _ = tx.send(chunk);
            }
            Ok(())
        });
        graph.QuantumStarted(&handler).map_err(err)?;
        graph.Start().map_err(err)?;
        Ok(format)
    }

    fn read(output: &AudioFrameOutputNode) -> Option<Chunk> {
        let frame: AudioFrame = output.GetFrame().ok()?;
        let buffer = frame.LockBuffer(AudioBufferAccessMode::Read).ok()?;
        let len = buffer.Length().ok()? as usize;
        let reference = buffer.CreateReference().ok()?;
        let access: IMemoryBufferByteAccess = reference.cast().ok()?;
        let mut data = std::ptr::null_mut();
        let mut capacity = 0u32;
        // SAFETY: GetBuffer fills a pointer to `capacity` bytes that stay valid
        // while `reference` lives; we copy out before dropping it and read no
        // more than `min(len, capacity)` bytes.
        unsafe { access.GetBuffer(&mut data, &mut capacity) }.ok()?;
        if data.is_null() {
            return None;
        }
        let bytes = len.min(capacity as usize);
        // SAFETY: see above; the region is `bytes` long and initialized.
        let raw = unsafe { std::slice::from_raw_parts(data, bytes) };
        Some(raw.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect())
    }

    impl Drop for Mic {
        fn drop(&mut self) {
            let _ = self.graph.Stop();
            let _ = self.graph.Close();
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{alsa_open_error, s16_to_f32, Chunk, Format};
    use alsa::pcm::{Access, Format as SampleFormat, HwParams, PCM};
    use alsa::{Direction, ValueOr};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::thread::JoinHandle;

    const DEVICE: &str = "default";
    /// Asked for, not required: the resampler takes what the device gives.
    const WANT_RATE: u32 = 48_000;
    const WANT_CHANNELS: u32 = 1;
    /// Short reads, close to Windows' 10 ms quantum, so live bursts flow.
    const PERIOD_US: u32 = 20_000;
    const BUFFER_US: u32 = 200_000;
    /// Longest a read waits for audio before checking for stop, so dropping
    /// the mic never hangs on a stalled device.
    const WAIT_MS: u32 = 100;

    pub struct Mic {
        stop: Arc<AtomicBool>,
        reader: Option<JoinHandle<()>>,
    }

    struct Opened {
        format: Format,
        period_frames: usize,
    }

    impl Mic {
        /// Opens the default capture device; each period (about 20 ms)
        /// arrives on `tx` as f32.
        pub fn open(tx: mpsc::Sender<Chunk>) -> Result<(Self, Format), String> {
            let pcm = PCM::new(DEVICE, Direction::Capture, false).map_err(|e| alsa_open_error(e.errno()))?;
            let opened = configure(&pcm).map_err(|e| format!("audio: {e}"))?;
            pcm.start().map_err(|e| format!("audio: {e}"))?;
            let format = opened.format;
            let samples = opened.period_frames * usize::from(format.channels);
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let reader = std::thread::Builder::new()
                .name("witchat-mic".into())
                .spawn(move || read_loop(pcm, samples, usize::from(format.channels), &flag, &tx))
                .map_err(|e| format!("audio: {e}"))?;
            Ok((Self { stop, reader: Some(reader) }, format))
        }
    }

    fn configure(pcm: &PCM) -> alsa::Result<Opened> {
        let hw = HwParams::any(pcm)?;
        hw.set_access(Access::RWInterleaved)?;
        // 16-bit is the one format every ALSA device and plugin offers.
        hw.set_format(SampleFormat::s16())?;
        hw.set_channels_near(WANT_CHANNELS)?;
        hw.set_rate_near(WANT_RATE, ValueOr::Nearest)?;
        hw.set_buffer_time_near(BUFFER_US, ValueOr::Nearest)?;
        hw.set_period_time_near(PERIOD_US, ValueOr::Nearest)?;
        pcm.hw_params(&hw)?;
        let current = pcm.hw_params_current()?;
        let invalid = || alsa::Error::unsupported("hw_params_current");
        let channels = u16::try_from(current.get_channels()?).map_err(|_| invalid())?;
        let period_frames = usize::try_from(current.get_period_size()?).map_err(|_| invalid())?;
        if channels == 0 || period_frames == 0 {
            return Err(invalid());
        }
        Ok(Opened { format: Format { rate: current.get_rate()?, channels }, period_frames })
    }

    fn read_loop(pcm: PCM, samples: usize, channels: usize, stop: &AtomicBool, tx: &mpsc::Sender<Chunk>) {
        let io = match pcm.io_i16() {
            Ok(io) => io,
            Err(err) => {
                tracing::warn!(%err, "voice: microphone not readable");
                return;
            }
        };
        let mut buf = vec![0i16; samples];
        while !stop.load(Ordering::Relaxed) {
            let ready = match pcm.wait(Some(WAIT_MS)) {
                Ok(ready) => ready,
                Err(err) => {
                    if recover(&pcm, err).is_err() {
                        break;
                    }
                    false
                }
            };
            if !ready {
                continue;
            }
            match io.readi(&mut buf) {
                Ok(frames) => {
                    let end = (frames * channels).min(buf.len());
                    if tx.send(s16_to_f32(&buf[..end])).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    if recover(&pcm, err).is_err() {
                        break;
                    }
                }
            }
        }
        let _ = pcm.drop();
    }

    /// An overrun or a suspend is recoverable; anything else ends capture.
    fn recover(pcm: &PCM, err: alsa::Error) -> Result<(), ()> {
        pcm.try_recover(err, true).map_err(|err| tracing::warn!(%err, "voice: microphone stopped"))
    }

    impl Drop for Mic {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(reader) = self.reader.take() {
                let _ = reader.join();
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::{Chunk, Format};
    use std::sync::mpsc;

    pub struct Mic;

    impl Mic {
        pub fn open(_tx: mpsc::Sender<Chunk>) -> Result<(Self, Format), String> {
            Err("voice recording is not available on this system yet".into())
        }
    }
}

/// ALSA's signed 16-bit samples as the f32 the resampler takes.
#[cfg(any(target_os = "linux", test))]
fn s16_to_f32(samples: &[i16]) -> Chunk {
    samples.iter().map(|&s| f32::from(s) / 32_768.0).collect()
}

/// Linux errno values ALSA returns when the capture device cannot open.
#[cfg(any(target_os = "linux", test))]
mod errno {
    pub const EPERM: i32 = 1;
    pub const ENOENT: i32 = 2;
    pub const ENXIO: i32 = 6;
    pub const EACCES: i32 = 13;
    pub const EBUSY: i32 = 16;
    pub const ENODEV: i32 = 19;
}

/// What to tell the user when the capture device will not open.
#[cfg(any(target_os = "linux", test))]
fn alsa_open_error(code: i32) -> String {
    match code {
        errno::ENOENT | errno::ENXIO | errno::ENODEV => "no microphone found".into(),
        errno::EBUSY => "the microphone is in use by another app".into(),
        errno::EACCES | errno::EPERM => {
            "microphone blocked: check that your user may use audio devices (the audio group, or the desktop's \
             privacy settings)"
                .into()
        }
        other => format!("could not open the microphone (ALSA error {other})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s16_spans_minus_one_to_just_under_one() {
        assert_eq!(s16_to_f32(&[i16::MIN, 0, 16_384, i16::MAX]), vec![-1.0, 0.0, 0.5, 32_767.0 / 32_768.0]);
        assert!(s16_to_f32(&[]).is_empty());
    }

    #[test]
    fn open_errors_say_what_to_fix() {
        // The Linux errno numbers themselves, so a wrong constant fails here.
        // ENOENT, ENXIO, ENODEV:
        for code in [2, 6, 19] {
            assert_eq!(alsa_open_error(code), "no microphone found");
        }
        // EBUSY:
        assert_eq!(alsa_open_error(16), "the microphone is in use by another app");
        // EACCES, EPERM:
        for code in [13, 1] {
            assert!(alsa_open_error(code).starts_with("microphone blocked"));
        }
        assert_eq!(alsa_open_error(5), "could not open the microphone (ALSA error 5)");
    }
}
