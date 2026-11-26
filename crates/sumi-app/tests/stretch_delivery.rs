//! Worker/finite-stream gates; independent from the P0 steady tone screen.
#[path = "../benches/stretch_candidate/allocations.rs"]
mod allocations;
#[path = "../benches/stretch_candidate/fixture.rs"]
mod fixture;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use sumi_app::player::bench_support::stretch::{
    delivery,
    stream::{Controls, Source, SourceRead, Stream},
    DeliveryIdentity,
};

#[global_allocator]
static ALLOCATOR: allocations::Observer = allocations::Observer;

struct Tone {
    rate: u32,
    frames: u64,
    silent: bool,
    available: AtomicBool,
    max_fragment: usize,
}

const TEST_IDENTITY: DeliveryIdentity = DeliveryIdentity {
    track_identity: 1,
    seek_serial: 0,
    parameter_revision: 0,
};
impl Tone {
    fn new(rate: u32, seconds: u64) -> Self {
        Self {
            rate,
            frames: u64::from(rate) * seconds,
            silent: false,
            available: AtomicBool::new(true),
            max_fragment: usize::MAX,
        }
    }
}
impl Source for Tone {
    fn read(&self, frame: u64, output: &mut [f64]) -> SourceRead {
        if !self.available.load(Ordering::Acquire) {
            return SourceRead::default();
        }
        let frames = (output.len() / 2)
            .min(self.frames.saturating_sub(frame) as usize)
            .min(self.max_fragment);
        for (i, stereo) in output[..frames * 2]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .enumerate()
        {
            let t = (frame + i as u64) as f64 / f64::from(self.rate);
            let x = if self.silent || t < 1.0 {
                0.0
            } else {
                (t * std::f64::consts::TAU * 440.0).sin() * 0.25
            };
            stereo.copy_from_slice(&[x, -x]);
        }
        SourceRead {
            frames,
            eof: frame + frames as u64 == self.frames,
        }
    }
}

fn wait_for(worker: &delivery::Worker, epoch: u64, condition: impl Fn() -> bool) {
    let limit = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(!worker.failed(epoch), "worker failed");
        assert!(
            Instant::now() < limit,
            "worker failed to make bounded progress"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn finite_duration_onset_and_source_mapping_across_rates() {
    for rate in [44_100, 48_000, 96_000] {
        for speed in [0.5, 1.25, 2.0] {
            for semitones in [-12, 0, 12] {
                let source = Tone::new(rate, 3);
                let mut p = Stream::new(
                    rate,
                    2,
                    Controls {
                        speed,
                        semitones,
                        preserve_pitch: true,
                    },
                    0,
                )
                .unwrap();
                let expected = (source.frames as f64 / p.speed()).round() as u64;
                let mut output = [0.0; 256 * 2];
                let mut frames = 0;
                let mut onset = None;
                let mut last_source = 0.0;
                let before = allocations::snapshot();
                for _ in 0..30_000 {
                    let span = p.render(&source, &mut output).unwrap();
                    assert!((span.source_start - last_source).abs() < 1e-6);
                    last_source = span.source_end;
                    if onset.is_none() {
                        onset = output[..span.frames * 2]
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .position(|x| x[0].abs() > 0.05)
                            .map(|i| (frames + i as u64) as f64 * p.speed() / f64::from(rate));
                    }
                    frames += span.frames as u64;
                    if span.eof {
                        break;
                    }
                }
                allocations::assert_unchanged(before);
                assert_eq!(frames, expected, "duration {rate}/{speed}/{semitones}");
                assert!((last_source - source.frames as f64).abs() <= p.speed());
                let onset = onset.expect("missing tone");
                assert!(
                    (onset - 1.0).abs() < 0.03,
                    "onset {rate}/{speed}/{semitones}: {onset}"
                );
            }
        }
    }
}

#[test]
fn bypass_is_bit_exact_and_fragmented_source_does_not_become_eof() {
    let signal = fixture::fixture(48_000);
    struct Bytes(Vec<f64>);
    impl Source for Bytes {
        fn read(&self, frame: u64, output: &mut [f64]) -> SourceRead {
            let start = frame as usize * 2;
            let take = output.len().min(self.0.len().saturating_sub(start));
            output[..take].copy_from_slice(&self.0[start..start + take]);
            SourceRead {
                frames: take / 2,
                eof: start + take == self.0.len(),
            }
        }
    }
    let source = Bytes(signal);
    // Bypass never creates a native processor, including other sample rates.
    let mut p = Stream::new(192_000, 2, Controls::default(), 0).unwrap();
    let mut output = [0.0; 512];
    let mut cursor = 0;
    loop {
        let before = allocations::snapshot();
        let span = p.render(&source, &mut output).unwrap();
        allocations::assert_unchanged(before);
        assert_eq!(
            &output[..span.frames * 2],
            &source.0[cursor..cursor + span.frames * 2]
        );
        cursor += span.frames * 2;
        if span.eof {
            break;
        }
    }
    let mut source = Tone::new(48_000, 1);
    source.max_fragment = 37;
    let mut p = Stream::new(
        48_000,
        2,
        Controls {
            speed: 2.0,
            ..Controls::default()
        },
        0,
    )
    .unwrap();
    source.available.store(false, Ordering::Release);
    let span = p.render(&source, &mut output).unwrap();
    assert!(span.stalled && !span.eof && span.frames == 0);
    source.available.store(true, Ordering::Release);
    let mut frames = 0;
    let mut eof = false;
    for _ in 0..10_000 {
        let span = p.render(&source, &mut output).unwrap();
        frames += span.frames;
        if span.eof {
            eof = true;
            break;
        }
    }
    assert!(eof);
    assert_eq!(frames as u64, (48_000.0 / p.speed()).round() as u64);
}

#[test]
fn worker_backpressure_seek_rejects_old_partial_block_and_joins() {
    let (mut worker, mut consumer) = delivery::Worker::new(48_000, 2).unwrap();
    let first = worker
        .replace(
            Arc::new(Tone::new(48_000, 100)),
            48_000,
            Controls {
                speed: 1.25,
                ..Controls::default()
            },
            TEST_IDENTITY,
        )
        .unwrap();
    wait_for(&worker, first, || {
        worker.ready_blocks(first) * delivery::BLOCK_FRAMES == worker.capacity_frames()
    });
    let ahead = worker.read_ahead();
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(
        worker.read_ahead(),
        ahead,
        "backpressure must stop source reads"
    );
    let mut output = [0.0; 128];
    let before = allocations::snapshot();
    let span = consumer.read(first, TEST_IDENTITY, &mut output);
    allocations::assert_unchanged(before);
    assert_eq!(span.frames, 64);
    assert_eq!(span.source_start, 48_000.0);
    let mut silent = Tone::new(48_000, 100);
    silent.silent = true;
    let second = worker
        .replace(
            Arc::new(silent),
            96_000,
            Controls {
                speed: 0.5,
                ..Controls::default()
            },
            DeliveryIdentity {
                seek_serial: 1,
                ..TEST_IDENTITY
            },
        )
        .unwrap();
    assert_eq!(consumer.read(first, TEST_IDENTITY, &mut output).frames, 0);
    wait_for(&worker, second, || worker.ready_blocks(second) > 10);
    let before = allocations::snapshot();
    let current_identity = DeliveryIdentity {
        seek_serial: 1,
        ..TEST_IDENTITY
    };
    let span = consumer.read(second, current_identity, &mut output);
    allocations::assert_unchanged(before);
    assert_eq!(span.frames, 64);
    assert_eq!(span.source_start, 96_000.0);
    assert!(
        output.iter().all(|x| *x == 0.0),
        "old audio escaped epoch boundary"
    );
    let metrics = worker.metrics();
    assert!(metrics.kernel_buffer_bytes > 0);
    assert!(metrics.adapter_bytes > 0);
    assert!((metrics.achieved_speed - 0.5).abs() < 0.005);
    assert!(metrics.max_step_ns > 0);
    worker.shutdown().unwrap();
    worker.shutdown().unwrap();
}

#[test]
fn invalid_formats_and_controls_do_not_enter_worker() {
    for rate in [88_200, 192_000, 0] {
        assert!(delivery::Worker::new(rate, 2).is_err());
    }
    assert!(delivery::Worker::new(48_000, 6).is_err());
    let (mut worker, _consumer) = delivery::Worker::new(48_000, 2).unwrap();
    let source = Arc::new(Tone::new(48_000, 1));
    for speed in [f32::NAN, f32::INFINITY, 0.49, 2.01] {
        assert!(worker
            .replace(
                source.clone(),
                0,
                Controls {
                    speed,
                    ..Controls::default()
                },
                TEST_IDENTITY,
            )
            .is_err());
    }
    assert!(
        Controls {
            speed: 1.5,
            semitones: 12,
            preserve_pitch: false
        }
        .pitch()
            == 1.5
    );
    assert!(Controls {
        semitones: 12,
        preserve_pitch: false,
        ..Controls::default()
    }
    .bypass());
    // The candidate screen uses the same reusable processor as the worker.
    let p = audio_engine_core::processor::stretch::StretchProcessor::new(48_000, 2).unwrap();
    assert!(p.adapter_bytes() > 0);
}

#[test]
fn release_observer_detects_allocation_and_free_on_worker_threads() {
    std::thread::spawn(|| {
        let before = allocations::snapshot();
        let block = Box::new([std::hint::black_box(5u8); 2048]);
        std::hint::black_box(&block);
        drop(block);
        let after = allocations::snapshot();
        assert_eq!(after.allocations - before.allocations, 1);
        assert_eq!(after.deallocations - before.deallocations, 1);
        assert_eq!(after.allocated_bytes - before.allocated_bytes, 2048);
        assert_eq!(after.freed_bytes - before.freed_bytes, 2048);
    })
    .join()
    .unwrap();
}

#[test]
fn short_tail_is_exact_and_eof_stays_latched() {
    for frames in [0, 1, 37, 1000, 4097] {
        for speed in [0.5, 1.25, 2.0] {
            let mut source = Tone::new(48_000, 1);
            source.frames = frames;
            let mut stream = Stream::new(
                48_000,
                2,
                Controls {
                    speed,
                    ..Controls::default()
                },
                0,
            )
            .unwrap();
            let mut output = [0.0; 128];
            let mut count = 0;
            let mut eof = false;
            for _ in 0..1000 {
                let span = stream.render(&source, &mut output).unwrap();
                count += span.frames;
                if span.eof {
                    eof = true;
                    break;
                }
            }
            assert!(eof);
            assert_eq!(
                count as u64,
                (frames as f64 / stream.speed()).round() as u64
            );
        }
    }
    let (mut worker, mut consumer) = delivery::Worker::new(48_000, 2).unwrap();
    let mut source = Tone::new(48_000, 1);
    source.frames = 37;
    let epoch = worker
        .replace(Arc::new(source), 0, Controls::default(), TEST_IDENTITY)
        .unwrap();
    wait_for(&worker, epoch, || worker.ready_blocks(epoch) > 0);
    let mut output = [0.0; 128];
    let before = allocations::snapshot();
    let span = consumer.read(epoch, TEST_IDENTITY, &mut output);
    assert!(span.eof);
    assert_eq!(span.frames, 37);
    let end = consumer.read(epoch, TEST_IDENTITY, &mut output);
    assert!(end.eof && end.frames == 0);
    assert_eq!(end.source_end, 37.0);
    allocations::assert_unchanged(before);
}

#[test]
fn shutdown_releases_stalled_and_pending_sources_and_rejects_commands() {
    let (mut worker, _consumer) = delivery::Worker::new(48_000, 2).unwrap();
    let source = Arc::new(Tone::new(48_000, 100));
    source.available.store(false, Ordering::Release);
    let weak = Arc::downgrade(&source);
    worker
        .replace(
            source,
            0,
            Controls {
                speed: 1.25,
                ..Controls::default()
            },
            TEST_IDENTITY,
        )
        .unwrap();
    worker.shutdown().unwrap();
    assert!(weak.upgrade().is_none());
    assert!(worker
        .replace(
            Arc::new(Tone::new(48_000, 1)),
            0,
            Controls::default(),
            TEST_IDENTITY,
        )
        .is_err());
}

#[test]
fn finite_stream_keeps_audio_at_both_edges() {
    struct Edges {
        rate: u32,
    }
    impl Source for Edges {
        fn read(&self, start: u64, output: &mut [f64]) -> SourceRead {
            let end = u64::from(self.rate) * 3;
            let frames = (output.len() / 2).min(end.saturating_sub(start) as usize);
            for (i, pair) in output[..frames * 2]
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .enumerate()
            {
                let t = (start + i as u64) as f64 / f64::from(self.rate);
                let sample = if t < 0.2 || t >= 2.8 {
                    (t * std::f64::consts::TAU * 440.0).sin() * 0.25
                } else {
                    0.0
                };
                pair.fill(sample);
            }
            SourceRead {
                frames,
                eof: start + frames as u64 == end,
            }
        }
    }
    for rate in [44_100, 48_000, 96_000] {
        for speed in [0.5, 1.25, 2.0] {
            for semitones in [-12, 0, 12] {
                let mut p = Stream::new(
                    rate,
                    2,
                    Controls {
                        speed,
                        semitones,
                        preserve_pitch: true,
                    },
                    0,
                )
                .unwrap();
                let mut output = [0.0; 512];
                let mut energy = [0.0; 3];
                let mut rendered = 0;
                let mut eof = false;
                for _ in 0..30_000 {
                    let span = p.render(&Edges { rate }, &mut output).unwrap();
                    for (i, pair) in output[..span.frames * 2]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .enumerate()
                    {
                        let source_time = (rendered + i) as f64 * p.speed() / f64::from(rate);
                        let region = if source_time < 0.4 {
                            0
                        } else if source_time > 2.6 {
                            2
                        } else {
                            1
                        };
                        energy[region] += pair[0] * pair[0];
                    }
                    rendered += span.frames;
                    if span.eof {
                        eof = true;
                        break;
                    }
                }
                assert!(eof);
                let expected = 0.2 * f64::from(rate) * 0.25f64.powi(2) / 2.0 / p.speed();
                for (index, measured) in [energy[0], energy[2]].into_iter().enumerate() {
                    assert!((0.25..4.0).contains(&(measured / expected)),
                        "edge {index}, rate={rate}, speed={speed}, pitch={semitones}: energy ratio {}", measured / expected);
                }
                assert!(energy[1] < expected * 0.01, "silence contaminated");
            }
        }
    }
}

#[test]
fn replacement_during_source_read_cannot_publish_old_audio_as_new() {
    use std::sync::mpsc;
    struct HeldSource {
        entered: mpsc::SyncSender<()>,
        release: parking_lot::Mutex<mpsc::Receiver<()>>,
    }
    impl Source for HeldSource {
        fn read(&self, _frame: u64, output: &mut [f64]) -> SourceRead {
            self.entered.send(()).unwrap();
            self.release.lock().recv().unwrap();
            output.fill(0.75);
            SourceRead {
                frames: output.len() / 2,
                eof: false,
            }
        }
    }
    let (entered, wait_entered) = mpsc::sync_channel(1);
    let (release, wait_release) = mpsc::sync_channel(1);
    let (mut worker, mut consumer) = delivery::Worker::new(48_000, 2).unwrap();
    let old = worker
        .replace(
            Arc::new(HeldSource {
                entered,
                release: parking_lot::Mutex::new(wait_release),
            }),
            0,
            Controls::default(),
            TEST_IDENTITY,
        )
        .unwrap();
    wait_entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut source = Tone::new(48_000, 3);
    source.silent = true;
    let new = worker
        .replace(
            Arc::new(source),
            48_000,
            Controls::default(),
            DeliveryIdentity {
                track_identity: 2,
                ..TEST_IDENTITY
            },
        )
        .unwrap();
    assert_eq!(worker.ready_blocks(new), 0);
    release.send(()).unwrap();
    wait_for(&worker, new, || worker.ready_blocks(new) >= 2);
    let mut output = [0.0; 128];
    let before = allocations::snapshot();
    assert_eq!(consumer.read(old, TEST_IDENTITY, &mut output).frames, 0);
    let span = consumer.read(
        new,
        DeliveryIdentity {
            track_identity: 2,
            ..TEST_IDENTITY
        },
        &mut output,
    );
    assert_eq!(span.frames, 64);
    assert_eq!(span.source_start, 48_000.0);
    assert!(output.iter().all(|x| *x == 0.0));
    allocations::assert_unchanged(before);
}

#[test]
fn mono_worker_preserves_frame_units_through_partial_callback_reads() {
    struct Mono;
    impl Source for Mono {
        fn read(&self, start: u64, output: &mut [f64]) -> SourceRead {
            let frames = output.len().min(9_600u64.saturating_sub(start) as usize);
            for (i, sample) in output[..frames].iter_mut().enumerate() {
                *sample = ((start + i as u64) as f64 * std::f64::consts::TAU * 440.0 / 48_000.0)
                    .sin()
                    * 0.25;
            }
            SourceRead {
                frames,
                eof: start + frames as u64 == 9_600,
            }
        }
    }
    let (mut worker, mut consumer) = delivery::Worker::new(48_000, 1).unwrap();
    let epoch = worker
        .replace(
            Arc::new(Mono),
            0,
            Controls {
                speed: 1.25,
                ..Controls::default()
            },
            TEST_IDENTITY,
        )
        .unwrap();
    wait_for(&worker, epoch, || worker.ready_blocks(epoch) > 0);
    let mut samples = [0.0; 1024];
    let mut frames = 0;
    let mut energy = 0.0;
    let mut end = 0.0;
    let mut eof = false;
    for i in 0..1000 {
        let wanted = [64, 256, 1024][i % 3];
        let before = allocations::snapshot();
        let span = consumer.read(epoch, TEST_IDENTITY, &mut samples[..wanted]);
        allocations::assert_unchanged(before);
        if span.frames > 0 {
            assert!((span.source_start - end).abs() < 1e-6);
            end = span.source_end;
        }
        frames += span.frames;
        energy += samples[..span.frames].iter().map(|x| x * x).sum::<f64>();
        if span.eof {
            eof = true;
            break;
        }
        if span.frames == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    assert!(eof);
    assert_eq!(end, 9_600.0);
    assert_eq!(
        frames as u64,
        (9_600.0 / worker.metrics().achieved_speed).round() as u64
    );
    assert!(energy / frames as f64 > 0.005);
}
