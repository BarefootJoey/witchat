//! Voice notes and live push-to-talk from one capture (iOS
//! `PTTLiveVoiceSession`): microphone samples become 16 kHz AAC-LC frames
//! streamed as burst packets while recording, and the same audio is saved as
//! the finished `.m4a`, named after the burst so phones that heard it live
//! fold the note into the live bubble. Capture runs on its own thread so the
//! UI never blocks on the microphone or the encoder.

use crate::mic::{Chunk, Format, Mic};
use crate::ptt_audio::{encode_note, FrameEncoder, Resampler, FRAME_MS, SAMPLE_RATE};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use witchat_protocol::voice_burst::{BurstKind, Packetizer, BURST_ID_LEN, CODEC_AAC_LC_16K_MONO};

/// iOS caps notes at 120 s (`VoiceRecorder.maxRecordingDuration`); at
/// 16 kbps that is about 240 KB, a quarter of the 1 MiB file limit.
pub const MAX_RECORDING: Duration = Duration::from_secs(120);
/// Shorter than this is a mis-click, not a message.
const MIN_RECORDING: Duration = Duration::from_millis(700);
/// How often the capture loop checks for stop while the mic is quiet.
const POLL: Duration = Duration::from_millis(20);

#[derive(Debug)]
pub enum RecorderEvent {
    Finished(PathBuf),
    Discarded,
    Failed(String),
}

/// Delivers one encoded burst packet to the worker.
pub type BurstSink = Box<dyn Fn(Vec<u8>) + Send>;

#[derive(Debug, Clone, Copy)]
enum Stop {
    Send,
    Cancel,
    /// Stop without a CANCELED packet: it would be pre-panic data racing the
    /// identity reset (iOS `panicCancelSynchronously`).
    Panic,
}

#[derive(Default)]
pub struct VoiceRecorder {
    active: Option<Active>,
}

struct Active {
    started: Instant,
    live: bool,
    stop: mpsc::Sender<Stop>,
    done: mpsc::Receiver<RecorderEvent>,
    /// Open while bursts may leave; `panic` closes it under the lock, so no
    /// burst is handed over after that returns.
    gate: Arc<Mutex<bool>>,
}

impl VoiceRecorder {
    pub fn elapsed(&self) -> Option<Duration> {
        self.active.as_ref().map(|a| a.started.elapsed())
    }

    /// Whether audio is leaving live (drives the composer's LIVE label).
    pub fn is_live(&self) -> bool {
        self.active.as_ref().is_some_and(|a| a.live)
    }

    /// Start recording into `dir`; with `live`, stream it as it is captured.
    pub fn start(&mut self, dir: PathBuf, live: Option<BurstSink>) {
        if self.active.is_some() {
            return;
        }
        let burst_id: [u8; BURST_ID_LEN] = rand::random();
        let name = if live.is_some() { burst_note_name(&burst_id) } else { note_name() };
        let path = dir.join(name);
        let gate = Arc::new(Mutex::new(true));
        let is_live = live.is_some();
        let stream = live.map(|sink| LiveStream::new(burst_id, gated(sink, gate.clone())));
        let (stop_tx, stop_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("witchat-recorder".into()).spawn(move || {
            let _ = done_tx.send(record(&path, stop_rx, stream, Mic::open));
        });
        if let Err(err) = spawned {
            tracing::warn!(%err, "voice: recorder thread did not start");
            return;
        }
        self.active = Some(Active { started: Instant::now(), live: is_live, stop: stop_tx, done: done_rx, gate });
    }

    /// Stop; `keep` sends the note, otherwise it is deleted.
    pub fn finish(&mut self, keep: bool) {
        if let Some(active) = &self.active {
            let _ = active.stop.send(if keep { Stop::Send } else { Stop::Cancel });
        }
    }

    /// Stop and suppress every later burst before returning.
    pub fn panic(&mut self) {
        if let Some(active) = &self.active {
            if let Ok(mut open) = active.gate.lock() {
                *open = false;
            }
            let _ = active.stop.send(Stop::Panic);
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// The outcome once the recorder thread is done; call on the UI tick.
    pub fn poll(&mut self) -> Option<RecorderEvent> {
        let event = self.active.as_ref()?.done.try_recv();
        match event {
            Ok(event) => {
                self.active = None;
                Some(event)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.active = None;
                Some(RecorderEvent::Failed("the recorder stopped unexpectedly".into()))
            }
        }
    }
}

/// Forward a burst only while the gate is open. The gate stays locked
/// through the hand-off, so `panic` cannot close it between the check and
/// the send and have a burst follow the wipe under the new identity.
fn gated(sink: BurstSink, gate: Arc<Mutex<bool>>) -> BurstSink {
    Box::new(move |burst| {
        let open = gate.lock();
        if open.as_deref().is_ok_and(|open| *open) {
            sink(burst);
        }
    })
}

/// `voice_<UUID>.m4a`: the name shape iOS uses, which also gives the
/// receiver a stable id for delivered/read receipts.
pub fn note_name() -> String {
    format!("voice_{}.m4a", uuid::Uuid::new_v4().to_string().to_uppercase())
}

/// `voice_<burst id hex>.m4a`: the finished note of a live burst (iOS).
fn burst_note_name(burst_id: &[u8; BURST_ID_LEN]) -> String {
    format!("voice_{}.m4a", hex_lower(burst_id))
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The live half: frames to packets, START on the first frame, END or
/// CANCELED at the close.
struct LiveStream {
    encoder: Option<FrameEncoder>,
    packetizer: Packetizer,
    sink: BurstSink,
    started: bool,
    frames: u32,
}

impl LiveStream {
    fn new(burst_id: [u8; BURST_ID_LEN], sink: BurstSink) -> Self {
        let encoder = FrameEncoder::new().map_err(|err| tracing::warn!(%err, "voice: live encoder failed")).ok();
        Self { encoder, packetizer: Packetizer::new(burst_id), sink, started: false, frames: 0 }
    }

    fn push(&mut self, pcm: &[f32]) {
        let Some(encoder) = self.encoder.as_mut() else { return };
        match encoder.push(pcm) {
            Ok(frames) => self.send_frames(frames),
            Err(err) => {
                tracing::warn!(%err, "voice: live encoding stopped; the note still records");
                self.encoder = None;
                self.cancel();
            }
        }
    }

    fn send_frames(&mut self, frames: Vec<Vec<u8>>) {
        if frames.is_empty() {
            return;
        }
        if !self.started {
            self.started = true;
            (self.sink)(self.packetizer.control(BurstKind::Start { codec: CODEC_AAC_LC_16K_MONO }));
        }
        self.frames += frames.len() as u32;
        for frame in frames {
            for packet in self.packetizer.add(frame) {
                (self.sink)(packet);
            }
        }
        // Flush per batch, as iOS: at ~130 B frames one fills a packet anyway,
        // and holding one back would add 64 ms of latency.
        for packet in self.packetizer.flush() {
            (self.sink)(packet);
        }
    }

    fn end(mut self) {
        if let Some(encoder) = self.encoder.take() {
            match encoder.finish() {
                Ok(frames) => self.send_frames(frames),
                Err(err) => tracing::warn!(%err, "voice: live tail not encoded"),
            }
        }
        if self.started {
            let kind = BurstKind::End {
                total_data_packets: self.packetizer.data_packets(),
                duration_ms: self.frames * FRAME_MS,
            };
            (self.sink)(self.packetizer.control(kind));
            tracing::info!(packets = self.packetizer.data_packets(), frames = self.frames, "voice: live burst sent");
        }
    }

    fn cancel(&mut self) {
        if std::mem::take(&mut self.started) {
            (self.sink)(self.packetizer.control(BurstKind::Canceled));
        }
    }
}

/// The capture loop; `open` is the microphone (a fake in tests). Dropping
/// what it returns stops capture.
fn record<M>(
    path: &Path,
    stop: mpsc::Receiver<Stop>,
    mut live: Option<LiveStream>,
    open: impl FnOnce(mpsc::Sender<Chunk>) -> Result<(M, Format), String>,
) -> RecorderEvent {
    let started = Instant::now();
    let (tx, rx) = mpsc::channel::<Chunk>();
    let (mic, format) = match open(tx) {
        Ok(opened) => opened,
        Err(err) => return RecorderEvent::Failed(err),
    };
    tracing::info!(rate = format.rate, channels = format.channels, live = live.is_some(), "voice: recording");
    let mut resampler = Resampler::new(format.rate, format.channels);
    let mut pcm = Vec::with_capacity(SAMPLE_RATE as usize * 10);
    let how = loop {
        match stop.try_recv() {
            Ok(how) => break how,
            Err(mpsc::TryRecvError::Disconnected) => break Stop::Cancel,
            Err(mpsc::TryRecvError::Empty) if started.elapsed() >= MAX_RECORDING => break Stop::Send,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        if let Ok(chunk) = rx.recv_timeout(POLL) {
            let samples = resampler.push(&chunk);
            if let Some(live) = live.as_mut() {
                live.push(&samples);
            }
            pcm.extend_from_slice(&samples);
        }
    };
    drop(mic);
    let captured = Duration::from_millis(pcm.len() as u64 * 1000 / u64::from(SAMPLE_RATE));
    let too_short = started.elapsed() < MIN_RECORDING || captured < MIN_RECORDING;
    match how {
        Stop::Panic => return RecorderEvent::Discarded,
        Stop::Cancel => {
            if let Some(mut live) = live {
                live.cancel();
            }
            return RecorderEvent::Discarded;
        }
        Stop::Send if too_short => {
            if let Some(mut live) = live {
                live.cancel();
            }
            return RecorderEvent::Discarded;
        }
        Stop::Send => {}
    }
    if let Some(live) = live {
        live.end();
    }
    match encode_note(&pcm)
        .and_then(|bytes| crate::private_file::write_new(path, &bytes).map_err(|e| format!("{}: {e}", path.display())))
    {
        Ok(()) => RecorderEvent::Finished(path.to_path_buf()),
        Err(err) => RecorderEvent::Failed(format!("could not save the voice note: {err}")),
    }
}

#[cfg(test)]
#[path = "recorder_tests.rs"]
mod tests;
