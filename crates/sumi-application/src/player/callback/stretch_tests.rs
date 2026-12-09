use super::*;
use crate::player::PlaybackSpeed;
use crate::player::{
    resample_stream,
    streaming::{memory::DecodedMemoryOwner, rt_view::StreamingRtView},
};
use std::time::{Duration, Instant};

struct Fixture {
    shared: Arc<SharedState>,
    scratch: CallbackScratch,
    chain: DspChain,
    loudness: Arc<AtomicLoudnessState>,

    resampler: Option<StreamingResampler>,
}
impl Fixture {
    fn new(controls: PlaybackSpeed) -> Self {
        let shared = Arc::new(SharedState::new());
        shared.sample_rate.store(48_000, Ordering::Release);
        shared.channels.store(2, Ordering::Release);
        shared.total_frames.store(480_017, Ordering::Release);
        shared.loading.load_generation.store(1, Ordering::Release);
        let samples = (0..480_017 * 2)
            .map(|sample| {
                ((sample / 2) as f64 * std::f64::consts::TAU * 440.0 / 48_000.0).sin() * 0.25
            })
            .collect::<Vec<_>>();
        crate::player::bench_support::install_pcm_window_for_bench(&shared, &samples, 2, 48_000);
        shared.stretch.set(controls).unwrap();
        let loudness = Arc::new(AtomicLoudnessState::default());
        loudness.set_enabled(false);
        let mut scratch = CallbackScratch::new(2);
        scratch.attach_stretch(&shared, 48_000, 2).unwrap();
        shared.state.store(PlayerState::Playing);
        Self {
            shared,
            scratch,
            chain: DspChain::with_capacity(0, 48_000).unwrap(),
            loudness,

            resampler: None,
        }
    }
    fn render(&mut self, output: &mut [f32]) {
        assert_no_alloc::assert_no_alloc(|| {
            audio_callback_lockfree(
                output,
                crate::player::CallbackContext {
                    shared: &self.shared,
                    dsp_chain: &mut self.chain,
                    final_noise_shaper: None,
                    loudness_state: &self.loudness,
                    channels: 2,
                    resampler: &mut self.resampler,
                    scratch: &mut self.scratch,
                },
            )
        });
    }
    fn reach(&mut self, controls: PlaybackSpeed) {
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut output = [0.0; 512];
        while self.shared.stretch.effective() != controls {
            assert!(
                Instant::now() < deadline,
                "effective controls did not catch up"
            );
            self.render(&mut output);
            assert!(!self.shared.stretch.failed());
            std::thread::sleep(Duration::from_millis(6));
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.shared.stretch.reap(true);
    }
}

#[test]
fn playing_source_seek_keeps_new_pcm_audible_while_stretch_prepares() {
    let controls = PlaybackSpeed {
        speed: 2.,
        ..PlaybackSpeed::default()
    };
    let mut fixture = Fixture::new(controls);
    let mut output = [0.; 512];
    fixture.render(&mut output);
    fixture.shared.request_seek_to_frame(144_000);
    fixture.render(&mut output);
    assert_eq!(fixture.shared.position_frames(), 144_256);
    assert_eq!(fixture.shared.stretch.effective(), PlaybackSpeed::default());
    for (index, sample) in output.iter().enumerate() {
        let source_sample =
            ((144_000 + index / 2) as f64 * std::f64::consts::TAU * 440.0 / 48_000.0).sin() * 0.25;
        assert!((*sample - source_sample as f32).abs() < 1e-6);
    }
    fixture.reach(controls);
    assert_eq!(
        fixture
            .shared
            .realtime_metrics
            .audio_underrun_count
            .load(Ordering::Acquire),
        0
    );
    assert!(fixture.shared.position_frames() > 148_800);
}

#[test]
fn retained_ab_returns_use_prepared_audio_without_callback_underruns() {
    use crate::player::streaming::rt_view::WindowSeekKind;
    let mut fixture = Fixture::new(PlaybackSpeed {
        speed: 2.,
        ..PlaybackSpeed::default()
    });
    let rt = window(480_000, 0.25);
    rt.set_retention_floor(Some(4800));
    fixture
        .shared
        .streaming
        .windowed_session_rt
        .store(Some(Arc::clone(&rt)));
    fixture
        .shared
        .streaming
        .windowed_streaming_enabled
        .store(true, Ordering::Release);
    fixture
        .shared
        .total_frames
        .store(480_000, Ordering::Release);
    fixture.shared.state.store(PlayerState::Paused);
    let mut output = [0.; 512];
    fixture.render(&mut output);
    std::thread::sleep(Duration::from_millis(400));
    fixture.shared.state.store(PlayerState::Playing);
    for lap in 0..5 {
        for _ in 0..60 {
            fixture.render(&mut output);
            std::thread::sleep(Duration::from_millis(6));
        }
        // Several transport requests may coalesce before the callback applies
        // A. Prepared output must not depend on the serial being exactly +1.
        rt.request_seek(5200, 1, 1, WindowSeekKind::Backward);
        let serial = rt.request_seek(4800, 1, 1, WindowSeekKind::Backward);
        fixture.render(&mut output);
        assert_eq!(rt.applied_seek().unwrap().serial, serial);
        assert!(
            fixture.scratch.source.stretch_active(),
            "lap {lap} lost its prepared segment"
        );
        assert_eq!(
            fixture
                .shared
                .realtime_metrics
                .audio_underrun_count
                .load(Ordering::Acquire),
            0,
            "lap {lap}"
        );
        assert!(fixture.shared.position_frames() >= 4800);
        assert!(fixture.shared.position_frames() < 5400);
    }
    rt.set_retention_floor(None);
}

#[test]
fn resampled_stretch_matches_finite_reference_including_the_tail_and_seek_reset() {
    use crate::player::stretch::stream::{Source, SourceRead, Stream};
    struct Samples(Arc<Vec<f64>>);
    impl Source for Samples {
        fn read(&self, frame: u64, output: &mut [f64]) -> SourceRead {
            let start = (frame as usize).min(self.0.len() / 2);
            let frames = (output.len() / 2).min(self.0.len() / 2 - start);
            output[..frames * 2].copy_from_slice(&self.0[start * 2..(start + frames) * 2]);
            SourceRead {
                frames,
                eof: start + frames == self.0.len() / 2,
            }
        }
    }
    let controls = PlaybackSpeed {
        speed: 0.75,
        semitones: 3,
        preserve_pitch: true,
    };
    let mut fixture = Fixture::new(controls);
    let source = Samples(Arc::new(
        (0..16_017 * 2)
            .map(|i| ((i / 2) as f64 * 0.07).sin() * 0.3)
            .collect(),
    ));
    crate::player::bench_support::install_pcm_window_for_bench(
        &fixture.shared,
        &source.0,
        2,
        48_000,
    );
    fixture.shared.total_frames.store(16_017, Ordering::Release);
    fixture.shared.state.store(PlayerState::Paused);
    fixture.shared.request_seek_to_frame(1017);
    fixture.resampler = Some(StreamingResampler::new(2, 48_000, 44_100).unwrap());
    let mut output = [0.; 128];
    fixture.render(&mut output);
    std::thread::sleep(Duration::from_millis(150));
    fixture.shared.state.store(PlayerState::Playing);

    let mut reference_stream = Stream::new(48_000, 2, controls, 1017).unwrap();
    let mut reference_resampler = StreamingResampler::new(2, 48_000, 44_100).unwrap();
    let mut expected = Vec::new();
    let mut resample_scratch = Vec::new();
    loop {
        let mut block = [0.; 512];
        let span = reference_stream.render(&source, &mut block).unwrap();
        resample_stream::resample_append(
            &mut reference_resampler,
            &block[..span.frames * 2],
            |samples| {
                expected.extend(samples.iter().map(|sample| *sample as f32));
                Ok(())
            },
            &mut resample_scratch,
            2,
        )
        .unwrap();
        if span.eof {
            break;
        }
    }
    resample_stream::flush_append(
        &mut reference_resampler,
        |samples| {
            expected.extend(samples.iter().map(|sample| *sample as f32));
            Ok(())
        },
        &mut resample_scratch,
        2,
    )
    .unwrap();
    let mut actual = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while fixture.shared.state.load() == PlayerState::Playing {
        assert!(Instant::now() < deadline);
        fixture.render(&mut output);
        actual.extend_from_slice(&output);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(actual.len() >= expected.len());
    let error = actual
        .iter()
        .zip(&expected)
        .map(|(a, b)| (a - b).abs())
        .fold(0f32, f32::max);
    assert!(
        error < 1e-6,
        "full stream including resampler tail differs: {error}"
    );
    assert!(actual[expected.len()..].iter().all(|v| *v == 0.));
    assert_eq!(fixture.shared.position_frames(), 16_017);
    assert_eq!(
        fixture
            .shared
            .realtime_metrics
            .audio_underrun_count
            .load(Ordering::Acquire),
        0
    );
}

#[test]
fn production_callback_enters_changes_and_leaves_stretch_without_rt_allocation() {
    let mut fixture = Fixture::new(PlaybackSpeed::default());
    let mut output = [0.0; 512];
    fixture.render(&mut output);
    assert_eq!(fixture.shared.position_frames(), 256);
    let slow = PlaybackSpeed {
        speed: 0.75,
        semitones: 3,
        preserve_pitch: true,
    };
    fixture.shared.stretch.set(slow).unwrap();
    fixture.reach(slow);
    let fast = PlaybackSpeed {
        speed: 1.5,
        semitones: -7,
        preserve_pitch: false,
    };
    fixture.shared.stretch.set(fast).unwrap();
    fixture.reach(fast);
    fixture
        .shared
        .stretch
        .set(PlaybackSpeed::default())
        .unwrap();
    fixture.reach(PlaybackSpeed::default());
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.scratch.source.stretch_active() {
        assert!(Instant::now() < deadline);
        fixture.render(&mut output);
        std::thread::sleep(Duration::from_millis(6));
    }
    let position = fixture.shared.position_frames() as usize;
    fixture.render(&mut output);
    for (index, actual) in output.iter().enumerate() {
        let expected =
            (((position * 2 + index) / 2) as f64 * std::f64::consts::TAU * 440.0 / 48_000.0).sin()
                * 0.25;
        assert_eq!(
            actual.to_bits(),
            (expected as f32).to_bits(),
            "position={position}, index={index}, actual={actual}, expected={expected}, gain={}",
            fixture.loudness.current_gain_db()
        );
    }
    assert_eq!(fixture.shared.position_frames(), position as u64 + 256);
}

#[test]
fn paused_seek_discards_stale_transformed_output_and_resumes_at_source_target() {
    let slow = PlaybackSpeed {
        speed: 0.5,
        ..PlaybackSpeed::default()
    };
    let mut fixture = Fixture::new(slow);
    fixture.reach(slow);
    fixture.shared.state.store(PlayerState::Paused);
    fixture.shared.request_seek_to_frame(96_000);
    let mut output = [1.0; 512];
    fixture.render(&mut output);
    assert_eq!(output, [0.0; 512]);
    assert_eq!(fixture.shared.position_frames(), 96_000);
    std::thread::sleep(Duration::from_millis(100));
    fixture.shared.state.store(PlayerState::Playing);
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.shared.position_frames() == 96_000 {
        assert!(Instant::now() < deadline);
        fixture.render(&mut output);
        std::thread::sleep(Duration::from_millis(6));
    }
    assert_eq!(fixture.shared.position_frames(), 96_128);
    assert!(output.iter().any(|sample| sample.abs() > 0.01));
}

fn window(frames: usize, value: f64) -> Arc<StreamingRtView> {
    use crate::player::streaming::{
        pcm_window::{PcmWindow, geometry::PcmWindowGeometry},
        rt_view::{ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot},
    };
    let geometry = PcmWindowGeometry::for_slot_count(2, frames.div_ceil(4096)).unwrap();
    let parts = PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow).unwrap();
    let mut writer = parts.writer;
    for sequence in 0..frames.div_ceil(geometry.slot_frames()) {
        let count = (frames - sequence * geometry.slot_frames()).min(geometry.slot_frames());
        let mut slot = writer.try_claim_owned(1, sequence as u64, 0).unwrap();
        slot.append_interleaved(&vec![value; count * 2]).unwrap();
        slot.publish().unwrap();
    }
    let rt = Arc::new(StreamingRtView::new());
    rt.install_window(Some(parts.window));
    rt.publish_identity(WindowIdentitySnapshot {
        generation: 1,
        epoch: 1,
        active: true,
    });
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 0,
        produced_end_frame: frames as u64,
        decode_state: StreamingDecodeState::EndOfStream,
    });
    rt
}

#[test]
fn transformed_gapless_preload_uses_existing_claim_and_keeps_callback_filled() {
    gapless(None);
}

#[test]
fn prepared_gapless_adopts_the_latest_speed_and_unity_request() {
    gapless(Some(PlaybackSpeed {
        speed: 0.75,
        semitones: 3,
        preserve_pitch: true,
    }));
    gapless(Some(PlaybackSpeed::default()));
}

fn gapless(edit: Option<PlaybackSpeed>) {
    use crate::player::streaming::rt_view::PendingPreloadIdentity;
    let mut fixture = Fixture::new(PlaybackSpeed::default());
    let current = window(32_000, 0.1);
    let pending = window(96_000, 0.25);
    let shared = &fixture.shared;
    shared
        .streaming
        .streaming_active
        .store(true, Ordering::Release);
    shared
        .streaming
        .windowed_streaming_enabled
        .store(true, Ordering::Release);
    shared.total_frames.store(32_000, Ordering::Release);
    shared.publish_windowed_session_rt(Some(current));
    shared.begin_preload("next.wav".into(), Some(9)).unwrap();
    pending.publish_pending_preload_identity(PendingPreloadIdentity {
        load_generation: 1,
        preload_generation: shared.preload_generation(),
        queue_entry_id: Some(9),
    });
    shared
        .preload
        .windowed_pending_rt
        .store(Some(Arc::clone(&pending)));
    assert!(shared.publish_pending_preload_owner(shared.preload_generation()));
    shared
        .preload
        .streaming_pending_total_frames
        .store(96_000, Ordering::Release);
    shared
        .preload
        .streaming_pending_channels
        .store(2, Ordering::Release);
    shared
        .stretch
        .set(PlaybackSpeed {
            speed: 1.5,
            ..PlaybackSpeed::default()
        })
        .unwrap();
    fixture.scratch.attach_stretch(shared, 48_000, 2).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let mut output = [0.0; 512];
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut edited = false;
    while !fixture.shared.gapless_swap_pending() {
        assert!(Instant::now() < deadline);
        if !edited && fixture.shared.position_frames() >= 30_000 {
            if let Some(controls) = edit {
                fixture.shared.stretch.set(controls).unwrap();
            }
            edited = true;
        }
        fixture.render(&mut output);
        assert_eq!(
            fixture
                .shared
                .realtime_metrics
                .audio_underrun_count
                .load(Ordering::Acquire),
            0
        );
        std::thread::sleep(Duration::from_millis(6));
    }
    assert!(Arc::ptr_eq(
        fixture
            .shared
            .streaming
            .windowed_session_rt
            .load()
            .as_ref()
            .unwrap(),
        &pending
    ));
    assert!(!fixture.shared.pending_preload_is_installed());
    assert!(fixture.shared.position_frames() > 0);
    for _ in 0..12 {
        fixture.render(&mut output);
        std::thread::sleep(Duration::from_millis(6));
    }
    if let Some(controls) = edit {
        fixture.reach(controls);
    }
    assert_eq!(
        fixture
            .shared
            .realtime_metrics
            .audio_underrun_count
            .load(Ordering::Acquire),
        0
    );
}

#[test]
fn rapid_paused_seeks_and_edits_keep_the_last_source_boundary() {
    let slow = PlaybackSpeed {
        speed: 0.5,
        ..PlaybackSpeed::default()
    };
    let fast = PlaybackSpeed {
        speed: 2.0,
        semitones: 7,
        preserve_pitch: true,
    };
    let mut fixture = Fixture::new(slow);
    fixture.shared.state.store(PlayerState::Paused);
    let mut output = [1.0; 128];
    for frame in [48_000, 192_000, 72_000, 144_000] {
        fixture.shared.request_seek_to_frame(frame);
        fixture.render(&mut output);
        fixture.shared.stretch.set(fast).unwrap();
        fixture.render(&mut output);
        fixture.shared.stretch.set(slow).unwrap();
        fixture.render(&mut output);
        assert_eq!(output, [0.0; 128]);
        assert_eq!(fixture.shared.position_frames(), frame);
    }
    fixture.shared.stretch.set(fast).unwrap();
    fixture.render(&mut output);
    std::thread::sleep(Duration::from_millis(150));
    fixture.shared.state.store(PlayerState::Playing);
    fixture.render(&mut output);
    assert!((144_032..=144_128).contains(&fixture.shared.position_frames()));
    fixture.reach(fast);
    assert!(!fixture.shared.stretch.failed());
}

#[test]
fn undersized_new_stream_reports_failure_and_can_return_to_direct_playback() {
    use crate::player::streaming::rt_view::{ProducerSnapshot, StreamingDecodeState};
    let mut fixture = Fixture::new(PlaybackSpeed::default());
    let rt = window(8192, 0.25);
    rt.publish_producer(ProducerSnapshot {
        retained_start_frame: 0,
        produced_end_frame: 8192,
        decode_state: StreamingDecodeState::Ready,
    });
    fixture
        .shared
        .streaming
        .streaming_active
        .store(true, Ordering::Release);
    fixture
        .shared
        .streaming
        .windowed_streaming_enabled
        .store(true, Ordering::Release);
    fixture.shared.publish_windowed_session_rt(Some(rt));
    fixture
        .shared
        .stretch
        .set(PlaybackSpeed {
            speed: 2.,
            ..PlaybackSpeed::default()
        })
        .unwrap();
    let mut output = [0.; 128];
    fixture.render(&mut output);
    std::thread::sleep(Duration::from_millis(100));
    fixture.render(&mut output);
    assert!(fixture.shared.stretch.failed());
    assert!(!fixture.scratch.source.stretch_active());
    assert_eq!(fixture.shared.stretch.rate(), 1.);
    assert!(output.iter().all(|sample| (*sample - 0.25).abs() < 1e-6));
    fixture
        .shared
        .stretch
        .set(PlaybackSpeed::default())
        .unwrap();
    fixture.render(&mut output);
    assert!(!fixture.shared.stretch.failed());
    assert!(!fixture.scratch.source.stretch_active());
    assert_eq!(fixture.shared.stretch.rate(), 1.);
    assert!(output.iter().all(|sample| (*sample - 0.25).abs() < 1e-6));
}
