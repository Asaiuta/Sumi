//! Pure Rust P0 screen; never runs in production or contacts upstream services.
#[path = "../../sumi-application/tests/support/stretch_candidate/allocations.rs"]
mod allocations;
#[path = "../../sumi-application/tests/support/stretch_candidate/fixture.rs"]
mod stretch_fixture;

use std::hint::black_box;
use std::path::Path;
use std::time::Instant;

use serde::Serialize;
use stretch_fixture::fixture;
use sumi_application::processor::stretch::StretchProcessor;
use sumi_bench::bench_provenance::{ProvenanceRequest, collect};

#[global_allocator]
static ALLOCATOR: allocations::Observer = allocations::Observer;

#[derive(Serialize)]
struct Measurement {
    rate: u32,
    speed: f32,
    pitch_semitones: i32,
    trial: usize,
    achieved_speed: f32,
    achieved_pitch: f32,
    kernel_buffer_bytes_excluding_fft_plans: usize,
    adapter_bytes: usize,
    retained_heap_bytes_including_fft_plans: usize,
    startup_cycle_ns: u64,
    output_frames: usize,
    input_frames: usize,
    cycles: usize,
    max_step_ns: u64,
    max_cycle_ns: u64,
    processing_ns_per_output_second: f64,
    process_cpu_ms_per_output_second: Option<f64>,
    indivisible_step_exceeds_period: [bool; 3],
}

fn measure(rate: u32, speed: f32, semitones: i32, trial: usize) -> Measurement {
    let signal = fixture(rate);
    let before_construction = allocations::snapshot();
    let mut processor = StretchProcessor::new(rate, 2).expect("candidate construction");
    let after_construction = allocations::snapshot();
    let retained_heap_bytes = (after_construction.allocated_bytes
        - before_construction.allocated_bytes)
        - (after_construction.freed_bytes - before_construction.freed_bytes);
    let (achieved_speed, achieved_pitch) = processor
        .set_ratio(speed, 2.0f32.powf(semitones as f32 / 12.0))
        .expect("ratio");
    let mut input = vec![0.0; processor.input_capacity_frames() * 2];
    let mut output = vec![0.0; processor.output_capacity_frames() * 2];
    let mut cursor = 0;
    let mut generated = 0;
    let mut startup_ns = 0;
    let mut cycles = 0;
    let mut input_frames = 0;
    let mut output_frames = 0;
    let mut total_ns = 0;
    let mut max_cycle_ns = 0;
    let mut max_step_ns = 0;
    let mut cpu_start = None;
    let mut iterations = 0;
    let before_processing = allocations::snapshot();
    while output_frames < rate as usize * 10 {
        iterations += 1;
        assert!(iterations < 100_000, "candidate made no bounded progress");
        let demand = processor.demand().expect("source demand");
        for sample in &mut input[..demand * 2] {
            *sample = signal[cursor % signal.len()];
            cursor += 1;
        }
        let measured = generated >= rate as usize;
        if measured && cpu_start.is_none() {
            cpu_start = sumi_application::diagnostics::process_cpu_snapshot().total_time_ms;
        }
        let start = Instant::now();
        let cycle = processor
            .process(&input[..demand * 2])
            .expect("candidate processing");
        processor
            .copy_output_frames(0, cycle.frames, &mut output[..cycle.frames * 2])
            .expect("interleave candidate output");
        black_box(&output[..cycle.frames * 2]);
        let elapsed = start.elapsed().as_nanos() as u64;
        if generated == 0 {
            startup_ns = startup_ns.max(elapsed);
        }
        if measured {
            cycles += 1;
            input_frames += demand;
            output_frames += cycle.frames;
            total_ns += elapsed;
            max_cycle_ns = max_cycle_ns.max(elapsed);
            max_step_ns = max_step_ns.max(cycle.max_step_ns);
        }
        generated += cycle.frames;
        assert!(
            cursor < signal.len() * 60,
            "candidate did not make bounded progress"
        );
    }
    allocations::assert_unchanged(before_processing);
    let cpu_ms = cpu_start
        .zip(sumi_application::diagnostics::process_cpu_snapshot().total_time_ms)
        .map(|(start, end)| end.saturating_sub(start) as f64);
    let seconds = output_frames as f64 / f64::from(rate);
    Measurement {
        rate,
        speed,
        pitch_semitones: semitones,
        trial,
        achieved_speed,
        achieved_pitch,
        kernel_buffer_bytes_excluding_fft_plans: processor.kernel_buffer_bytes(),
        adapter_bytes: processor.adapter_bytes(),
        retained_heap_bytes_including_fft_plans: retained_heap_bytes,
        startup_cycle_ns: startup_ns,
        output_frames,
        input_frames,
        cycles,
        max_step_ns,
        max_cycle_ns,
        processing_ns_per_output_second: total_ns as f64 / seconds,
        process_cpu_ms_per_output_second: cpu_ms.map(|ms| ms / seconds),
        indivisible_step_exceeds_period: [64, 256, 1024]
            .map(|frames| max_step_ns as f64 > frames as f64 * 1e9 / f64::from(rate)),
    }
}

fn main() {
    let output = std::env::args().nth(1).expect("pass a report JSON path");
    let mut rows = Vec::with_capacity(81);
    for rate in [44_100, 48_000, 96_000] {
        for speed in [0.5, 1.25, 2.0] {
            for semitones in [-12, 0, 12] {
                for trial in 1..=3 {
                    let row = measure(rate, speed, semitones, trial);
                    println!(
                        "{rate} Hz {speed}x {semitones:+} st trial {trial}: {:.2} ms/s, step {:.3} ms, buffers {:.2} MiB",
                        row.processing_ns_per_output_second / 1e6,
                        row.max_step_ns as f64 / 1e6,
                        (row.kernel_buffer_bytes_excluding_fft_plans + row.adapter_bytes) as f64
                            / 1_048_576.0
                    );
                    rows.push(row);
                }
            }
        }
    }
    let binary = std::env::current_exe().expect("bench executable");
    let provenance = collect(&ProvenanceRequest {
        binary_path: Some(&binary),
        fixture_paths: vec![
            Path::new("crates/sumi-application/tests/support/stretch_candidate/fixture.rs"),
            Path::new("crates/sumi-application/tests/support/stretch_candidate/allocations.rs"),
            Path::new("crates/sumi-bench/benches/time_stretch_candidate_perf.rs"),
            Path::new("Cargo.lock"),
        ],
        profile: Some("release"),
        attribution: vec![
            "audio-engine-core StretchProcessor; timestretch-core 0.16.0, Portable, MIT; isolated kernel screen",
        ],
    });
    let report = serde_json::json!({
        "provenance": provenance,
        "workload": "81 stereo cells, 10 output seconds after 1 second warm-up; no audio device",
        "callback_frames_compared": [64, 256, 1024],
        "direct_callback_necessary_budget_passed": rows.iter().all(|row| !row.indivisible_step_exceeds_period.iter().any(|exceeded| *exceeded)),
        "allocation_guard": "thread-local System allocator observer: zero allocation AND deallocation throughout startup and measured processing, including release builds",
        "limitations": "Owned buffer bytes exclude opaque FFT plans; constructor live heap includes plans and adapter but excludes harness fixtures/input. Neither is RSS. CPU includes fixture copies, timers and assertions; processing wall time excludes fixture copies. Necessary step budget screen only, no complete callback or listening acceptance.",
        "measurements": rows,
    });
    std::fs::write(
        output,
        serde_json::to_vec_pretty(&report).expect("serialize report"),
    )
    .expect("write report");
}
