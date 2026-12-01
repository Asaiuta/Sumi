use super::*;
use crate::player::callback::tests::*;
use crate::player::callback::{audio_callback_lockfree, CallbackScratch};
use crate::player::callback::{
    AUDIO_PROCESS_BUFFER_FRAMES, AUDIO_RESAMPLE_BUFFER_FRAMES, MIN_RESAMPLE_SOURCE_FRAMES,
};
use crate::player::{DspContextParameters, LockfreeDspContext};
use crate::processor::*;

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
        scratch.output.resample_leftover.capacity(),
        AUDIO_RESAMPLE_BUFFER_FRAMES * 2
    );
    assert_eq!(
        scratch.output.final_output.capacity(),
        AUDIO_RESAMPLE_BUFFER_FRAMES * 2
    );
    assert_eq!(scratch.output.resample_leftover_pos, 0);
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
    let (tx, _rx) = crossbeam::channel::bounded(16);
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
            spectrum_tx: &tx,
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
    assert!(scratch.output.resample_leftover_pos <= scratch.output.resample_leftover.len());

    let leftover_len = scratch.output.resample_leftover.len();
    let mut next_out = vec![0.0f32; 256 * channels];
    audio_callback_lockfree(
        &mut next_out,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: None,
            loudness_state: &loudness,
            spectrum_tx: &tx,
            channels,
            resampler: &mut resampler,
            scratch: &mut scratch,
        },
    );

    if leftover_len > 0 {
        assert!(scratch.output.resample_leftover_pos <= scratch.output.resample_leftover.len());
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
    let (tx, _rx) = crossbeam::channel::bounded(16);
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
            spectrum_tx: &tx,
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
    assert!(scratch.output.resample_leftover.len() < scratch.output.resample_leftover.capacity());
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
    let (tx, _rx) = crossbeam::channel::bounded(16);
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
    let initial_capacity = scratch.output.resample_leftover.capacity();

    // Tiny output buffer => maximum burst per producing callback. Run enough
    // callbacks to cover more than one full produce + drain cycle.
    let mut out = vec![0.0f32; 32 * channels];
    let mut peak_leftover = 0;
    for _ in 0..512 {
        audio_callback_lockfree(
            &mut out,
            crate::player::CallbackContext {
                shared: &shared,
                dsp_chain: &mut chain,
                final_noise_shaper: None,
                loudness_state: &loudness,
                spectrum_tx: &tx,
                channels,
                resampler: &mut resampler,
                scratch: &mut scratch,
            },
        );
        peak_leftover = peak_leftover.max(scratch.output.resample_leftover.len());
        assert!(
            scratch.output.resample_leftover.len() <= scratch.output.resample_leftover.capacity(),
            "leftover exceeded capacity: {} > {}",
            scratch.output.resample_leftover.len(),
            scratch.output.resample_leftover.capacity()
        );
        assert_eq!(
            scratch.output.resample_leftover.capacity(),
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
    let (tx, _rx) = crossbeam::channel::bounded(16);
    let mut out = vec![0.0f32; 4];
    let mut scratch = CallbackScratch::new(2);

    audio_callback_lockfree(
        &mut out,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: None,
            loudness_state: &loudness,
            spectrum_tx: &tx,
            channels: 2,
            resampler: &mut None,
            scratch: &mut scratch,
        },
    );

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
    let (tx, _rx) = crossbeam::channel::bounded(16);
    let mut out = vec![0.0f32; 4];
    let mut scratch = CallbackScratch::new(2);

    audio_callback_lockfree(
        &mut out,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: Some(&mut final_noise_shaper),
            loudness_state: &loudness,
            spectrum_tx: &tx,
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
    let (tx, _rx) = crossbeam::channel::bounded(16);
    let mut out = vec![0.0f32; 4];
    let mut scratch = CallbackScratch::new(2);

    audio_callback_lockfree(
        &mut out,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: Some(&mut final_noise_shaper),
            loudness_state: &loudness,
            spectrum_tx: &tx,
            channels: 2,
            resampler: &mut resampler,
            scratch: &mut scratch,
        },
    );

    assert_eq!(out, vec![0.1, 0.2, 0.3, 0.4]);
    assert_eq!(scratch.output.final_output.len(), 0);
}

#[test]
fn test_dsp_rebuild_swaps_prebuilt_chain() {
    let shared = SharedState::new();
    let dsp_context = LockfreeDspContext::from_params(DspContextParameters::default());
    let (initial, _initial_control) = dsp_context
        .build_dsp_chain(2, 44100)
        .expect("initial dsp chain");
    let (rebuilt, _rebuilt_control) = dsp_context
        .build_dsp_chain(1, 48000)
        .expect("rebuilt dsp chain");
    shared
        .dsp
        .pending_dsp_chain
        .push(rebuilt)
        .unwrap_or_else(|_| panic!("pending DSP chain slot should be empty"));
    shared.dsp.dsp_needs_rebuild.store(true, Ordering::Relaxed);

    let loudness = Arc::new(AtomicLoudnessState::default());
    let (tx, _rx) = crossbeam::channel::bounded(16);
    let mut out = vec![0.0f32; 8];
    let mut chain = initial;
    let mut scratch = CallbackScratch::new(1);
    let mut final_noise_shaper =
        FinalNoiseShaper::new(1, 44100, Arc::new(AtomicNoiseShaperParams::new()))
            .expect("final noise shaper");

    audio_callback_lockfree(
        &mut out,
        crate::player::CallbackContext {
            shared: &shared,
            dsp_chain: &mut chain,
            final_noise_shaper: Some(&mut final_noise_shaper),
            loudness_state: &loudness,
            spectrum_tx: &tx,
            channels: 1,
            resampler: &mut None,
            scratch: &mut scratch,
        },
    );

    assert_eq!(chain.len(), 8);
    assert!(!shared.dsp.dsp_needs_rebuild.load(Ordering::Relaxed));
    assert!(shared.dsp.pending_dsp_chain.is_empty());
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
    let (tx, _rx) = crossbeam::channel::bounded(16);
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
            spectrum_tx: &tx,
            channels: TEST_CHANNELS,
            resampler: &mut resampler,
            scratch,
        },
    );

    (
        scratch.source.process_buffer.capacity(),
        scratch.output.resample_leftover.capacity(),
        scratch.output.final_output.capacity(),
    )
}

fn assert_capacity_stable_after_warmup(use_resampler: bool, use_shaper: bool) {
    let mut scratch = CallbackScratch::new(TEST_CHANNELS);
    let warmed = run_capacity_probe(&mut scratch, use_resampler, use_shaper);
    let steady = run_capacity_probe(&mut scratch, use_resampler, use_shaper);

    assert_eq!(steady, warmed);
}
