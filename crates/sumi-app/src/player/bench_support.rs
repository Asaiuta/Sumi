//! Benchmark-only facade for playback resource-budget paths.
//!
//! This module intentionally exposes a small stable surface to external
//! `benches/` targets without making the full playback internals public.

#[doc(hidden)]
pub use super::callback::AUDIO_PROCESS_BUFFER_FRAMES;

/// Time-stretch implementation surface for isolated integration tests and benchmarks.
#[doc(hidden)]
pub mod stretch {
    pub use super::super::stretch::{delivery, stream};
    pub use delivery::{Consumer, DeliveryIdentity, Metrics, Worker, BLOCK_FRAMES, BUFFER_MS};
    pub use stream::{Controls, Rendered, Source, SourceRead, Stream, StreamError};

    /// Exercise the production owner and callback adapter in paced benchmarks.
    pub fn attach_playback_for_bench(
        shared: &std::sync::Arc<super::super::SharedState>,
        scratch: &mut super::super::CallbackScratch,
        rate: u32,
        channels: usize,
        controls: Controls,
    ) -> Result<(), String> {
        shared.stretch.set(controls)?;
        scratch.attach_stretch(shared, rate, channels)
    }

    pub fn join_playback_for_bench(shared: &super::super::SharedState) {
        shared.stretch.reap(true);
    }

    /// Wrap a fully published benchmark window with the same source adapter
    /// used for stretch delivery. Construction and ownership are off realtime.
    pub fn finite_window_source_for_bench(
        window: std::sync::Arc<super::PcmWindow>,
        end_frame: u64,
    ) -> Option<std::sync::Arc<dyn Source>> {
        use super::super::streaming::rt_view::{
            ProducerSnapshot, StreamingDecodeState, StreamingRtView, WindowIdentitySnapshot,
        };
        use super::super::stretch::window_source::WindowSource;
        use std::sync::Arc;

        let rt = Arc::new(StreamingRtView::new());
        let origin = window.origin_frame();
        if end_frame < origin {
            return None;
        }
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: window.epoch(),
            active: true,
        });
        rt.install_window(Some(window));
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: origin,
            produced_end_frame: end_frame,
            decode_state: StreamingDecodeState::EndOfStream,
        });
        Some(Arc::new(WindowSource::capture(rt)?))
    }
}

pub fn benchmark_resident_window_seeks_for_bench(
    iterations: usize,
) -> Vec<(&'static str, Vec<u64>)> {
    resident_window_seeks(iterations)
}
use super::spectrum::SpectrumBatch;
use super::streaming::memory::DecodedMemoryOwner;
use super::streaming::session::{LocalSessionConfig, PersistentStreamingSession};
use super::streaming::source::{
    LocalFileSourceFactory, OpenRequest, StreamFetchPolicy, StreamOpenIntent, StreamSourceFactory,
};
use super::MediaSourceAccess;
use crate::config::{PhaseResponse, ResampleQuality};
use crate::decoder::{DecodeCancelToken, StreamingDecoder};
use std::io::Write;
use std::time::Instant;

/// Bench wrapper around a persistent streaming session plus its local WAV
/// fixture, so source-seek benchmark can interleave persistent-seek and
/// reopen-probe measures on the SAME session.
pub struct SourceSeekBench {
    fixture: std::path::PathBuf,
    session: PersistentStreamingSession,
}

fn seek_fixture_path() -> std::path::PathBuf {
    std::path::Path::new(".tmp").join(format!("source-seek-bench-{}.wav", std::process::id()))
}

/// Open the fixture + persistent session. Caller is responsible for `finish()`.
pub fn open_source_seek_bench() -> SourceSeekBench {
    let path = seek_fixture_path();
    write_seek_bench_wav(&path);
    let cancel = DecodeCancelToken::new;
    let opened = LocalFileSourceFactory
        .open(OpenRequest {
            generation: 1,
            intent: StreamOpenIntent::InitialPlayback,
            path: &path,
            cancel: cancel(),
            source_access: &MediaSourceAccess::public_only(),
            expected_identity: None,
            fetch_policy: StreamFetchPolicy::LocalOnly,
        })
        .expect("open source-seek benchmark source");
    let session = PersistentStreamingSession::start_local_with_capacity(
        opened,
        1 << 20,
        LocalSessionConfig {
            target_output_sample_rate: Some(44_100),
            epoch: 1,
            origin_frame: 0,
            phase_response: PhaseResponse::Linear,
            resample_quality: ResampleQuality::High,
            window_owner: DecodedMemoryOwner::ActiveWindow,
        },
    )
    .expect("start source-seek benchmark session");
    SourceSeekBench {
        fixture: path,
        session,
    }
}

/// Path to the fixture WAV (for provenance hashing, relative to repo root).
pub fn source_seek_bench_fixture_path(seek_bench: &SourceSeekBench) -> &std::path::Path {
    &seek_bench.fixture
}

impl SourceSeekBench {
    /// Measure one persistent seek on the open session (alternating targets).
    pub fn persistent_seek(&mut self, index: usize) -> u64 {
        let target = if index.is_multiple_of(2) {
            10_000
        } else {
            80_000
        };
        let started = Instant::now();
        let serial = self.session.producer.request_source_seek(target);
        while self.session.producer.applied_source_seek_serial() < serial {
            std::hint::spin_loop();
        }
        started.elapsed().as_nanos().min(u64::MAX as u128) as u64
    }

    /// Measure one fresh reopen + probe on the same source.
    pub fn reopen_probe(&mut self) -> u64 {
        let cancel = DecodeCancelToken::new;
        let started = Instant::now();
        let opened = LocalFileSourceFactory
            .open(OpenRequest {
                generation: 1,
                intent: StreamOpenIntent::SourceSeekRecovery,
                path: &self.fixture,
                cancel: cancel(),
                source_access: &MediaSourceAccess::public_only(),
                expected_identity: Some(&self.session.identity),
                fetch_policy: StreamFetchPolicy::LocalOnly,
            })
            .expect("reopen source-seek benchmark source");
        let _ = StreamingDecoder::probe_opened_source(opened.source, None)
            .expect("probe reopened source-seek benchmark source");
        started.elapsed().as_nanos().min(u64::MAX as u128) as u64
    }

    /// Drop the session and remove the fixture.
    pub fn finish(self) {
        let _ = std::fs::remove_file(&self.fixture);
    }
}

/// Right-ordered percentile rank for sorted sample slices.
pub fn pct_rank(sorted: &[u64], rank: f64) -> u64 {
    sorted[((sorted.len() - 1) as f64 * rank).ceil() as usize]
}

/// Relative guard: a persistent seek p50 exceeding reopen+probe p50 by more
/// than `tolerance_ns` is a structural regression (deterministic check).
pub fn relative_guard_violated(
    persistent_p50_ns: u64,
    reopen_p50_ns: u64,
    tolerance_ns: u64,
) -> bool {
    i128::from(persistent_p50_ns) > i128::from(reopen_p50_ns) + i128::from(tolerance_ns)
}

fn write_seek_bench_wav(path: &std::path::Path) {
    const FRAMES: usize = 132_300;
    let data_bytes = FRAMES * std::mem::size_of::<i16>();
    let mut file = std::fs::File::create(path).expect("create seek benchmark fixture");
    file.write_all(b"RIFF").expect("write RIFF");
    file.write_all(&(36_u32 + data_bytes as u32).to_le_bytes())
        .expect("write size");
    file.write_all(b"WAVEfmt ").expect("write fmt");
    file.write_all(&16_u32.to_le_bytes())
        .expect("write fmt size");
    file.write_all(&1_u16.to_le_bytes()).expect("write format");
    file.write_all(&1_u16.to_le_bytes())
        .expect("write channels");
    file.write_all(&44_100_u32.to_le_bytes())
        .expect("write rate");
    file.write_all(&88_200_u32.to_le_bytes())
        .expect("write byte rate");
    file.write_all(&2_u16.to_le_bytes()).expect("write align");
    file.write_all(&16_u16.to_le_bytes()).expect("write bits");
    file.write_all(b"data").expect("write data");
    file.write_all(&(data_bytes as u32).to_le_bytes())
        .expect("write data size");
    file.write_all(&vec![0; data_bytes]).expect("write samples");
}

#[doc(hidden)]
pub use super::streaming::pcm_window::{
    geometry::PcmWindowGeometry, reader::PcmWindowReader, reader::ReadSlot,
    writer::PcmWindowWriter, writer::WriteSlot, PcmWindow, PcmWindowAccessError, PcmWindowError,
    PcmWindowParts, PublishedSlot, SlotState,
};

/// Construct an active playback window without exposing memory-ledger
/// ownership choices to external benchmark targets.
pub fn create_pcm_window_for_bench(
    geometry: PcmWindowGeometry,
    epoch: u64,
    origin_frame: u64,
) -> Result<PcmWindowParts, PcmWindowError> {
    PcmWindow::create(
        geometry,
        epoch,
        origin_frame,
        DecodedMemoryOwner::ActiveWindow,
    )
}

/// The existing callback's bounded copy, for comparing resident-source costs.
pub fn read_pcm_window_for_bench(
    reader: &mut PcmWindowReader,
    epoch: u64,
    start_frame: u64,
    output: &mut [f64],
) -> usize {
    super::streaming::callback_window::render_window_frames(reader, epoch, start_frame, output)
        .rendered_frames
}

pub type SpectrumBenchSender = crossbeam::channel::Sender<SpectrumBatch>;
pub type SpectrumBenchReceiver = crossbeam::channel::Receiver<SpectrumBatch>;

pub fn spectrum_channel_for_bench(capacity: usize) -> (SpectrumBenchSender, SpectrumBenchReceiver) {
    crossbeam::channel::bounded(capacity)
}

/// Publish through the production spectrum-frame store from an external benchmark.
pub fn publish_spectrum_frame_for_bench(shared: &super::SharedState, frame: super::SpectrumFrame) {
    shared
        .streaming
        .spectrum_data
        .store(std::sync::Arc::new(frame));
}

/// Install bounded benchmark PCM through the production windowed playback path.
pub fn install_pcm_window_for_bench(
    shared: &super::SharedState,
    samples: &[f64],
    channels: usize,
    sample_rate: u32,
) {
    use super::streaming::{
        memory::DecodedMemoryOwner,
        pcm_window::{geometry::PcmWindowGeometry, PcmWindow},
        rt_view::{
            ProducerSnapshot, StreamingDecodeState, StreamingRtView, WindowIdentitySnapshot,
        },
    };

    assert!(channels > 0 && samples.len().is_multiple_of(channels));
    let frames = samples.len() / channels;
    let smallest = PcmWindowGeometry::for_slot_count(channels, 1).expect("window geometry");
    let slot_count = frames.div_ceil(smallest.slot_frames()).max(1);
    let geometry = PcmWindowGeometry::for_slot_count(channels, slot_count).expect("window shape");
    if shared
        .loading
        .load_generation
        .load(std::sync::atomic::Ordering::Acquire)
        == 0
    {
        shared
            .loading
            .load_generation
            .store(1, std::sync::atomic::Ordering::Release);
    }
    let generation = shared
        .loading
        .load_generation
        .load(std::sync::atomic::Ordering::Acquire);
    let parts = PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow)
        .expect("benchmark PCM window");
    let mut writer = parts.writer;
    for (sequence, chunk) in samples.chunks(geometry.slot_samples()).enumerate() {
        let mut slot = writer
            .try_claim_owned(1, sequence as u64, 0)
            .expect("claim benchmark slot");
        slot.append_interleaved(chunk).expect("fill benchmark slot");
        slot.publish().expect("publish benchmark slot");
    }

    let rt = std::sync::Arc::new(StreamingRtView::new());
    rt.install_window(Some(parts.window));
    rt.publish_identity(WindowIdentitySnapshot {
        generation,
        epoch: 1,
        active: true,
    });
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 0,
        produced_end_frame: frames as u64,
        decode_state: StreamingDecodeState::EndOfStream,
    });
    shared.publish_windowed_session_rt(Some(rt));
    shared
        .streaming
        .windowed_streaming_enabled
        .store(true, std::sync::atomic::Ordering::Release);
    shared
        .streaming
        .streaming_active
        .store(true, std::sync::atomic::Ordering::Release);
    shared
        .total_frames
        .store(frames as u64, std::sync::atomic::Ordering::Release);
    shared
        .sample_rate
        .store(u64::from(sample_rate), std::sync::atomic::Ordering::Release);
    shared
        .channels
        .store(channels as u64, std::sync::atomic::Ordering::Release);
}

/// Per-call output sample capacity for one input block, as production sizes it.
///
/// Mirrors `output_stream.rs`, which reserves the callback's resample leftover
/// from exactly this bound.
pub fn resample_output_capacity_for_bench(
    resampler: &crate::processor::StreamingResampler,
    input_frames: usize,
    channels: usize,
) -> Result<usize, String> {
    super::resample_stream::max_output_samples_for_input(resampler, input_frames, channels)
}

/// Realtime driver path: resample one input block into caller-owned storage.
///
/// This is the exact helper the audio callback and the WASAPI loop use, so the
/// benchmark measures the production streaming contract rather than a
/// bench-local reimplementation. Returns interleaved output samples written.
pub fn resample_into_for_bench(
    resampler: &mut crate::processor::StreamingResampler,
    input: &[f64],
    output: &mut [f64],
    channels: usize,
) -> Result<usize, String> {
    super::resample_stream::resample_into(resampler, input, output, channels)
        .map_err(|error| format!("Resampling failed: {error}"))
}

/// Offline driver path: resample one input block and append it to an owned
/// buffer, reusing `scratch` across calls.
///
/// This is the exact helper the offline decode and gapless preload paths use.
pub fn resample_append_for_bench(
    resampler: &mut crate::processor::StreamingResampler,
    input: &[f64],
    output: &mut Vec<f64>,
    scratch: &mut Vec<f64>,
    channels: usize,
) -> Result<(), String> {
    super::resample_stream::resample_append(
        resampler,
        input,
        |chunk| {
            output.extend_from_slice(chunk);
            Ok(())
        },
        scratch,
        channels,
    )
}

/// Offline driver path: drain the resampler tail into an owned buffer.
///
/// This is the exact helper the offline decode and gapless preload paths use to
/// finish a stream.
pub fn resample_flush_for_bench(
    resampler: &mut crate::processor::StreamingResampler,
    output: &mut Vec<f64>,
    scratch: &mut Vec<f64>,
    channels: usize,
) -> Result<(), String> {
    super::resample_stream::flush_append(
        resampler,
        |chunk| {
            output.extend_from_slice(chunk);
            Ok(())
        },
        scratch,
        channels,
    )
}

fn resident_window_seeks(iterations: usize) -> Vec<(&'static str, Vec<u64>)> {
    use crate::player::streaming::memory::DecodedMemoryOwner;
    use crate::player::streaming::pcm_window::{geometry::PcmWindowGeometry, PcmWindow};
    use crate::player::streaming::rt_view::{
        ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
    };
    use crate::player::streaming::rt_view::{StreamingRtView, WindowSeekKind, WindowSeekResult};
    use crate::player::SharedState;
    use std::time::Instant;

    const SAMPLE_RATE: u64 = 48_000;
    const GENERATION: u64 = 1;
    const EPOCH: u64 = 1;

    let geometry = PcmWindowGeometry::for_slot_count(2, 2_048).expect("seek bench geometry");
    let parts = PcmWindow::create(geometry, EPOCH, 0, DecodedMemoryOwner::ActiveWindow)
        .expect("seek bench window");
    let mut writer = parts.writer;
    let base = SAMPLE_RATE * 60;
    let scenarios = [
        ("forward_100ms", base + SAMPLE_RATE / 10),
        ("forward_5s", base + SAMPLE_RATE * 5),
        ("forward_60s", base + SAMPLE_RATE * 60),
        ("backward_100ms", base - SAMPLE_RATE / 10),
        ("backward_5s", base - SAMPLE_RATE * 5),
        ("backward_60s", 0),
    ];
    let mut published_sequences = Vec::with_capacity(scenarios.len());
    for (_, target) in scenarios {
        let sequence = target / geometry.slot_frames() as u64;
        if published_sequences.contains(&sequence) {
            continue;
        }
        let mut slot = writer
            .try_claim_owned(EPOCH, sequence, 0)
            .expect("claim seek bench slot");
        slot.append_interleaved(&vec![0.0; geometry.slot_samples()])
            .expect("fill seek bench slot");
        slot.publish().expect("publish seek bench slot");
        published_sequences.push(sequence);
    }

    let rt = StreamingRtView::new();
    rt.install_window(Some(parts.window));
    rt.publish_identity(WindowIdentitySnapshot {
        generation: GENERATION,
        epoch: EPOCH,
        active: true,
    });
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 0,
        produced_end_frame: base + SAMPLE_RATE * 60 + geometry.slot_frames() as u64,
        decode_state: StreamingDecodeState::Ready,
    });
    let shared = SharedState::new();
    let mut source = super::callback::source::SourceState::new(2);
    let mut current_pos = base as usize;
    let mut rows = Vec::with_capacity(scenarios.len());

    for (name, target) in scenarios {
        let mut samples = Vec::with_capacity(iterations);
        for _ in 0..iterations {
            let kind = if target >= current_pos as u64 {
                WindowSeekKind::Forward
            } else {
                WindowSeekKind::Backward
            };
            let started = Instant::now();
            let serial = rt.request_seek(target, GENERATION, EPOCH, kind);
            assert!(source.consume_window_seek(&shared, &rt, &mut current_pos));
            samples.push(started.elapsed().as_nanos().min(u64::MAX as u128) as u64);
            let applied = rt.applied_seek().expect("applied resident seek");
            assert_eq!(applied.serial, serial);
            assert_eq!(applied.result, WindowSeekResult::Applied);
            assert_eq!(applied.audible_frame, target);
            assert_eq!(current_pos as u64, target);
        }
        rows.push((name, samples));
    }
    rows
}

#[cfg(test)]
mod source_seek_bench_tests {
    use super::{pct_rank, relative_guard_violated};

    #[test]
    fn pct_rank_returns_ranked_values() {
        let values = vec![100, 200, 300, 400, 500];
        assert_eq!(pct_rank(&values, 0.50), 300);
        assert_eq!(pct_rank(&values, 0.95), 500);
        assert_eq!(pct_rank(&values, 1.00), 500);
    }

    #[test]
    fn pct_rank_tiny_sample_is_stable() {
        let values = vec![42];
        assert_eq!(pct_rank(&values, 0.50), 42);
        assert_eq!(pct_rank(&values, 0.99), 42);
    }

    #[test]
    fn relative_guard_boundary_is_inclusive() {
        // Exactly at tolerance -> not violated.
        assert!(!relative_guard_violated(
            150_000 + 2_000_000,
            150_000,
            2_000_000
        ));
        // One ns over -> violated.
        assert!(relative_guard_violated(
            150_000 + 2_000_000 + 1,
            150_000,
            2_000_000
        ));
        // Normal healthy state (persistent much faster) -> not violated.
        assert!(!relative_guard_violated(8_000, 150_000, 2_000_000));
    }
}
