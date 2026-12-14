use super::*;
use crate::player::callback::tests::*;
use crate::player::callback::{
    AUDIO_PROCESS_BUFFER_FRAMES, AUDIO_RESAMPLE_BUFFER_FRAMES, MIN_RESAMPLE_SOURCE_FRAMES,
};
use crate::player::callback::{CallbackScratch, audio_callback_lockfree};
use crate::player::state::PlayerState;
use crate::processor::*;
use std::sync::atomic::Ordering;

#[test]
fn callback_scratch_preallocates_hot_path_buffers() {
    let scratch = CallbackScratch::new(2);

    assert_eq!(
        scratch.source.process_buffer.len(),
        AUDIO_PROCESS_BUFFER_FRAMES * 2
    );
    assert_eq!(
        scratch.source.process_buffer.capacity(),
        AUDIO_PROCESS_BUFFER_FRAMES * 2
    );
    assert_eq!(
        scratch.output.resample_buffer.capacity(),
        AUDIO_RESAMPLE_BUFFER_FRAMES * 2
    );
    assert_eq!(
        scratch.output.final_output.capacity(),
        AUDIO_RESAMPLE_BUFFER_FRAMES * 2
    );
    assert!(scratch.output.resample_leftover.is_empty());
}

#[test]
fn callback_scratch_allocates_only_requested_output_buffers() {
    let direct = CallbackScratch::with_output_buffers(2, false, false);
    assert!(!direct.output.has_resample_buffer());
    assert!(!direct.output.has_final_buffer());
    assert_eq!(direct.output.resample_buffer.capacity(), 0);
    assert_eq!(direct.output.final_output.capacity(), 0);

    let resampling = CallbackScratch::with_output_buffers(2, true, false);
    assert!(resampling.output.has_resample_buffer());
    assert!(!resampling.output.has_final_buffer());
    assert_eq!(
        resampling.output.resample_buffer.capacity(),
        AUDIO_RESAMPLE_BUFFER_FRAMES * 2
    );
    assert_eq!(resampling.output.final_output.capacity(), 0);

    let shaping = CallbackScratch::with_output_buffers(2, false, true);
    assert!(!shaping.output.has_resample_buffer());
    assert!(shaping.output.has_final_buffer());
    assert_eq!(shaping.output.resample_buffer.capacity(), 0);
    assert_eq!(
        shaping.output.final_output.capacity(),
        AUDIO_RESAMPLE_BUFFER_FRAMES * 2
    );
}

#[test]
fn unconfigured_resampler_path_does_not_access_or_allocate_its_buffer() {
    let channels = 2;
    let mut output = OutputState::new(channels, false, false);
    let mut resampler = StreamingResampler::new(channels, 44_100, 48_000).unwrap();
    let input = [0.25; 512];

    assert_no_alloc::assert_no_alloc(|| {
        assert!(!output.resample(
            &mut resampler,
            &input,
            channels,
            SourceSpan {
                start: 0.0,
                end: 256.0,
                controls: crate::player::PlaybackSpeed::default(),
                rate: 1.0,
                seek: 0,
            },
        ));
    });

    assert_eq!(output.resample_buffer.capacity(), 0);
    assert!(output.resample_leftover.is_empty());
}

#[test]
fn callback_direct_path_reuses_scratch_capacity_after_warmup() {
    assert_capacity_stable_after_warmup(false, false);
}

#[test]
fn callback_shaper_only_path_reuses_scratch_capacity_after_warmup() {
    assert_capacity_stable_after_warmup(false, true);
}

#[test]
fn callback_resampler_only_path_reuses_scratch_capacity_after_warmup() {
    assert_capacity_stable_after_warmup(true, false);
}

#[test]
fn callback_full_output_path_reuses_scratch_capacity_after_warmup() {
    assert_capacity_stable_after_warmup(true, true);
}

#[test]
fn callback_downsample_resampler_buffers_startup_output_without_panic() {
    let channels = 2;
    let frames = 4096;
    let shared = SharedState::new();
    let samples = (0..frames * channels)
        .map(|sample| (sample as f64 % 97.0) / 97.0 - 0.5)
        .collect::<Vec<_>>();
    install_test_stream(&shared, &samples, channels, 96_000);

    let mut chain = DspChain::new(96_000).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    loudness.set_enabled(false);

    let mut resampler = Some(StreamingResampler::new(channels, 96_000, 48_000).unwrap());
    let mut scratch = CallbackScratch::new(channels);
    let mut out = vec![0.0f32; 2112 * channels];

    audio_callback_lockfree(
        &mut out,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: None,
            loudness_state: &loudness,
            channels,
            resampler: &mut resampler,
            scratch: &mut scratch,
        },
    );

    assert!(
        shared
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Relaxed)
            > 0
    );
    assert!(scratch.output.resample_leftover.end <= scratch.output.resample_buffer.len());

    let leftover_len = scratch.output.resample_leftover.len();
    let mut next_out = vec![0.0f32; 256 * channels];
    audio_callback_lockfree(
        &mut next_out,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: None,
            loudness_state: &loudness,
            channels,
            resampler: &mut resampler,
            scratch: &mut scratch,
        },
    );

    if leftover_len > 0 {
        assert!(scratch.output.resample_leftover.end <= scratch.output.resample_buffer.len());
    }
}

#[test]
fn callback_upsample_resampler_reads_demand_sized_source_chunk() {
    let channels = 2;
    let frames = 8192;
    let shared = SharedState::new();
    let samples = (0..frames * channels)
        .map(|sample| (sample as f64 % 113.0) / 113.0 - 0.5)
        .collect::<Vec<_>>();
    install_test_stream(&shared, &samples, channels, 44_100);

    let mut chain = DspChain::new(44_100).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    loudness.set_enabled(false);

    let mut resampler = Some(StreamingResampler::new(channels, 44_100, 384_000).unwrap());
    let mut scratch = CallbackScratch::new(channels);
    let mut out = vec![0.0f32; 512 * channels];

    audio_callback_lockfree(
        &mut out,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: None,
            loudness_state: &loudness,
            channels,
            resampler: &mut resampler,
            scratch: &mut scratch,
        },
    );

    let position = shared
        .playback_clock
        .callback
        .position_frames
        .load(Ordering::Relaxed) as usize;
    assert!(position >= MIN_RESAMPLE_SOURCE_FRAMES);
    assert!(
        position < 4096,
        "demand-sized resampling should avoid the old fixed 4096-frame chunk"
    );
    assert!(scratch.output.resample_leftover.len() < scratch.output.resample_buffer.capacity());
}

#[test]
fn callback_dynamic_leftover_reserve_absorbs_resampler_burst_without_realloc() {
    // Worst *supported* upsample ratio: 8 kHz source -> 384 kHz target (48x).
    // A tiny output buffer pins each source read at MIN_RESAMPLE_SOURCE_FRAMES.
    // Per-call resampler output is bounded by the core's exact rational
    // ceiling plus backend burst allowance, so the per-call burst can no
    // longer exceed max_output_samples_for_input(AUDIO_PROCESS_BUFFER_FRAMES).
    // The leftover reserve, sized from that same bound at attach time, must
    // absorb every call without reallocating, and the per-call cap must hold.
    let channels = 2;
    let frames = 8192;
    let shared = SharedState::new();
    let samples = (0..frames * channels)
        .map(|sample| (sample as f64 % 113.0) / 113.0 - 0.5)
        .collect::<Vec<_>>();
    install_test_stream(&shared, &samples, channels, 8_000);

    let mut chain = DspChain::new(8_000).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    loudness.set_enabled(false);

    let mut resampler = Some(StreamingResampler::new(channels, 8_000, 384_000).unwrap());
    let per_call_cap = resample_stream::max_output_samples_for_input(
        resampler.as_ref().unwrap(),
        AUDIO_PROCESS_BUFFER_FRAMES,
        channels,
    )
    .expect("per-call resampler output capacity");
    let mut scratch = CallbackScratch::new(channels);
    // Mirror the production attach path (output_stream.rs): size the leftover
    // reserve to the resampler's per-call output bound.
    scratch.reserve_resample_leftover(per_call_cap);
    let initial_capacity = scratch.output.resample_buffer.capacity();

    // Tiny output buffer => maximum burst per producing callback. Run enough
    // callbacks to cover more than one full produce + drain cycle.
    let mut out = vec![0.0f32; 32 * channels];
    let mut peak_leftover = 0;
    for _ in 0..512 {
        assert_no_alloc::assert_no_alloc(|| {
            audio_callback_lockfree(
                &mut out,
                crate::player::CallbackContext {
                    shared: &shared,
                    dsp_chain: &mut chain,
                    final_noise_shaper: None,
                    loudness_state: &loudness,
                    channels,
                    resampler: &mut resampler,
                    scratch: &mut scratch,
                },
            );
        });
        peak_leftover = peak_leftover.max(scratch.output.resample_leftover.len());
        assert!(
            scratch.output.resample_leftover.len() <= scratch.output.resample_buffer.capacity(),
            "leftover exceeded capacity: {} > {}",
            scratch.output.resample_leftover.len(),
            scratch.output.resample_buffer.capacity()
        );
        assert_eq!(
            scratch.output.resample_buffer.capacity(),
            initial_capacity,
            "resample_leftover reallocated in the audio callback"
        );
    }

    // The per-call output cap must hold: the core's exact rational bound
    // sizes each callback's leftover, so it never exceeds the attach-time
    // reserve.
    assert!(
        peak_leftover <= per_call_cap,
        "per-call resampler output cap violated: peak {} > rational bound {}",
        peak_leftover,
        per_call_cap
    );
}

#[test]
fn direct_output_path_skips_final_buffer_when_no_resampler_or_shaper() {
    let shared = SharedState::new();
    install_test_stream(&shared, &[0.25, -0.5, 0.75, -1.0], 2, 44_100);

    let mut chain = DspChain::new(44_100).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    loudness.set_enabled(false);

    let mut out = vec![0.0f32; 4];
    let mut scratch = CallbackScratch::with_output_buffers(2, false, false);

    assert_no_alloc::assert_no_alloc(|| {
        audio_callback_lockfree(
            &mut out,
            crate::player::CallbackContext {
                shared: &shared,
                dsp_chain: &mut chain,
                final_noise_shaper: None,
                loudness_state: &loudness,
                channels: 2,
                resampler: &mut None,
                scratch: &mut scratch,
            },
        );
    });

    assert_eq!(out, vec![0.25, -0.5, 0.75, -1.0]);
    assert_eq!(scratch.output.final_output.len(), 0);
}

#[test]
fn disabled_final_shaper_uses_direct_output_path() {
    let shared = SharedState::new();
    install_test_stream(&shared, &[0.1, 0.2, 0.3, 0.4], 2, 44_100);

    let mut chain = DspChain::new(44_100).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    loudness.set_enabled(false);
    let noise_shaper_params = Arc::new(AtomicNoiseShaperParams::new());
    noise_shaper_params.set_enabled(false);
    let mut final_noise_shaper = FinalNoiseShaper::new(2, 44_100, Arc::clone(&noise_shaper_params))
        .expect("final noise shaper");

    let mut out = vec![0.0f32; 4];
    let mut scratch = CallbackScratch::new(2);

    audio_callback_lockfree(
        &mut out,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: Some(&mut final_noise_shaper),
            loudness_state: &loudness,
            channels: 2,
            resampler: &mut None,
            scratch: &mut scratch,
        },
    );

    assert_eq!(out, vec![0.1, 0.2, 0.3, 0.4]);
    assert_eq!(scratch.output.final_output.len(), 0);
}

#[test]
fn disabled_final_shaper_with_resampler_skips_final_buffer() {
    let shared = SharedState::new();
    install_test_stream(&shared, &[0.1, 0.2, 0.3, 0.4], 2, 44_100);

    let mut chain = DspChain::new(44_100).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    loudness.set_enabled(false);
    let noise_shaper_params = Arc::new(AtomicNoiseShaperParams::new());
    noise_shaper_params.set_enabled(false);
    let mut final_noise_shaper = FinalNoiseShaper::new(2, 44_100, Arc::clone(&noise_shaper_params))
        .expect("final noise shaper");
    let mut resampler = Some(StreamingResampler::new(2, 44_100, 44_100).unwrap());

    let mut out = vec![0.0f32; 4];
    let mut scratch = CallbackScratch::new(2);

    audio_callback_lockfree(
        &mut out,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: Some(&mut final_noise_shaper),
            loudness_state: &loudness,
            channels: 2,
            resampler: &mut resampler,
            scratch: &mut scratch,
        },
    );

    assert_eq!(out, vec![0.1, 0.2, 0.3, 0.4]);
    assert_eq!(scratch.output.final_output.len(), 0);
}

fn run_capacity_probe(
    scratch: &mut CallbackScratch,
    use_resampler: bool,
    use_shaper: bool,
) -> (usize, usize, usize) {
    let shared = prepare_playing_shared(TEST_FRAMES, TEST_CHANNELS);
    let mut chain = DspChain::new(TEST_SAMPLE_RATE).expect("dsp chain");
    let loudness = Arc::new(AtomicLoudnessState::default());
    loudness.set_enabled(false);

    let mut out = vec![0.0f32; 256 * TEST_CHANNELS];
    let mut resampler = use_resampler
        .then(|| StreamingResampler::new(TEST_CHANNELS, TEST_SAMPLE_RATE, 48_000).unwrap());
    let noise_shaper_params = Arc::new(AtomicNoiseShaperParams::new());
    noise_shaper_params.set_enabled(use_shaper);
    let mut final_noise_shaper = FinalNoiseShaper::new(
        TEST_CHANNELS,
        if use_resampler {
            48_000
        } else {
            TEST_SAMPLE_RATE
        },
        Arc::clone(&noise_shaper_params),
    )
    .expect("final noise shaper");

    audio_callback_lockfree(
        &mut out,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: Some(&mut final_noise_shaper),
            loudness_state: &loudness,
            channels: TEST_CHANNELS,
            resampler: &mut resampler,
            scratch,
        },
    );

    (
        scratch.source.process_buffer.capacity(),
        scratch.output.resample_buffer.capacity(),
        scratch.output.final_output.capacity(),
    )
}

fn assert_capacity_stable_after_warmup(use_resampler: bool, use_shaper: bool) {
    let mut scratch =
        CallbackScratch::with_output_buffers(TEST_CHANNELS, use_resampler, use_shaper);
    let warmed = run_capacity_probe(&mut scratch, use_resampler, use_shaper);
    let steady = run_capacity_probe(&mut scratch, use_resampler, use_shaper);

    assert_eq!(steady, warmed);
}

struct FadeCallbackProbe {
    shared: SharedState,
    chain: DspChain,
    loudness: Arc<AtomicLoudnessState>,

    resampler: Option<StreamingResampler>,
    scratch: CallbackScratch,
}

impl FadeCallbackProbe {
    fn new(source_rate: u32, output_rate: u32) -> Self {
        let shared = SharedState::new();
        install_test_stream(
            &shared,
            &vec![0.5; source_rate as usize * 4 * 2],
            2,
            source_rate,
        );
        shared
            .output_runtime
            .active_stream_output_sample_rate
            .store(u64::from(output_rate), Ordering::Release);
        let loudness = Arc::new(AtomicLoudnessState::default());
        loudness.set_enabled(false);

        Self {
            shared,
            chain: DspChain::new(source_rate).unwrap(),
            loudness,

            resampler: (source_rate != output_rate)
                .then(|| StreamingResampler::new(2, source_rate, output_rate).unwrap()),
            scratch: CallbackScratch::with_output_buffers(2, source_rate != output_rate, true),
        }
    }

    fn render(&mut self, frames: usize) -> Vec<f32> {
        self.render_with_shaper(frames, None)
    }

    fn render_with_shaper(
        &mut self,
        frames: usize,
        shaper: Option<&mut FinalNoiseShaper>,
    ) -> Vec<f32> {
        let mut output = vec![0.0; frames * 2];
        audio_callback_lockfree(
            &mut output,
            crate::player::CallbackContext {
                shared: &self.shared,
                dsp_chain: &mut self.chain,
                final_noise_shaper: shaper,
                loudness_state: &self.loudness,
                channels: 2,
                resampler: &mut self.resampler,
                scratch: &mut self.scratch,
            },
        );
        output
    }
}

#[test]
fn fade_callback_uses_decoded_end_when_metadata_duration_is_wrong_or_missing() {
    let rate = 48_000;
    let fade_ms = 250;
    let fade_frames = (rate * fade_ms / 1000) as usize;
    let actual_end = rate as usize * 4;
    for metadata_end in [0, actual_end / 2, actual_end, actual_end * 2] {
        let mut probe = FadeCallbackProbe::new(rate, rate);
        probe.shared.fade.configure(true, fade_ms);
        probe
            .shared
            .total_frames
            .store(metadata_end as u64, Ordering::Release);

        let mut position = 0;
        while position < actual_end {
            let frames = (actual_end - position).min(509);
            let output = probe.render(frames);
            for (index, frame) in output.as_chunks::<2>().0.iter().enumerate() {
                let source_frame = position + index;
                let gain = source_frame.min(actual_end - source_frame).min(fade_frames) as f32
                    / fade_frames as f32;
                assert!(
                    (frame[0] - 0.5 * gain).abs() < 1e-6 && frame[0] == frame[1],
                    "metadata end {metadata_end}, source frame {source_frame}: {frame:?}"
                );
            }
            position += frames;
        }
        assert_eq!(probe.render(1), [0.0; 2]);
        assert_eq!(probe.shared.state.load(), PlayerState::Stopped);
    }
}

#[test]
fn fade_callback_mature_constant_matrix_and_exact_ack_boundary() {
    for source_rate in [44_100, 48_000] {
        for resample in [false, true] {
            let output_rate = if resample {
                if source_rate == 44_100 {
                    48_000
                } else {
                    44_100
                }
            } else {
                source_rate
            };
            for ms in [50, 250, 500] {
                let mut probe = FadeCallbackProbe::new(source_rate, output_rate);
                probe.render(4096);
                probe.shared.fade.configure(true, ms);
                probe.shared.fade.request_fade_out().unwrap();
                let n = (u64::from(ms) * u64::from(output_rate)).div_ceil(1000) as usize;
                let mut delivered = 0;
                while delivered < n - 1 {
                    let frames = (n - 1 - delivered).min(511);
                    let output = probe.render(frames);
                    for (index, frame) in output.as_chunks::<2>().0.iter().enumerate() {
                        let expected = 0.5 * (n - delivered - index - 1) as f32 / n as f32;
                        assert!(
                            (frame[0] - expected).abs() < 3e-4,
                            "{source_rate}/{output_rate}/{ms}: {frame:?} vs {expected}"
                        );
                    }
                    delivered += frames;
                    assert!(probe.shared.fade.has_pending_fade_out());
                }
                assert!(probe.render(1).iter().all(|sample| *sample == 0.0));
                assert!(!probe.shared.fade.has_pending_fade_out());
                for frames in [1, 257, 512, 513] {
                    assert!(probe.render(frames).iter().all(|sample| *sample == 0.0));
                }
                probe.shared.state.store(PlayerState::Paused);
                crate::player::command_handlers::mark_playback_started(&probe.shared);
                let resumed = probe.render(257);
                assert_eq!(resumed[0], 0.0);
                assert!(resumed[512] > resumed[2]);
            }
        }
    }
}

#[test]
fn fade_callback_resume_covers_inner_leftover_and_seek_reset_preserves_hold() {
    let mut probe = FadeCallbackProbe::new(44_100, 48_000);
    probe.render(4096);
    probe.shared.fade.configure(true, 50);
    probe.scratch.output.resample_buffer[..73 * 2].fill(0.5);
    probe.scratch.output.resample_leftover = 0..73 * 2;
    let source_position = probe.shared.position_frames();
    probe.shared.state.store(PlayerState::Paused);
    crate::player::command_handlers::mark_playback_started(&probe.shared);
    let cached = probe.render(73);
    assert_eq!(probe.shared.position_frames(), source_position);
    for (index, frame) in cached.as_chunks::<2>().0.iter().enumerate() {
        assert!((frame[0] - 0.5 * index as f32 / 2400.0).abs() < 1e-6);
    }
    let following = probe.render(1);
    assert!((following[0] - 0.5 * 73.0 / 2400.0).abs() < 3e-4);
    probe.shared.fade.request_fade_out().unwrap();
    probe.render(2400);
    probe.shared.request_seek_to_frame(1000);
    assert!(probe.render(513).iter().all(|sample| *sample == 0.0));
    probe
        .shared
        .loading
        .load_generation
        .fetch_add(1, Ordering::AcqRel);
    install_test_stream(&probe.shared, &vec![0.5; 8192 * 2], 2, 44_100);
    probe.shared.reset_render_clock(0);
    let new_track = probe.render(1024);
    assert!(new_track.iter().any(|sample| *sample > 0.0));
}

#[test]
fn fade_callback_cold_default_limiter_matches_pre_dsp_source_envelope() {
    use crate::player::dsp::{DspContextParameters, LockfreeDspContext};
    let mut probe = FadeCallbackProbe::new(48_000, 48_000);
    let context = LockfreeDspContext::from_params(DspContextParameters::default());
    let (chain, registration) = context.build_dsp_chain(2, 48_000).unwrap();
    context.register_convolver_control(registration, 48_000);
    probe.chain = chain;
    probe.shared.fade.configure(true, 50);
    let actual = probe.render(2048);
    let reference_context = LockfreeDspContext::from_params(DspContextParameters::default());
    let (mut reference_chain, registration) = reference_context.build_dsp_chain(2, 48_000).unwrap();
    reference_context.register_convolver_control(registration, 48_000);
    let mut expected = (0..2048)
        .flat_map(|frame| [0.5 * frame as f64 / 2400.0; 2])
        .collect::<Vec<_>>();
    let _ = reference_chain.process(&mut expected, 2).unwrap();
    for (sample, expected) in actual.iter().zip(&expected) {
        assert!((f64::from(*sample) - expected).abs() < 1e-6);
    }
    let first = actual
        .iter()
        .position(|sample| sample.abs() > 1e-8)
        .expect("limiter must deliver audio");
    assert!(first > 0);
    assert!(
        actual[first].abs() < 0.01,
        "cold limiter output must retain the source ramp"
    );
}

#[test]
fn fade_callback_preserves_shaper_grid_and_exact_transport_silence() {
    let mut probe = FadeCallbackProbe::new(48_000, 48_000);
    let params = Arc::new(AtomicNoiseShaperParams::new());
    params.set_enabled(true);
    params.set_bits(16);
    params.set_curve(NoiseShaperCurve::TpdfOnly);
    let mut shaper = FinalNoiseShaper::new(2, 48_000, params).unwrap();
    probe.render_with_shaper(4096, Some(&mut shaper));
    probe.shared.fade.configure(true, 50);
    probe.shared.fade.request_fade_out().unwrap();
    let output = probe.render_with_shaper(2513, Some(&mut shaper));
    for sample in &output[..2399 * 2] {
        assert_eq!(
            (*sample * 32768.0).fract(),
            0.0,
            "transport must precede quantization"
        );
    }
    assert!(output[2399 * 2..].iter().all(|sample| *sample == 0.0));
    assert!(
        probe
            .render_with_shaper(513, Some(&mut shaper))
            .iter()
            .all(|sample| *sample == 0.0)
    );
    probe.shared.state.store(PlayerState::Paused);
    crate::player::command_handlers::mark_playback_started(&probe.shared);
    let resumed = probe.render_with_shaper(257, Some(&mut shaper));
    assert_eq!(&resumed[..2], &[0.0, 0.0]);
    for sample in resumed {
        assert_eq!((sample * 32768.0).fract(), 0.0);
    }
}

#[test]
fn resampler_reuses_initialized_storage_without_emitting_stale_samples() {
    let channels = 2;
    let mut output = OutputState::new(channels, true, false);
    output.resample_buffer.fill(f64::NAN);
    let mut rs = StreamingResampler::new(channels, 44_100, 48_000).unwrap();
    let input = [0.25; 4096 * 2];
    assert_no_alloc::assert_no_alloc(|| {
        assert!(output.resample(
            &mut rs,
            &input,
            channels,
            SourceSpan {
                start: 0.0,
                end: 4096.0,
                controls: crate::player::PlaybackSpeed::default(),
                rate: 1.0,
                seek: 0,
            },
        ));
    });
    let valid = output.resample_leftover.clone();
    assert!(!valid.is_empty());
    assert!(
        output.resample_buffer[valid.clone()]
            .iter()
            .all(|value| value.is_finite())
    );
    assert!(
        output.resample_buffer[valid.end..]
            .iter()
            .all(|value| value.is_nan())
    );
}
