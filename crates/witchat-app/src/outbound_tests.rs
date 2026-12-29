use super::*;
use std::time::Duration;
use witchat_protocol::{Fragment, MessageType};

/// Records frames in send order; each takes a millisecond, like a slow radio.
#[derive(Default)]
struct Recorder(Mutex<Vec<Vec<u8>>>, Mutex<Vec<Vec<String>>>);

impl FrameSink for Recorder {
    async fn broadcast(&self, frame: &[u8], skip: &[String]) -> usize {
        tokio::time::sleep(Duration::from_millis(1)).await;
        self.0.lock().unwrap().push(frame.to_vec());
        self.1.lock().unwrap().push(skip.to_vec());
        1
    }

    async fn write_limit(&self) -> Option<usize> {
        Some(LINK_LIMIT)
    }
}

const LINK_LIMIT: usize = 244;

fn packet(type_id: MessageType, len: usize) -> Packet {
    let payload = (0..len as u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    Packet::new(type_id as u8, [7; 8], payload)
}

#[tokio::test]
async fn the_broadcast_subset_applies_only_to_one_frame_packets() {
    let sink = Recorder::default();
    let (evt_tx, _evt_rx) = std::sync::mpsc::channel();
    let plan = Plan { skip: vec!["in:A".into()], skip_single: vec!["B".into()], spool: false };
    for len in [40, 2_000] {
        let job = Job { packet: packet(MessageType::Message, len), plan: plan.clone(), report: false, progress: None };
        send_all(&sink, &job, &evt_tx, &Mutex::default()).await;
    }
    let skips = sink.1.lock().unwrap().clone();
    assert!(skips.len() > 2, "the long one went out in fragments");
    assert_eq!(skips[0], ["in:A", "B"]);
    assert!(skips[1..].iter().all(|s| s == &["in:A"]), "every fragment reaches every chosen link");
}

#[tokio::test]
async fn control_packets_overtake_a_file_in_flight() {
    let sink = Arc::new(Recorder::default());
    let (urgent_tx, urgent_rx) = unbounded_channel();
    let (bulk_tx, bulk_rx) = unbounded_channel();
    let (evt_tx, evt_rx) = std::sync::mpsc::channel();
    let task = tokio::spawn(run(sink.clone(), urgent_rx, bulk_rx, evt_tx, Default::default()));

    let file = packet(MessageType::FileTransfer, 40_000);
    bulk_tx.send(Job { packet: file, plan: Plan::default(), report: true, progress: Some("f".into()) }).unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let ack = packet(MessageType::NoiseEncrypted, 40);
    urgent_tx.send(Job { packet: ack, plan: Plan::default(), report: false, progress: None }).unwrap();
    let task_done = async {
        loop {
            let sent = sink.0.lock().unwrap().clone();
            let fragments =
                sent.iter().filter_map(|f| Packet::decode(f)).filter(|p| p.type_id == MessageType::Fragment as u8);
            if fragments.filter_map(|p| Fragment::decode(&p.payload)).any(|f| f.index + 1 == f.total) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), task_done).await.unwrap();
    drop((urgent_tx, bulk_tx));
    task.await.unwrap();

    let sent: Vec<Packet> = sink.0.lock().unwrap().iter().map(|f| Packet::decode(f).unwrap()).collect();
    assert!(sink.0.lock().unwrap().iter().all(|f| f.len() <= LINK_LIMIT), "each frame fits one write");
    let ack_at = sent.iter().position(|p| p.type_id == MessageType::NoiseEncrypted as u8).unwrap();
    assert!(ack_at < 100, "ack waited behind {ack_at} file fragments");
    let order: Vec<u16> = sent
        .iter()
        .filter_map(|p| Fragment::decode(&p.payload).filter(|_| p.type_id == MessageType::Fragment as u8))
        .map(|f| f.index)
        .collect();
    assert!(order.len() > 150);
    assert!(order.windows(2).all(|w| w[1] == w[0] + 1), "fragments stay in order");

    let events: Vec<UiEvent> = evt_rx.try_iter().collect();
    let progress: Vec<u8> = events
        .iter()
        .filter_map(|e| match e {
            UiEvent::Progress { percent, .. } => Some(*percent),
            _ => None,
        })
        .collect();
    assert_eq!(progress.len(), PROGRESS_STEPS - 1, "the outcome stands in for 100%");
    assert_eq!(progress.last(), Some(&95));
    assert!(progress.windows(2).all(|w| w[0] < w[1]));
    assert!(matches!(events.last(), Some(UiEvent::FileQueued { queued: Queued::All, .. })));
}

/// Each frame is taken by the next count of links in the script.
struct Scripted(Mutex<VecDeque<usize>>);

impl Scripted {
    fn new(links: &[usize]) -> Self {
        Self(Mutex::new(links.iter().copied().collect()))
    }
}

impl FrameSink for Scripted {
    async fn broadcast(&self, _frame: &[u8], _skip: &[String]) -> usize {
        self.0.lock().unwrap().pop_front().expect("one count per frame")
    }

    async fn write_limit(&self) -> Option<usize> {
        Some(LINK_LIMIT)
    }
}

/// What the UI hears, in order, as "50", "100", "all", "partly",
/// "none" or "error".
fn heard(evt_rx: &std::sync::mpsc::Receiver<UiEvent>) -> Vec<String> {
    evt_rx
        .try_iter()
        .map(|e| match e {
            UiEvent::Progress { percent, .. } => percent.to_string(),
            UiEvent::FileQueued { queued, .. } => format!("{queued:?}").to_lowercase(),
            UiEvent::Error(_) => "error".into(),
            _ => "other".into(),
        })
        .collect()
}

/// Issue #11: two frames, the second taken by no link, used to
/// end at 100% (shown as "sent") with no error, the same as both taken.
#[tokio::test]
async fn a_file_ends_with_how_much_of_it_reached_a_link() {
    for (links, expected) in [([1, 1], ["50", "all"]), ([0, 0], ["50", "none"]), ([1, 0], ["50", "partly"])] {
        let (evt_tx, evt_rx) = std::sync::mpsc::channel();
        let job = Job {
            packet: packet(MessageType::FileTransfer, 8),
            plan: Plan::default(),
            report: true,
            progress: Some("f".into()),
        };
        let mut transfer = Transfer::new(job);
        transfer.frames = Some(vec![vec![1], vec![2]]);
        let sink = Scripted::new(&links);
        assert!(!step(&sink, &mut transfer, &evt_tx).await);
        assert!(step(&sink, &mut transfer, &evt_tx).await);
        assert_eq!(heard(&evt_rx), expected, "links {links:?}");
    }
}

#[tokio::test]
async fn a_message_any_link_missed_part_of_is_reported() {
    let long = packet(MessageType::Message, 2_000);
    let frames = frames_for_link(&long, Some(LINK_LIMIT)).len();
    assert!(frames > 2);
    let all_but_last: Vec<usize> = (0..frames).map(|i| usize::from(i + 1 < frames)).collect();
    for (links, expected, no_link) in
        [(vec![1; frames], vec![], 0), (all_but_last, vec!["error"], 0), (vec![0; frames], vec!["error"], 1)]
    {
        let (evt_tx, evt_rx) = std::sync::mpsc::channel();
        let stats = Mutex::default();
        let job = Job { packet: long.clone(), plan: Plan::default(), report: true, progress: None };
        send_all(&Scripted::new(&links), &job, &evt_tx, &stats).await;
        assert_eq!(heard(&evt_rx), expected, "links {links:?}");
        assert_eq!(stats.lock().unwrap().no_link, no_link, "only a packet no link took counts as unlinked");
    }
}

#[test]
fn queued_counts_frames_no_link_took() {
    assert_eq!(Queued::of(3, 0), Queued::All);
    assert_eq!(Queued::of(3, 1), Queued::Partly);
    assert_eq!(Queued::of(3, 2), Queued::Partly);
    assert_eq!(Queued::of(3, 3), Queued::None);
    assert_eq!(Queued::of(0, 0), Queued::None, "nothing to send reached nothing");
}

fn outbound(lanes: Option<(UnboundedSender<Job>, UnboundedSender<Job>)>, evt_tx: Sender<UiEvent>) -> Outbound {
    Outbound { lanes, evt_tx, central: None, stats: Arc::default(), links: Arc::default(), spool: Arc::default() }
}

#[test]
fn files_and_large_packets_take_the_bulk_lane() {
    let (urgent_tx, mut urgent_rx) = unbounded_channel();
    let (bulk_tx, mut bulk_rx) = unbounded_channel();
    let (evt_tx, _evt_rx) = std::sync::mpsc::channel();
    let out = outbound(Some((urgent_tx, bulk_tx)), evt_tx);
    let overhead = packet(MessageType::Message, 0).encode(false).unwrap().len();
    let at_limit = packet(MessageType::Message, BULK_BYTES - overhead);
    assert_eq!(at_limit.encode(false).unwrap().len(), BULK_BYTES);
    out.send(&at_limit);
    out.send(&packet(MessageType::Message, BULK_BYTES - overhead + 1));
    out.send_file(&packet(MessageType::FileTransfer, 40), "f");
    let lane = |rx: &mut UnboundedReceiver<Job>| -> Vec<usize> {
        std::iter::from_fn(|| rx.try_recv().ok()).map(|j| j.packet.payload.len()).collect()
    };
    assert_eq!(lane(&mut urgent_rx), [BULK_BYTES - overhead]);
    assert_eq!(lane(&mut bulk_rx), [BULK_BYTES - overhead + 1, 40]);
    let stats = out.stats();
    assert_eq!((stats.queued.get("message").copied(), stats.no_link), (Some(2), 0));
}

#[test]
fn with_no_radio_a_file_line_says_not_sent_and_a_message_errors() {
    let (evt_tx, evt_rx) = std::sync::mpsc::channel();
    let out = outbound(None, evt_tx);
    out.send_file(&packet(MessageType::FileTransfer, 40), "f");
    out.send_reported(&packet(MessageType::Message, 40));
    out.send(&packet(MessageType::Announce, 40));
    assert_eq!(heard(&evt_rx), ["none", "error"]);
    assert_eq!(out.stats().no_link, 3);
}

#[test]
fn only_a_file_every_frame_of_which_was_queued_reads_as_sent() {
    assert_eq!(queued_label(Queued::All), "sent");
    assert!(queued_label(Queued::Partly).starts_with("partly sent"));
    assert!(queued_label(Queued::None).starts_with("not sent"));
}
