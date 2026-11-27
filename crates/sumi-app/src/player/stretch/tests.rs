use super::{
    delivery::{DeliveryIdentity, Worker, BLOCK_FRAMES},
    stream::{Controls, Source, SourceRead, Stream},
};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

struct IndexedSource {
    end_frame: u64,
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
                seek_serial: 1,
                window_seek_serial: 0,
                parameter_revision: 0,
            },
        )
        .unwrap();
    wait_until_ready(&worker, second);

    let mut output = [0.0; BLOCK_FRAMES * 2];
    let identity = DeliveryIdentity {
        track_identity: 1,
        seek_serial: 1,
        window_seek_serial: 0,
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
