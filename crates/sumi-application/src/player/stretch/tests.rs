use super::{
    delivery::{BLOCK_FRAMES, DeliveryIdentity, Worker},
    stream::{Controls, Source, SourceRead, Stream},
    transition::TransitionStream,
};
use crate::player::streaming::memory::{DecodedMemoryOwner, process_decoded_memory_ledger};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

struct IndexedSource {
    end_frame: u64,
}

struct GatedIndexedSource {
    available: AtomicBool,
    end_frame: u64,
}

impl Source for GatedIndexedSource {
    fn read(&self, source_frame: u64, output: &mut [f64]) -> SourceRead {
        if !self.available.load(Ordering::Acquire) {
            return SourceRead::default();
        }
        IndexedSource {
            end_frame: self.end_frame,
        }
        .read(source_frame, output)
    }
}

impl Source for IndexedSource {
    fn read(&self, source_frame: u64, output: &mut [f64]) -> SourceRead {
        let requested = output.len() / 2;
        let frames = requested.min(self.end_frame.saturating_sub(source_frame) as usize);
        for (offset, frame) in output[..frames * 2]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .enumerate()
        {
            let value = (source_frame + offset as u64) as f64;
            frame.copy_from_slice(&[value, -value]);
        }
        SourceRead {
            frames,
            eof: source_frame + frames as u64 >= self.end_frame,
        }
    }
}

#[test]
fn parameter_transition_caches_old_tail_before_rebuilding_one_kernel() {
    const RATE: u32 = 48_000;
    let ledger = process_decoded_memory_ledger();
    let before = ledger.snapshot().reserved_by_owner[DecodedMemoryOwner::TimeStretch as usize];
    let mut stream = TransitionStream::new(
        RATE,
        2,
        Controls {
            speed: 1.5,
            ..Controls::default()
        },
        0,
    )
    .unwrap();
    let kernel_reservation =
        ledger.snapshot().reserved_by_owner[DecodedMemoryOwner::TimeStretch as usize] - before;
    assert_eq!(kernel_reservation, 16 * 1024 * 1024);

    let source = GatedIndexedSource {
        available: AtomicBool::new(false),
        end_frame: 20_000,
    };
    stream
        .transition(Controls {
            speed: 0.75,
            ..Controls::default()
        })
        .unwrap();
    let pending_reservation =
        ledger.snapshot().reserved_by_owner[DecodedMemoryOwner::TimeStretch as usize] - before;
    assert!(pending_reservation > kernel_reservation);
    assert!(pending_reservation < kernel_reservation + 32 * 1024);
    assert!(stream.transitioning());

    let mut output = [0.0; BLOCK_FRAMES * 2];
    let stalled = stream.render(&source, &mut output).unwrap();
    assert_eq!(
        (stalled.frames, stalled.source_start, stalled.source_end),
        (0, 0.0, 0.0)
    );
    assert!(stalled.stalled);
    assert_eq!(
        ledger.snapshot().reserved_by_owner[DecodedMemoryOwner::TimeStretch as usize],
        pending_reservation + before
    );

    source.available.store(true, Ordering::Release);
    let capture = stream.render(&source, &mut output).unwrap();
    assert_eq!(
        (capture.frames, capture.source_start, capture.source_end),
        (0, 0.0, 0.0)
    );
    assert!(capture.stalled);
    assert!(stream.kernel_buffer_bytes() > 0);

    let mut completed_fade_frames = 0;
    let mut previous_end = 0.0;
    let mut checked_rebuilt_kernel = false;
    for _ in 0..64 {
        if !stream.transitioning() {
            break;
        }
        let delivery = stream.render(&source, &mut output).unwrap();
        if delivery.frames == 0 {
            assert!(delivery.stalled);
            continue;
        }
        assert!((delivery.source_start - previous_end).abs() < 1e-6);
        if !checked_rebuilt_kernel {
            assert_eq!(
                ledger.snapshot().reserved_by_owner[DecodedMemoryOwner::TimeStretch as usize],
                pending_reservation + before,
                "rebuilding a non-bypass stream must reuse its single kernel reservation"
            );
            assert!(stream.kernel_buffer_bytes() > 0);
            checked_rebuilt_kernel = true;
        }
        assert!(
            output[..delivery.frames * 2]
                .iter()
                .all(|sample| sample.is_finite())
        );
        previous_end = delivery.source_end;
        completed_fade_frames += delivery.frames;
    }
    assert!(!stream.transitioning());
    assert!(checked_rebuilt_kernel);
    assert_eq!(completed_fade_frames, RATE as usize / 100);
    assert_eq!(
        ledger.snapshot().reserved_by_owner[DecodedMemoryOwner::TimeStretch as usize],
        kernel_reservation + before
    );
    drop(stream);
    assert_eq!(
        ledger.snapshot().reserved_by_owner[DecodedMemoryOwner::TimeStretch as usize],
        before
    );
}

#[test]
fn transition_uses_a_short_old_tail_only_after_published_eof() {
    let source = IndexedSource { end_frame: 128 };
    let mut stream = TransitionStream::new(48_000, 2, Controls::default(), 0).unwrap();
    stream.transition(Controls::default()).unwrap();
    let mut output = [0.0; BLOCK_FRAMES * 2];

    let rendered = stream.render(&source, &mut output).unwrap();

    assert_eq!(rendered.frames, 128);
    assert!(rendered.eof);
    assert_eq!((rendered.source_start, rendered.source_end), (0.0, 128.0));
    assert!(!stream.transitioning());
    assert_eq!(&output[..4], &[0.0, 0.0, 1.0, -1.0]);
}

fn wait_until_ready(worker: &Worker, epoch: u64) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while worker.ready_blocks(epoch) == 0 {
        assert!(!worker.failed(epoch), "stretch worker failed its job");
        assert!(
            Instant::now() < deadline,
            "stretch worker readiness timed out"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn unity_stream_is_an_exact_source_passthrough() {
    let source = IndexedSource { end_frame: 1_024 };
    let mut stream = Stream::new(48_000, 2, Controls::default(), 128).unwrap();
    let mut output = [0.0; 64 * 2];

    let rendered = stream.render(&source, &mut output).unwrap();

    assert_eq!(rendered.frames, 64);
    assert_eq!((rendered.source_start, rendered.source_end), (128.0, 192.0));
    assert_eq!(output[0..4], [128.0, -128.0, 129.0, -129.0]);
    assert!(stream.adapter_bytes() == 0);
}

#[test]
fn fractional_restart_rejects_an_oversized_source_reply() {
    struct Broken;
    impl Source for Broken {
        fn read(&self, _: u64, _: &mut [f64]) -> SourceRead {
            SourceRead {
                frames: usize::MAX,
                eof: false,
            }
        }
    }
    let mut stream = Stream::new_at(48_000, 2, Controls::default(), 0.25).unwrap();
    assert!(matches!(
        stream.render(&Broken, &mut [0.; 128]),
        Err(super::stream::StreamError::SourceExceededRequest)
    ));
}

#[test]
fn consumer_rejects_a_partially_consumed_block_after_epoch_change() {
    let (mut worker, mut consumer) = Worker::with_thread_init(48_000, 2, || {}).unwrap();
    let first = worker
        .replace(
            Arc::new(IndexedSource { end_frame: 10_000 }),
            0,
            Controls::default(),
            DeliveryIdentity::default(),
        )
        .unwrap();
    wait_until_ready(&worker, first);

    let mut prefix = [0.0; 32 * 2];
    let consumed = consumer.read(first, DeliveryIdentity::default(), &mut prefix);
    assert_eq!(consumed.frames, 32);
    assert_eq!(consumed.source_end, 32.0);

    let second = worker
        .replace(
            Arc::new(IndexedSource { end_frame: 10_000 }),
            2_000,
            Controls::default(),
            DeliveryIdentity {
                track_identity: 1,
                segment_serial: 1,

                parameter_revision: 0,
            },
        )
        .unwrap();
    wait_until_ready(&worker, second);

    let mut output = [0.0; BLOCK_FRAMES * 2];
    let identity = DeliveryIdentity {
        track_identity: 1,
        segment_serial: 1,

        parameter_revision: 0,
    };
    let consumed = consumer.read(second, identity, &mut output);
    assert_eq!(consumed.frames, BLOCK_FRAMES);
    assert_eq!(
        (consumed.source_start, consumed.source_end),
        (2_000.0, 2_256.0)
    );
    assert_eq!(output[0..4], [2_000.0, -2_000.0, 2_001.0, -2_001.0]);
    worker.shutdown().unwrap();
}
