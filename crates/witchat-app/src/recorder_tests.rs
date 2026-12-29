use super::*;
use witchat_protocol::VoiceBurst;

type Sent = Arc<Mutex<Vec<Vec<u8>>>>;

fn sink() -> (BurstSink, Sent) {
    let sent: Sent = Arc::default();
    let store = sent.clone();
    (Box::new(move |b| store.lock().unwrap().push(b)), sent)
}

fn kinds(sent: &Sent) -> Vec<(u16, BurstKind)> {
    sent.lock().unwrap().iter().map(|b| VoiceBurst::decode(b).map(|v| (v.seq, v.kind)).expect("valid burst")).collect()
}

/// A microphone that has already captured `secs` of 48 kHz stereo speech-band
/// tone in 10 ms chunks, then goes quiet.
fn fake_mic(secs: f32) -> impl FnOnce(mpsc::Sender<Chunk>) -> Result<((), Format), String> {
    move |tx| {
        let n = (48_000.0 * secs) as usize;
        let tone: Vec<f32> = (0..n)
            .flat_map(|i| {
                let s = 0.4 * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / 48_000.0).sin();
                [s, s]
            })
            .collect();
        for chunk in tone.chunks(960) {
            let _ = tx.send(chunk.to_vec());
        }
        Ok(((), Format { rate: 48_000, channels: 2 }))
    }
}

/// Runs the capture loop, stopping with `how` after `after`.
fn run(secs: f32, how: Stop, after: Duration, live: bool, path: &Path) -> (RecorderEvent, Sent) {
    let (sink, sent) = sink();
    let stream = live.then(|| LiveStream::new([0xAB; 8], sink));
    let (stop_tx, stop_rx) = mpsc::channel();
    let path = path.to_path_buf();
    let worker = std::thread::spawn(move || record(&path, stop_rx, stream, fake_mic(secs)));
    std::thread::sleep(after);
    stop_tx.send(how).unwrap();
    (worker.join().unwrap(), sent)
}

fn temp_note() -> PathBuf {
    std::env::temp_dir().join(burst_note_name(&rand::random()))
}

#[test]
fn a_live_recording_streams_a_whole_burst_and_saves_the_note() {
    let path = temp_note();
    let (event, sent) = run(1.5, Stop::Send, Duration::from_millis(900), true, &path);
    let RecorderEvent::Finished(saved) = event else { panic!("{event:?}") };
    let bytes = std::fs::read(&saved).unwrap();
    let _ = std::fs::remove_file(&saved);
    let ms = crate::voice::m4a_duration_ms(&bytes).expect("an mp4 movie header");
    assert!((1450..=1600).contains(&ms), "{ms} ms");

    let packets = kinds(&sent);
    assert_eq!(packets[0], (0, BurstKind::Start { codec: CODEC_AAC_LC_16K_MONO }), "START first, seq 0");
    let data: Vec<u16> = packets.iter().filter(|(_, k)| matches!(k, BurstKind::Frames(_))).map(|(s, _)| *s).collect();
    assert_eq!(data, (1..=data.len() as u16).collect::<Vec<_>>(), "data counts up from 1 with no gaps");
    let frames: usize = packets.iter().map(|(_, k)| if let BurstKind::Frames(f) = k { f.len() } else { 0 }).sum();
    let (end_seq, end) = packets.last().unwrap().clone();
    assert_eq!(end_seq, data.len() as u16 + 1);
    assert_eq!(end, BurstKind::End { total_data_packets: data.len() as u16, duration_ms: frames as u32 * FRAME_MS });
    assert!(sent.lock().unwrap().iter().all(|b| b.len() <= witchat_protocol::voice_burst::MAX_BURST_CONTENT));
}

#[test]
fn a_note_without_a_live_target_sends_nothing() {
    let path = temp_note();
    let (event, sent) = run(1.0, Stop::Send, Duration::from_millis(800), false, &path);
    let RecorderEvent::Finished(saved) = event else { panic!("{event:?}") };
    let _ = std::fs::remove_file(saved);
    assert!(sent.lock().unwrap().is_empty());
}

#[test]
fn a_note_never_replaces_or_deletes_an_existing_file() {
    let path = temp_note();
    std::fs::write(&path, b"existing").unwrap();
    let (event, _) = run(1.0, Stop::Send, Duration::from_millis(800), false, &path);
    assert!(matches!(event, RecorderEvent::Failed(_)), "{event:?}");
    assert_eq!(std::fs::read(&path).unwrap(), b"existing");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn cancel_and_too_short_end_the_burst_with_canceled() {
    for (secs, how) in [(1.5, Stop::Cancel), (0.3, Stop::Send)] {
        let path = temp_note();
        let (event, sent) = run(secs, how, Duration::from_millis(800), true, &path);
        assert!(matches!(event, RecorderEvent::Discarded), "{how:?}: {event:?}");
        assert!(!path.exists());
        let packets = kinds(&sent);
        assert_eq!(packets.last().map(|(_, k)| k), Some(&BurstKind::Canceled), "{how:?}");
    }
}

#[test]
fn a_panic_stop_sends_no_canceled_packet() {
    let path = temp_note();
    let (event, sent) = run(1.5, Stop::Panic, Duration::from_millis(800), true, &path);
    assert!(matches!(event, RecorderEvent::Discarded) && !path.exists());
    assert!(!kinds(&sent).iter().any(|(_, k)| matches!(k, BurstKind::Canceled | BurstKind::End { .. })));
}

#[test]
fn a_closed_gate_drops_every_burst() {
    let (inner, sent) = sink();
    let gate = Arc::new(Mutex::new(true));
    let sink = gated(inner, gate.clone());
    sink(vec![1]);
    *gate.lock().unwrap() = false;
    sink(vec![2]);
    assert_eq!(*sent.lock().unwrap(), vec![vec![1]]);
}

#[test]
fn the_gate_stays_shut_to_panic_while_a_burst_is_handed_over() {
    let gate = Arc::new(Mutex::new(true));
    let held = Arc::new(Mutex::new(Vec::new()));
    let (probe, seen) = (gate.clone(), held.clone());
    let sink = gated(Box::new(move |_| seen.lock().unwrap().push(probe.try_lock().is_err())), gate);
    sink(vec![1]);
    assert_eq!(*held.lock().unwrap(), [true], "panic could have closed the gate mid-send");
}

#[test]
fn a_mic_that_will_not_open_fails_cleanly() {
    let (sink, sent) = sink();
    let (_stop_tx, stop_rx) = mpsc::channel();
    let path = temp_note();
    let event =
        record::<()>(&path, stop_rx, Some(LiveStream::new([1; 8], sink)), |_| Err("no microphone found".into()));
    assert!(matches!(event, RecorderEvent::Failed(ref e) if e == "no microphone found"), "{event:?}");
    assert!(sent.lock().unwrap().is_empty() && !path.exists());
}

#[test]
fn an_unwritable_note_fails_after_the_burst_ends() {
    let path = std::env::temp_dir().join("witchat-no-such-dir").join("x").join(note_name());
    let (event, sent) = run(1.0, Stop::Send, Duration::from_millis(800), true, &path);
    assert!(matches!(event, RecorderEvent::Failed(_)), "{event:?}");
    assert!(matches!(kinds(&sent).last(), Some((_, BurstKind::End { .. }))), "live listeners still get END");
}

#[test]
fn notes_get_receipt_eligible_names() {
    let a = witchat_protocol::PeerId::from_hex("0011223344556677");
    let b = witchat_protocol::PeerId::from_hex("aabbccddeeff0011");
    for name in [note_name(), burst_note_name(&[0xAB; 8])] {
        assert!(witchat_core::files::stable_media_id(&a, &b, Some(&name)).is_some(), "{name}");
    }
    assert_eq!(
        witchat_protocol::voice_burst::burst_of_note(&burst_note_name(&[0xAB; 8])).as_deref(),
        Some("abababababababab"),
        "the receiver links the note to its burst"
    );
}

/// Uses the real microphone: `cargo test -p witchat-app -- --ignored recorder`.
#[test]
#[ignore]
fn records_a_playable_m4a_and_a_live_burst_from_the_microphone() {
    let (sink, sent) = sink();
    let mut recorder = VoiceRecorder::default();
    recorder.start(std::env::temp_dir(), Some(sink));
    assert!(recorder.is_live());
    std::thread::sleep(Duration::from_secs(2));
    recorder.finish(true);
    let event = (0..100).find_map(|_| {
        std::thread::sleep(Duration::from_millis(100));
        recorder.poll()
    });
    let Some(RecorderEvent::Finished(saved)) = event else {
        panic!("{event:?}");
    };
    let bytes = std::fs::read(&saved).unwrap();
    let _ = std::fs::remove_file(&saved);
    let ms = crate::voice::m4a_duration_ms(&bytes).expect("an mp4 movie header");
    let packets = kinds(&sent);
    println!("recorded {} bytes, {ms} ms, {} burst packets", bytes.len(), packets.len());
    assert!((1500..3000).contains(&ms), "{ms}");
    assert!(matches!(packets.last(), Some((_, BurstKind::End { .. }))));
}

#[test]
fn a_burst_that_never_started_sends_no_control_packet() {
    let path = temp_note();
    let (event, sent) = run(0.0, Stop::Cancel, Duration::from_millis(100), true, &path);
    assert!(matches!(event, RecorderEvent::Discarded));
    assert!(sent.lock().unwrap().is_empty(), "no START, so no CANCELED");

    // The live encoder failed to open: the note still records, but phones
    // never heard a START, so no END follows.
    let (sink, sent) = sink();
    let stream = LiveStream { encoder: None, packetizer: Packetizer::new([2; 8]), sink, started: false, frames: 0 };
    stream.end();
    assert!(sent.lock().unwrap().is_empty());
}
