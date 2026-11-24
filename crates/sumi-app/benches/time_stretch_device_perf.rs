//! Real default-device cadence, full worker processing, muted physical output.
#[path = "stretch_candidate/allocations.rs"]
mod allocations;
#[path = "stretch_candidate/mod.rs"]
mod candidate;
#[path = "stretch_candidate/delivery.rs"]
mod delivery;
#[path = "stretch_candidate/fixture.rs"]
mod fixture;
#[path = "stretch_candidate/stream.rs"]
mod stream;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::Serialize;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use sumi_app::bench_provenance::{collect, ProvenanceRequest};

#[global_allocator]
static ALLOCATOR: allocations::Observer = allocations::Observer;

#[derive(Default)]
struct Counters {
    requested: AtomicU64,
    consumed: AtomicU64,
    callbacks: AtomicU64,
    shortfalls: AtomicU64,
    missing_frames: AtomicU64,
    max_ns: AtomicU64,
    deadline_exceeded: AtomicU64,
    min_frames: AtomicU64,
    max_frames: AtomicU64,
    allocations: AtomicU64,
    frees: AtomicU64,
    max_init_ns: AtomicU64,
    device_error: AtomicBool,
}

#[derive(Serialize)]
struct Cell {
    speed: f32,
    semitones: i8,
    trial: usize,
    started_unix_ms: u64,
    wall_ns: u64,
    requested_frames: u64,
    consumed_frames: u64,
    callbacks: u64,
    shortfalls: u64,
    missing_frames: u64,
    max_callback_ns: u64,
    deadline_exceeded: u64,
    min_callback_frames: u64,
    max_callback_frames: u64,
    callback_allocations: u64,
    callback_frees: u64,
    max_thread_init_ns: u64,
    device_error: bool,
    timed_out: bool,
    capacity_frames: usize,
    constructor_heap_bytes: u64,
    adapter_bytes: u64,
    worker_allocations: u64,
    worker_frees: u64,
    worker_max_step_ns: u64,
    source_read_cursor: u64,
    achieved_speed: f64,
    worker_failed: bool,
}
impl Cell {
    fn passed(&self) -> bool {
        !self.device_error
            && !self.timed_out
            && !self.worker_failed
            && self.shortfalls == 0
            && self.missing_frames == 0
            && self.deadline_exceeded == 0
            && self.callback_allocations == 0
            && self.callback_frees == 0
            && self.worker_allocations == 0
            && self.worker_frees == 0
    }
}

fn build<T: cpal::SizedSample>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut consumer: delivery::Consumer,
    epoch: u64,
    stats: Arc<Counters>,
) -> Result<cpal::Stream, String> {
    let channels = usize::from(config.channels);
    let rate = config.sample_rate.0;
    // Bound scratch even if a driver requests a larger callback. Process slices.
    let mut scratch = vec![0.0; 8192 * channels];
    let errors = stats.clone();
    device
        .build_output_stream(
            config,
            move |output: &mut [T], _| {
                let initialization = Instant::now();
                sumi_app::runtime::audio_thread_init();
                stats.max_init_ns.fetch_max(
                    initialization.elapsed().as_nanos() as u64,
                    Ordering::Relaxed,
                );
                let before = allocations::snapshot();
                let start = Instant::now();
                let requested = output.len() / channels;
                let mut consumed = 0;
                for chunk in output.chunks_mut(scratch.len()) {
                    let span = consumer.read(epoch, &mut scratch[..chunk.len()]);
                    consumed += span.frames;
                    std::hint::black_box(&scratch[..span.frames * channels]);
                    chunk.fill(T::EQUILIBRIUM);
                }
                let elapsed = start.elapsed().as_nanos() as u64;
                let after = allocations::snapshot();
                allocations::assert_unchanged(before);
                stats.allocations.fetch_add(
                    (after.allocations - before.allocations) as u64,
                    Ordering::Relaxed,
                );
                stats.frees.fetch_add(
                    (after.deallocations - before.deallocations) as u64,
                    Ordering::Relaxed,
                );
                stats.max_ns.fetch_max(elapsed, Ordering::Relaxed);
                stats.deadline_exceeded.fetch_add(
                    u64::from(elapsed > requested as u64 * 1_000_000_000 / u64::from(rate)),
                    Ordering::Relaxed,
                );
                stats
                    .min_frames
                    .fetch_min(requested as u64, Ordering::Relaxed);
                stats
                    .max_frames
                    .fetch_max(requested as u64, Ordering::Relaxed);
                stats
                    .shortfalls
                    .fetch_add(u64::from(consumed < requested), Ordering::Relaxed);
                stats
                    .missing_frames
                    .fetch_add((requested - consumed) as u64, Ordering::Relaxed);
                stats.consumed.fetch_add(consumed as u64, Ordering::Relaxed);
                stats.callbacks.fetch_add(1, Ordering::Relaxed);
                stats
                    .requested
                    .fetch_add(requested as u64, Ordering::Release);
            },
            move |_| {
                errors.device_error.store(true, Ordering::Release);
            },
            None,
        )
        .map_err(|e| format!("Build default-device stream: {e}"))
}

fn measure(
    device: &cpal::Device,
    format: &cpal::SupportedStreamConfig,
    speed: f32,
    semitones: i8,
    trial: usize,
) -> Result<Cell, String> {
    let config = format.config();
    let rate = config.sample_rate.0;
    let (mut worker, consumer) = delivery::Worker::with_thread_init(
        rate,
        usize::from(config.channels),
        sumi_app::runtime::audio_thread_init,
    )?;
    let epoch = worker.replace(
        Arc::new(fixture::RepeatingSource::new(
            rate,
            usize::from(config.channels),
        )),
        0,
        stream::Controls {
            speed,
            semitones,
            preserve_pitch: true,
        },
    )?;
    let prebuffer = Instant::now();
    while worker.ready_blocks(epoch) * delivery::BLOCK_FRAMES < worker.capacity_frames() {
        if worker.failed(epoch) || prebuffer.elapsed() > Duration::from_secs(10) {
            return Err("Device probe failed to prebuffer".into());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let stats = Arc::new(Counters {
        min_frames: AtomicU64::new(u64::MAX),
        ..Counters::default()
    });
    let output = match format.sample_format() {
        cpal::SampleFormat::F32 => build::<f32>(device, &config, consumer, epoch, stats.clone()),
        cpal::SampleFormat::I16 => build::<i16>(device, &config, consumer, epoch, stats.clone()),
        cpal::SampleFormat::U16 => build::<u16>(device, &config, consumer, epoch, stats.clone()),
        other => return Err(format!("Unsupported default output sample format: {other}")),
    }?;
    let started_unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis() as u64;
    let started = Instant::now();
    output
        .play()
        .map_err(|e| format!("Play device probe: {e}"))?;
    while stats.requested.load(Ordering::Acquire) < u64::from(rate) * 10 {
        if stats.device_error.load(Ordering::Acquire) || started.elapsed() > Duration::from_secs(30)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    output
        .pause()
        .map_err(|e| format!("Pause device probe: {e}"))?;
    drop(output);
    let wall_ns = started.elapsed().as_nanos() as u64;
    let metrics = worker.metrics();
    let read = |v: &AtomicU64| v.load(Ordering::Relaxed);
    let cell = Cell {
        speed,
        semitones,
        trial,
        started_unix_ms,
        wall_ns,
        requested_frames: read(&stats.requested),
        consumed_frames: read(&stats.consumed),
        callbacks: read(&stats.callbacks),
        shortfalls: read(&stats.shortfalls),
        missing_frames: read(&stats.missing_frames),
        max_callback_ns: read(&stats.max_ns),
        deadline_exceeded: read(&stats.deadline_exceeded),
        min_callback_frames: read(&stats.min_frames),
        max_callback_frames: read(&stats.max_frames),
        callback_allocations: read(&stats.allocations),
        callback_frees: read(&stats.frees),
        max_thread_init_ns: read(&stats.max_init_ns),
        device_error: stats.device_error.load(Ordering::Acquire),
        timed_out: read(&stats.requested) < u64::from(rate) * 10,
        capacity_frames: worker.capacity_frames(),
        constructor_heap_bytes: metrics.retained_heap_bytes,
        adapter_bytes: metrics.adapter_bytes,
        worker_allocations: metrics.allocations,
        worker_frees: metrics.frees,
        worker_max_step_ns: metrics.max_step_ns,
        source_read_cursor: worker.read_ahead(),
        achieved_speed: metrics.achieved_speed,
        worker_failed: worker.failed(epoch),
    };
    worker.shutdown()?;
    Ok(cell)
}
fn main() -> Result<(), String> {
    let path = std::env::args().nth(1).ok_or("report JSON path required")?;
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or("No default output device")?;
    let format = device
        .default_output_config()
        .map_err(|e| format!("Read default output format: {e}"))?;
    // Validate before recording or opening a stream, and exercise the ordinary
    // constructor used by the other harness. No audio is produced by this owner.
    let (mut format_check, _) =
        delivery::Worker::new(format.sample_rate().0, usize::from(format.channels()))?;
    format_check.shutdown()?;
    let binary = std::env::current_exe().map_err(|e| e.to_string())?;
    let provenance = collect(&ProvenanceRequest {
        binary_path: Some(&binary),
        fixture_paths: vec![
            Path::new("crates/sumi-app/benches/stretch_candidate/mod.rs"),
            Path::new("crates/sumi-app/benches/stretch_candidate/stream.rs"),
            Path::new("crates/sumi-app/benches/stretch_candidate/delivery.rs"),
            Path::new("crates/sumi-app/benches/stretch_candidate/fixture.rs"),
            Path::new("crates/sumi-app/benches/time_stretch_device_perf.rs"),
            Path::new("crates/sumi-app/src/runtime.rs"),
            Path::new("Cargo.lock"),
        ],
        profile: Some("release"),
        attribution: vec!["Rust worker default-device cadence; final physical output muted"],
    });
    let name = device
        .name()
        .map_err(|e| format!("Read output name: {e}"))?;
    println!(
        "Default output: {name}, {} Hz, {} channels, {}",
        format.sample_rate().0,
        format.channels(),
        format.sample_format()
    );
    let mut cells = Vec::with_capacity(27);
    for speed in [0.5, 1.25, 2.0] {
        for semitones in [-12, 0, 12] {
            for trial in 0..3 {
                let cell = measure(&device, &format, speed, semitones, trial)?;
                println!("{speed}x {semitones:+} trial={trial}: frames={} callbacks={} shortfalls={} deadlines={} max_us={:.2}",
                    cell.requested_frames, cell.callbacks, cell.shortfalls, cell.deadline_exceeded, cell.max_callback_ns as f64 / 1000.0);
                cells.push(cell);
                let report = serde_json::json!({ "provenance": provenance,
                    "device": { "name": name, "sample_rate": format.sample_rate().0, "channels": format.channels(), "sample_format": format.sample_format().to_string() },
                    "workload": "27 cells, 10 device-requested output seconds each; 200 ms pool; audio_thread_init; final output equilibrium silence",
                    "passed": cells.len() == 27 && cells.iter().all(Cell::passed),
                    "limitations": "Default shared device only; full kernel/delivery work, final output muted. Not production DSP chain, listening, exclusive mode, other devices, clocks or UI acceptance.",
                    "measurements": cells });
                std::fs::write(
                    &path,
                    serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
            }
        }
    }
    if cells.iter().all(Cell::passed) {
        Ok(())
    } else {
        Err("Default-device delivery gate failed; retain report".into())
    }
}
