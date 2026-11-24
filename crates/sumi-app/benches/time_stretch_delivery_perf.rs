//! Paced worker/callback gate. Invoke the built executable without concurrent builds.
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

use fixture::RepeatingSource;
use serde::Serialize;
use std::path::Path;
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use stream::Controls;
use sumi_app::bench_provenance::{collect, ProvenanceRequest};

#[global_allocator]
static ALLOCATOR: allocations::Observer = allocations::Observer;

#[derive(Serialize)]
struct Cell {
    rate: u32,
    speed: f32,
    semitones: i8,
    trial: usize,
    output_frames: u64,
    callbacks: usize,
    shortfalls: usize,
    period_exceeded: usize,
    max_callback_ns: u64,
    max_scheduler_late_ns: u64,
    max_source_read_ahead_frames: u64,
    capacity_frames: usize,
    pool_retained_heap_bytes: usize,
    kernel_and_adapter_retained_heap_bytes: u64,
    worker_allocations: u64,
    worker_frees: u64,
    callback_allocations: usize,
    callback_frees: usize,
    startup_ns: u64,
    achieved_speed: f64,
    adapter_bytes: u64,
    worker_max_step_ns: u64,
    process_cpu_ms: Option<u64>,
    measured_wall_ns: u64,
    measurement_start_unix_ms: u64,
}
fn measure(rate: u32, speed: f32, semitones: i8, trial: usize, audio_scheduling: bool) -> Cell {
    let source = Arc::new(RepeatingSource::new(rate, 2));
    let before = allocations::snapshot();
    let (mut worker, mut consumer) = if audio_scheduling {
        delivery::Worker::with_thread_init(rate, 2, sumi_app::runtime::audio_thread_init)
    } else {
        delivery::Worker::new(rate, 2)
    }
    .expect("worker");
    let after = allocations::snapshot();
    let pool_heap =
        (after.allocated_bytes - before.allocated_bytes) - (after.freed_bytes - before.freed_bytes);
    let start = Instant::now();
    let epoch = worker
        .replace(
            source,
            0,
            Controls {
                speed,
                semitones,
                preserve_pitch: true,
            },
        )
        .expect("job");
    while worker.ready_blocks(epoch) * delivery::BLOCK_FRAMES < worker.capacity_frames() {
        assert!(!worker.failed(epoch), "worker fault");
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "prebuffer timed out"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let startup_ns = start.elapsed().as_nanos() as u64;
    let mut cell = Cell {
        rate,
        speed,
        semitones,
        trial,
        output_frames: 0,
        callbacks: 0,
        shortfalls: 0,
        period_exceeded: 0,
        max_callback_ns: 0,
        max_scheduler_late_ns: 0,
        max_source_read_ahead_frames: 0,
        capacity_frames: worker.capacity_frames(),
        pool_retained_heap_bytes: pool_heap,
        kernel_and_adapter_retained_heap_bytes: 0,
        worker_allocations: 0,
        worker_frees: 0,
        callback_allocations: 0,
        callback_frees: 0,
        startup_ns,
        achieved_speed: 0.0,
        adapter_bytes: 0,
        worker_max_step_ns: 0,
        process_cpu_ms: None,
        measured_wall_ns: 0,
        measurement_start_unix_ms: 0,
    };
    let mut buffer = [0.0; 1024 * 2];
    let mut due = Instant::now();
    let measurement_start = due;
    cell.measurement_start_unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_millis() as u64;
    let cpu_before = sumi_app::diagnostics::process_cpu_snapshot().total_time_ms;
    let mut audible_source = 0.0;
    while cell.output_frames < u64::from(rate) * 10 {
        let frames = [64, 256, 1024][cell.callbacks % 3];
        let period = Duration::from_secs_f64(frames as f64 / f64::from(rate));
        let now = Instant::now();
        if now < due {
            std::thread::sleep(due - now);
        }
        let before = allocations::snapshot();
        let start = Instant::now();
        cell.max_scheduler_late_ns = cell
            .max_scheduler_late_ns
            .max(start.saturating_duration_since(due).as_nanos() as u64);
        let span = consumer.read(epoch, &mut buffer[..frames * 2]);
        std::hint::black_box(&buffer[..span.frames * 2]);
        let elapsed = start.elapsed();
        let after = allocations::snapshot();
        allocations::assert_unchanged(before);
        cell.callback_allocations += after.allocations - before.allocations;
        cell.callback_frees += after.deallocations - before.deallocations;
        cell.max_callback_ns = cell.max_callback_ns.max(elapsed.as_nanos() as u64);
        cell.period_exceeded += usize::from(elapsed > period);
        cell.shortfalls += usize::from(span.frames != frames);
        cell.output_frames += frames as u64;
        cell.callbacks += 1;
        if span.frames > 0 {
            audible_source = span.source_end;
        }
        cell.max_source_read_ahead_frames = cell
            .max_source_read_ahead_frames
            .max(worker.read_ahead().saturating_sub(audible_source as u64));
        // A late OS wake must not cause back-to-back catch-up callbacks.
        due = start + period;
    }
    cell.process_cpu_ms = cpu_before
        .zip(sumi_app::diagnostics::process_cpu_snapshot().total_time_ms)
        .map(|(a, b)| b.saturating_sub(a));
    cell.measured_wall_ns = measurement_start.elapsed().as_nanos() as u64;
    let metrics = worker.metrics();
    cell.kernel_and_adapter_retained_heap_bytes = metrics.retained_heap_bytes;
    cell.worker_allocations = metrics.allocations;
    cell.worker_frees = metrics.frees;
    cell.achieved_speed = metrics.achieved_speed;
    cell.adapter_bytes = metrics.adapter_bytes;
    cell.worker_max_step_ns = metrics.max_step_ns;
    worker.shutdown().expect("joined worker");
    cell
}
fn main() {
    let path = std::env::args().nth(1).expect("report JSON path");
    let audio_scheduling = match std::env::args().nth(2).as_deref() {
        None | Some("ordinary") => false,
        Some("audio") => true,
        _ => panic!("scheduling mode must be ordinary or audio"),
    };
    if audio_scheduling {
        sumi_app::runtime::audio_thread_init();
    }
    let binary = std::env::current_exe().expect("bench executable");
    let provenance = collect(&ProvenanceRequest {
        binary_path: Some(&binary),
        fixture_paths: vec![
            Path::new("crates/sumi-app/benches/stretch_candidate/mod.rs"),
            Path::new("crates/sumi-app/benches/stretch_candidate/stream.rs"),
            Path::new("crates/sumi-app/benches/stretch_candidate/delivery.rs"),
            Path::new("crates/sumi-app/benches/stretch_candidate/allocations.rs"),
            Path::new("crates/sumi-app/benches/stretch_candidate/fixture.rs"),
            Path::new("crates/sumi-app/benches/time_stretch_delivery_perf.rs"),
            Path::new("crates/sumi-app/src/runtime.rs"),
            Path::new("Cargo.lock"),
        ],
        profile: Some("release"),
        attribution: vec!["timestretch-core 0.16.0, Portable, MIT; bounded worker delivery screen"],
    });
    let mut cells = Vec::with_capacity(81);
    for rate in [44_100, 48_000, 96_000] {
        for speed in [0.5, 1.25, 2.0] {
            for semitones in [-12, 0, 12] {
                for trial in 0..3 {
                    let cell = measure(rate, speed, semitones, trial, audio_scheduling);
                    println!("{rate} {speed}x {semitones:+} trial={trial}: shortfalls={} period_exceeded={} callback_max_us={:.2}",
                        cell.shortfalls, cell.period_exceeded, cell.max_callback_ns as f64 / 1000.0);
                    cells.push(cell);
                    let report = serde_json::json!({
                        "provenance": provenance,
                        "audio_thread_initialization": audio_scheduling,
                        "workload": "81 stereo cells; 10 output seconds after 200 ms prebuffer; alternating 64/256/1024 frames; no device",
                        "limitations": "Host scheduler lateness reported separately; no catch-up callbacks. Pool capacity is not total algorithmic latency. Heap is not process RSS. No musical listening or complete production callback acceptance.",
                        "measurements": cells,
                    });
                    std::fs::write(&path, serde_json::to_vec_pretty(&report).expect("JSON"))
                        .expect("report");
                }
            }
        }
    }
    assert!(
        cells.iter().all(|c| c.shortfalls == 0
            && c.period_exceeded == 0
            && c.callback_allocations == 0
            && c.callback_frees == 0
            && c.worker_allocations == 0
            && c.worker_frees == 0),
        "worker delivery gate failed; retain the report"
    );
}
