use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::{black_box, spin_loop};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Instant;

use crossbeam::queue::ArrayQueue;
use serde::Serialize;
use sumi_application::player::bench_support::{
    PcmWindowAccessError, PcmWindowGeometry, create_pcm_window_for_bench,
};
use sumi_bench::bench_gate::{self, GateMode};
use sumi_bench::bench_provenance::{Provenance, ProvenanceRequest, collect as collect_provenance};

const CHANNELS: usize = 2;
const SLOT_COUNT: usize = 64;
const NON_POWER_OF_TWO_SLOT_COUNT: usize = SLOT_COUNT + 1;
const EPOCH: u64 = 1;

struct CountingAllocator;

static COUNT_ALLOCATIONS: AtomicBool = AtomicBool::new(false);
static ALLOCATION_COUNT: AtomicU64 = AtomicU64::new(0);
static ALLOCATION_BYTES: AtomicU64 = AtomicU64::new(0);

// SAFETY: every operation delegates to `System` with the original pointer and
// layout. The extra relaxed counters are observational and do not affect
// allocator ownership or synchronization.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: delegated with the caller-provided valid allocation layout.
        let ptr = unsafe { System.alloc(layout) };
        record_allocation(ptr, layout.size());
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: delegated with the caller-provided valid allocation layout.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        record_allocation(ptr, layout.size());
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: delegated with the pointer/layout pair and size supplied by
        // the allocator caller.
        let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
        record_allocation(new_ptr, new_size);
        new_ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: delegated with the same pointer/layout contract as received.
        unsafe { System.dealloc(ptr, layout) };
    }
}

#[global_allocator]
static GLOBAL_ALLOCATOR: CountingAllocator = CountingAllocator;

#[derive(Clone, Copy, Debug, Serialize)]
struct AllocationStats {
    count: u64,
    bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
struct LatencySummary {
    count: usize,
    p50: u64,
    p95: u64,
    p99: u64,
    p99_9: u64,
    p99_99: u64,
    max: u64,
}

#[derive(Clone, Debug, Serialize)]
struct TransportReport {
    name: &'static str,
    iterations: usize,
    sequential_ns_per_slot: f64,
    cross_thread_ns_per_slot: f64,
    sequential_latency_ns: LatencySummary,
    cross_thread_consumer_wait_latency_ns: LatencySummary,
    warm_allocations: AllocationStats,
}

struct CrossThreadReport {
    ns_per_slot: f64,
    consumer_wait_latency_ns: LatencySummary,
}

#[derive(Debug, Serialize)]
struct StretchSourceReport {
    frames_per_read: usize,
    direct_window_latency_ns: LatencySummary,
    stretch_source_latency_ns: LatencySummary,
    stretch_source_warm_allocations: AllocationStats,
}

#[derive(Debug, Serialize)]
struct BenchmarkReport {
    schema_version: u32,
    benchmark: &'static str,
    mode: &'static str,
    channels: usize,
    slot_count: usize,
    non_power_of_two_slot_count: usize,
    slot_frames: usize,
    slot_samples: usize,
    slot_payload_bytes: usize,
    current_queue: TransportReport,
    pcm_window: TransportReport,
    non_power_of_two_pcm_window: TransportReport,
    stretch_source_reads: Vec<StretchSourceReport>,
    provenance: Provenance,
}

fn main() {
    let args = std::env::args().collect::<Vec<_>>();
    let quick = args.iter().any(|arg| arg == "--quick");
    let heavy = args.iter().any(|arg| arg == "--heavy");
    let bench_args = bench_gate::parse_report_check_args_or_exit(&args);
    let check = bench_args.mode == GateMode::Check;
    if bench_args.gate_self_test {
        bench_gate::gate_self_test().expect("gate self-test failed");
        println!("bench_gate self_test=passed");
        return;
    }
    let report_path = args
        .windows(2)
        .find(|pair| pair[0] == "--report")
        .map(|pair| PathBuf::from(&pair[1]));
    let (mode, iterations) = if quick {
        ("quick", 500)
    } else if heavy {
        ("heavy", 20_000)
    } else {
        ("full", 5_000)
    };

    let geometry = PcmWindowGeometry::for_slot_count(CHANNELS, SLOT_COUNT)
        .expect("benchmark geometry must be valid");
    let non_power_geometry =
        PcmWindowGeometry::for_slot_count(CHANNELS, NON_POWER_OF_TWO_SLOT_COUNT)
            .expect("non-power-of-two benchmark geometry must be valid");
    let source = Arc::new(synthetic_slot(geometry.slot_frames(), CHANNELS));

    let current_queue = benchmark_current_queue(iterations, &source);
    let pcm_window = benchmark_pcm_window(iterations, "preallocated_pcm_window", &source, geometry);
    let non_power_of_two_pcm_window = benchmark_pcm_window(
        iterations,
        "preallocated_pcm_window_non_power_of_two",
        &source,
        non_power_geometry,
    );

    println!(
        "pcm_window_perf mode={mode} channels={CHANNELS} slots={SLOT_COUNT} slot_frames={} slot_bytes={} iterations={iterations}",
        geometry.slot_frames(),
        geometry.slot_payload_bytes()
    );
    print_transport(&current_queue);
    print_transport(&pcm_window);
    print_transport(&non_power_of_two_pcm_window);

    let stretch_source_reads: Vec<_> = [64, 256, 1024]
        .into_iter()
        .map(|frames| benchmark_stretch_source(iterations, frames))
        .collect();
    for result in &stretch_source_reads {
        println!(
            "stretch_window_read frames={} direct_p50_ns={} adapter_p50_ns={} adapter_p99_ns={} allocations={}",
            result.frames_per_read,
            result.direct_window_latency_ns.p50,
            result.stretch_source_latency_ns.p50,
            result.stretch_source_latency_ns.p99,
            result.stretch_source_warm_allocations.count
        );
    }

    if check {
        for result in &stretch_source_reads {
            assert_eq!(result.stretch_source_warm_allocations.count, 0);
        }
        assert!(
            current_queue.warm_allocations.count >= (iterations as u64) * 2,
            "allocated queue baseline must expose at least one Vec and Arc allocation per slot"
        );
        assert_eq!(
            pcm_window.warm_allocations.count, 0,
            "PCM window must allocate zero objects per published slot after construction"
        );
        assert_eq!(
            pcm_window.warm_allocations.bytes, 0,
            "PCM window must allocate zero bytes per published slot after construction"
        );
        assert_eq!(
            non_power_of_two_pcm_window.warm_allocations.count, 0,
            "non-power-of-two PCM window must allocate zero objects per published slot after construction"
        );
        assert_eq!(
            non_power_of_two_pcm_window.warm_allocations.bytes, 0,
            "non-power-of-two PCM window must allocate zero bytes per published slot after construction"
        );
    }

    if let Some(path) = report_path {
        let provenance = collect_provenance(&ProvenanceRequest {
            binary_path: None,
            fixture_paths: Vec::new(),
            profile: Some(mode),
            attribution: vec!["in-process", "allocation-count-only", "no-latency-claim"],
        });
        write_report(
            path,
            BenchmarkReport {
                schema_version: 1,
                benchmark: "pcm_window_perf",
                mode,
                channels: CHANNELS,
                slot_count: SLOT_COUNT,
                non_power_of_two_slot_count: NON_POWER_OF_TWO_SLOT_COUNT,
                slot_frames: geometry.slot_frames(),
                slot_samples: geometry.slot_samples(),
                slot_payload_bytes: geometry.slot_payload_bytes(),
                current_queue,
                pcm_window,
                non_power_of_two_pcm_window,
                stretch_source_reads,
                provenance,
            },
        );
    }
}

fn benchmark_stretch_source(iterations: usize, frames: usize) -> StretchSourceReport {
    use sumi_application::player::bench_support::{
        read_pcm_window_for_bench, stretch::finite_window_source_for_bench,
    };

    let geometry = PcmWindowGeometry::for_slot_count(CHANNELS, 2).unwrap();
    let parts = create_pcm_window_for_bench(geometry, EPOCH, 0).unwrap();
    let samples = synthetic_slot(geometry.slot_frames(), CHANNELS);
    let mut writer = parts.writer;
    for sequence in 0..2 {
        let mut slot = writer.try_claim_owned(EPOCH, sequence, 0).unwrap();
        slot.append_interleaved(&samples).unwrap();
        slot.publish().unwrap();
    }
    let source =
        finite_window_source_for_bench(parts.window, geometry.capacity_frames() as u64).unwrap();
    let mut reader = parts.reader;
    let start_frame = (geometry.slot_frames() - frames / 2) as u64;
    let mut output = vec![0.0; frames * CHANNELS];
    let mut direct = Vec::with_capacity(iterations);
    let mut adapted = Vec::with_capacity(iterations);
    for trial in 0..iterations + 100 {
        let direct_read = |reader: &mut _, output: &mut _| {
            let start = Instant::now();
            assert_eq!(
                read_pcm_window_for_bench(reader, EPOCH, start_frame, output),
                frames
            );
            black_box(&*output);
            elapsed_ns(start)
        };
        let adapter_read = |output: &mut _| {
            let start = Instant::now();
            assert_eq!(source.read(start_frame, output).frames, frames);
            black_box(&*output);
            elapsed_ns(start)
        };
        // Alternate ordering to avoid always measuring one path with warmer data.
        let (raw, wrapped) = if trial % 2 == 0 {
            (
                direct_read(&mut reader, &mut output),
                adapter_read(&mut output),
            )
        } else {
            let wrapped = adapter_read(&mut output);
            (direct_read(&mut reader, &mut output), wrapped)
        };
        if trial >= 100 {
            direct.push(raw);
            adapted.push(wrapped);
        }
    }
    let allocations = count_allocations(|| {
        for _ in 0..iterations {
            assert_eq!(source.read(start_frame, &mut output).frames, frames);
            black_box(&output);
        }
    });
    StretchSourceReport {
        frames_per_read: frames,
        direct_window_latency_ns: summarize_latency(direct),
        stretch_source_latency_ns: summarize_latency(adapted),
        stretch_source_warm_allocations: allocations,
    }
}

fn benchmark_current_queue(iterations: usize, source: &Arc<Vec<f64>>) -> TransportReport {
    let queue = ArrayQueue::new(SLOT_COUNT);
    for _ in 0..SLOT_COUNT / 2 {
        queue
            .push(Arc::new(source.as_ref().clone()))
            .expect("warm queue push");
        black_box(queue.pop().expect("warm queue pop"));
    }

    let started_at = Instant::now();
    for _ in 0..iterations {
        queue
            .push(Arc::new(source.as_ref().clone()))
            .expect("queue has immediate consumer capacity");
        let chunk = queue.pop().expect("published queue chunk");
        black_box(chunk[0]);
    }
    let sequential_ns_per_slot = started_at.elapsed().as_nanos() as f64 / iterations as f64;

    let mut latency_samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let started_at = Instant::now();
        queue
            .push(Arc::new(source.as_ref().clone()))
            .expect("queue has immediate consumer capacity");
        let chunk = queue.pop().expect("published queue chunk");
        black_box(chunk[0]);
        latency_samples.push(elapsed_ns(started_at));
    }

    let warm_allocations = count_allocations(|| {
        for _ in 0..iterations {
            queue
                .push(Arc::new(source.as_ref().clone()))
                .expect("queue has immediate consumer capacity");
            black_box(queue.pop().expect("published queue chunk"));
        }
    });

    let cross_thread = current_queue_cross_thread(iterations, source);
    TransportReport {
        name: "array_queue_arc_vec",
        iterations,
        sequential_ns_per_slot,
        cross_thread_ns_per_slot: cross_thread.ns_per_slot,
        sequential_latency_ns: summarize_latency(latency_samples),
        cross_thread_consumer_wait_latency_ns: cross_thread.consumer_wait_latency_ns,
        warm_allocations,
    }
}

fn benchmark_pcm_window(
    iterations: usize,
    name: &'static str,
    source: &Arc<Vec<f64>>,
    geometry: PcmWindowGeometry,
) -> TransportReport {
    let sequential_ns_per_slot = {
        let mut parts = create_pcm_window_for_bench(geometry, EPOCH, 0).expect("window allocation");
        let started_at = Instant::now();
        for sequence in 0..iterations as u64 {
            publish_and_consume(
                &mut parts.writer,
                &mut parts.reader,
                sequence,
                geometry.slot_count(),
                source,
            );
        }
        started_at.elapsed().as_nanos() as f64 / iterations as f64
    };

    let sequential_latency_ns = {
        let mut parts = create_pcm_window_for_bench(geometry, EPOCH, 0).expect("window allocation");
        let mut samples = Vec::with_capacity(iterations);
        for sequence in 0..iterations as u64 {
            let started_at = Instant::now();
            publish_and_consume(
                &mut parts.writer,
                &mut parts.reader,
                sequence,
                geometry.slot_count(),
                source,
            );
            samples.push(elapsed_ns(started_at));
        }
        summarize_latency(samples)
    };

    let warm_allocations = {
        let mut parts = create_pcm_window_for_bench(geometry, EPOCH, 0).expect("window allocation");
        count_allocations(|| {
            for sequence in 0..iterations as u64 {
                publish_and_consume(
                    &mut parts.writer,
                    &mut parts.reader,
                    sequence,
                    geometry.slot_count(),
                    source,
                );
            }
        })
    };

    let cross_thread = pcm_window_cross_thread(iterations, source, geometry);
    TransportReport {
        name,
        iterations,
        sequential_ns_per_slot,
        cross_thread_ns_per_slot: cross_thread.ns_per_slot,
        sequential_latency_ns,
        cross_thread_consumer_wait_latency_ns: cross_thread.consumer_wait_latency_ns,
        warm_allocations,
    }
}

fn publish_and_consume(
    writer: &mut sumi_application::player::bench_support::PcmWindowWriter,
    reader: &mut sumi_application::player::bench_support::PcmWindowReader,
    sequence: u64,
    slot_count: usize,
    source: &[f64],
) {
    let reclaim_before = sequence.saturating_sub(slot_count as u64).saturating_add(1);
    let mut slot = writer
        .try_claim(EPOCH, sequence, reclaim_before)
        .expect("sequential slot claim");
    slot.append_interleaved(source).expect("slot copy");
    slot.publish().expect("slot publication");
    let read = reader
        .try_claim_sequence(EPOCH, sequence)
        .expect("exact slot claim");
    black_box(read.samples()[0]);
    read.release();
}

fn current_queue_cross_thread(iterations: usize, source: &Arc<Vec<f64>>) -> CrossThreadReport {
    let queue = Arc::new(ArrayQueue::new(SLOT_COUNT));
    let barrier = Arc::new(Barrier::new(3));
    let producer_queue = Arc::clone(&queue);
    let producer_barrier = Arc::clone(&barrier);
    let producer_source = Arc::clone(source);
    let producer = thread::spawn(move || {
        producer_barrier.wait();
        for _ in 0..iterations {
            let mut chunk = Arc::new(producer_source.as_ref().clone());
            loop {
                match producer_queue.push(chunk) {
                    Ok(()) => break,
                    Err(returned) => {
                        chunk = returned;
                        spin_loop();
                    }
                }
            }
        }
    });

    let consumer_queue = Arc::clone(&queue);
    let consumer_barrier = Arc::clone(&barrier);
    let consumer = thread::spawn(move || {
        let mut wait_samples = Vec::with_capacity(iterations);
        consumer_barrier.wait();
        for _ in 0..iterations {
            let waiting_since = Instant::now();
            loop {
                if let Some(chunk) = consumer_queue.pop() {
                    black_box(chunk[0]);
                    wait_samples.push(elapsed_ns(waiting_since));
                    break;
                }
                spin_loop();
            }
        }
        wait_samples
    });

    barrier.wait();
    let started_at = Instant::now();
    producer.join().expect("queue producer thread");
    let wait_samples = consumer.join().expect("queue consumer thread");
    CrossThreadReport {
        ns_per_slot: started_at.elapsed().as_nanos() as f64 / iterations as f64,
        consumer_wait_latency_ns: summarize_latency(wait_samples),
    }
}

fn pcm_window_cross_thread(
    iterations: usize,
    source: &Arc<Vec<f64>>,
    geometry: PcmWindowGeometry,
) -> CrossThreadReport {
    let parts = create_pcm_window_for_bench(geometry, EPOCH, 0).expect("window allocation");
    let barrier = Arc::new(Barrier::new(3));
    let consumed_sequence = Arc::new(AtomicU64::new(0));

    let producer_barrier = Arc::clone(&barrier);
    let producer_consumed = Arc::clone(&consumed_sequence);
    let producer_source = Arc::clone(source);
    let mut writer = parts.writer;
    let producer = thread::spawn(move || {
        producer_barrier.wait();
        for sequence in 0..iterations as u64 {
            loop {
                let reclaim_before = producer_consumed.load(Ordering::Acquire);
                match writer.try_claim(EPOCH, sequence, reclaim_before) {
                    Ok(mut slot) => {
                        slot.append_interleaved(&producer_source)
                            .expect("slot copy");
                        slot.publish().expect("slot publication");
                        break;
                    }
                    Err(
                        PcmWindowAccessError::SlotBusy { .. }
                        | PcmWindowAccessError::SlotNotReclaimable { .. },
                    ) => spin_loop(),
                    Err(error) => panic!("unexpected producer claim error: {error}"),
                }
            }
        }
    });

    let consumer_barrier = Arc::clone(&barrier);
    let consumer_consumed = Arc::clone(&consumed_sequence);
    let mut reader = parts.reader;
    let consumer = thread::spawn(move || {
        let mut wait_samples = Vec::with_capacity(iterations);
        consumer_barrier.wait();
        for sequence in 0..iterations as u64 {
            let waiting_since = Instant::now();
            loop {
                match reader.try_claim_sequence(EPOCH, sequence) {
                    Ok(slot) => {
                        black_box(slot.samples()[0]);
                        slot.release();
                        consumer_consumed.store(sequence + 1, Ordering::Release);
                        wait_samples.push(elapsed_ns(waiting_since));
                        break;
                    }
                    Err(
                        PcmWindowAccessError::SlotBusy { .. }
                        | PcmWindowAccessError::SequenceUnavailable { .. },
                    ) => spin_loop(),
                    Err(error) => panic!("unexpected consumer claim error: {error}"),
                }
            }
        }
        wait_samples
    });

    barrier.wait();
    let started_at = Instant::now();
    producer.join().expect("window producer thread");
    let wait_samples = consumer.join().expect("window consumer thread");
    black_box(parts.window);
    CrossThreadReport {
        ns_per_slot: started_at.elapsed().as_nanos() as f64 / iterations as f64,
        consumer_wait_latency_ns: summarize_latency(wait_samples),
    }
}

fn count_allocations(operation: impl FnOnce()) -> AllocationStats {
    ALLOCATION_COUNT.store(0, Ordering::Relaxed);
    ALLOCATION_BYTES.store(0, Ordering::Relaxed);
    COUNT_ALLOCATIONS.store(true, Ordering::Release);
    operation();
    COUNT_ALLOCATIONS.store(false, Ordering::Release);
    AllocationStats {
        count: ALLOCATION_COUNT.load(Ordering::Relaxed),
        bytes: ALLOCATION_BYTES.load(Ordering::Relaxed),
    }
}

fn record_allocation(ptr: *mut u8, bytes: usize) {
    if !ptr.is_null() && COUNT_ALLOCATIONS.load(Ordering::Relaxed) {
        ALLOCATION_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOCATION_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

fn summarize_latency(mut samples: Vec<u64>) -> LatencySummary {
    samples.sort_unstable();
    LatencySummary {
        count: samples.len(),
        p50: nearest_rank(&samples, 0.50),
        p95: nearest_rank(&samples, 0.95),
        p99: nearest_rank(&samples, 0.99),
        p99_9: nearest_rank(&samples, 0.999),
        p99_99: nearest_rank(&samples, 0.9999),
        max: samples.last().copied().unwrap_or(0),
    }
}

fn nearest_rank(sorted: &[u64], percentile: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (percentile * sorted.len() as f64).ceil() as usize;
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

fn elapsed_ns(started_at: Instant) -> u64 {
    started_at.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64
}

fn synthetic_slot(frames: usize, channels: usize) -> Vec<f64> {
    (0..frames * channels)
        .map(|sample| ((sample % 1024) as f64 - 512.0) / 512.0)
        .collect()
}

fn print_transport(report: &TransportReport) {
    println!(
        "pcm_window_transport name={} sequential_ns_per_slot={:.3} cross_thread_ns_per_slot={:.3} alloc_count={} alloc_bytes={} sequential_p50_ns={} sequential_p95_ns={} sequential_p99_ns={} sequential_p99_9_ns={} sequential_p99_99_ns={} sequential_max_ns={} cross_thread_wait_p50_ns={} cross_thread_wait_p95_ns={} cross_thread_wait_p99_ns={} cross_thread_wait_p99_9_ns={} cross_thread_wait_p99_99_ns={} cross_thread_wait_max_ns={}",
        report.name,
        report.sequential_ns_per_slot,
        report.cross_thread_ns_per_slot,
        report.warm_allocations.count,
        report.warm_allocations.bytes,
        report.sequential_latency_ns.p50,
        report.sequential_latency_ns.p95,
        report.sequential_latency_ns.p99,
        report.sequential_latency_ns.p99_9,
        report.sequential_latency_ns.p99_99,
        report.sequential_latency_ns.max,
        report.cross_thread_consumer_wait_latency_ns.p50,
        report.cross_thread_consumer_wait_latency_ns.p95,
        report.cross_thread_consumer_wait_latency_ns.p99,
        report.cross_thread_consumer_wait_latency_ns.p99_9,
        report.cross_thread_consumer_wait_latency_ns.p99_99,
        report.cross_thread_consumer_wait_latency_ns.max
    );
}

fn write_report(path: PathBuf, report: BenchmarkReport) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap_or_else(|error| {
            panic!(
                "failed to create PCM window benchmark report directory '{}': {error}",
                parent.display()
            )
        });
    }
    let json = serde_json::to_vec_pretty(&report).expect("PCM window report JSON serialization");
    std::fs::write(&path, json).unwrap_or_else(|error| {
        panic!(
            "failed to write PCM window benchmark report '{}': {error}",
            path.display()
        )
    });
    println!("pcm_window_report path={}", path.display());
}
