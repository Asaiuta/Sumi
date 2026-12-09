use super::*;
use std::time::{Duration, Instant};

struct GatedResolver {
    open: Arc<AtomicBool>,
    resolver: Resolver,
}
impl RequestSource for GatedResolver {
    fn poll(&mut self) -> Option<Request> {
        self.open
            .load(Ordering::Acquire)
            .then(|| self.resolver.poll())
            .flatten()
    }
}

fn delayed_entry() -> (Arc<SharedState>, Playback, Worker, Arc<AtomicBool>) {
    let shared = Arc::new(SharedState::new());
    shared.sample_rate.store(48_000, Ordering::Release);
    shared.channels.store(2, Ordering::Release);
    shared.loading.load_generation.store(1, Ordering::Release);
    let pcm = vec![0.25; 480_000 * 2];
    crate::player::bench_support::install_pcm_window_for_bench(&shared, &pcm, 2, 48_000);
    shared.state.store(crate::player::PlayerState::Playing);
    let commands = Arc::new(ArrayQueue::new(1));
    let open = Arc::new(AtomicBool::new(false));
    let resolver = Resolver {
        shared: Arc::downgrade(&shared),
        commands: Arc::clone(&commands),
        pending: None,
        rate: 48_000,
        resolved: None,
        retained_return: None,
        prepared_preload: None,
    };
    let (worker, consumer, port) = Worker::with_requests(
        48_000,
        2,
        Box::new(GatedResolver {
            open: open.clone(),
            resolver,
        }),
    )
    .unwrap();
    let mut playback = Playback {
        consumer,
        port,
        commands,
        closed: Arc::new(AtomicBool::new(false)),
        key: Key::default(),
        delivery: DeliveryIdentity::default(),
        epoch: 0,
        controls: Controls::default(),
        entry_origin: None,
        entry_blend: None,
        active: false,
        rate: 48_000,
        origin: 0,
        fade_in: false,
        revision: 0,
    };
    playback.sync(&shared, 0);
    shared
        .stretch
        .set(Controls {
            speed: 1.5,
            ..Controls::default()
        })
        .unwrap();
    playback.sync(&shared, 0);
    (shared, playback, worker, open)
}

fn wait_ready(playback: &Playback) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !playback.port.ready(playback.epoch) {
        assert!(Instant::now() < deadline);
        assert!(!playback.port.failed(playback.epoch));
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn late_preparation_keeps_its_job_and_joins_at_the_audible_cursor() {
    let (shared, mut playback, mut worker, open) = delayed_entry();
    let epoch = playback.epoch;
    let origin = playback.origin;
    assert_eq!(origin, shared.position_frames());
    assert_eq!(playback.entry_origin, Some(origin));
    for position in [origin, origin + 128, origin + 512] {
        assert_no_alloc::assert_no_alloc(|| playback.sync(&shared, position));
        assert_eq!(
            playback.epoch, epoch,
            "late preparation must retain its progress"
        );
        assert!(!playback.active());
        assert_eq!(playback.direct_limit(position, 256), 256);
    }
    open.store(true, Ordering::Release);
    worker.wake();
    wait_ready(&playback);
    let position = origin + 512;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !playback.active() {
        assert!(Instant::now() < deadline);
        assert_no_alloc::assert_no_alloc(|| playback.sync(&shared, position));
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut output = [0.; 128];
    let delivery = assert_no_alloc::assert_no_alloc(|| playback.read(&mut output));
    assert_eq!(playback.epoch, epoch);
    assert!(delivery.span.frames > 0);
    assert!(delivery.span.source_start >= position as f64);
    assert!(delivery.span.source_start < position as f64 + 2.);
    assert!(output.iter().any(|sample| sample.abs() > 0.01));
    let before = output;
    worker.shutdown().unwrap();
    let observed_frame = std::sync::atomic::AtomicU64::new(u64::MAX);
    assert_no_alloc::assert_no_alloc(|| {
        playback.blend_entry(&mut output, 2, delivery.span, |frame, pcm| {
            observed_frame.store(frame, Ordering::Relaxed);
            pcm.fill(0.5);
            pcm.len() / 2
        })
    });
    assert!((position..=position + 1).contains(&observed_frame.load(Ordering::Relaxed)));
    assert!((output[0] - (0.5 + (before[0] - 0.5) / 480.)).abs() < 1e-12);
}

#[test]
fn preparation_timeout_restores_unity_and_an_explicit_edit_retries() {
    let (shared, mut playback, mut worker, open) = delayed_entry();
    let position = playback.origin + 48_000 * ENTRY_CATCHUP_MS / 1000;
    playback.sync(&shared, position);
    assert!(shared.stretch.failed());
    assert_eq!(shared.stretch.effective(), Controls::default());
    assert!(!playback.active());
    let failed_epoch = playback.epoch;
    playback.sync(&shared, position + 256);
    assert_eq!(
        playback.epoch, failed_epoch,
        "failure must not retry itself"
    );
    assert_eq!(playback.direct_limit(position, 256), 256);
    shared.stretch.set(playback.controls).unwrap();
    playback.sync(&shared, position);
    assert!(playback.epoch > failed_epoch);
    assert!(!shared.stretch.failed());
    open.store(true, Ordering::Release);
    worker.wake();
    wait_ready(&playback);
    let retry_origin = playback.entry_origin.unwrap();
    playback.sync(&shared, retry_origin);
    assert!(playback.active());
    worker.shutdown().unwrap();
}
