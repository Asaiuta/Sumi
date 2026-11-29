use super::*;
use crate::processor::{AtomicDynamicLoudnessTelemetry, DspChain};

fn process_full_block(chain: &mut DspChain, buffer: &mut [f64], channels: usize) {
    let expected_frames = buffer.len() / channels;
    let progress = chain.process(buffer, channels).expect("chain process");
    assert_eq!(progress.consumed_frames(), expected_frames);
    assert_eq!(progress.produced_frames(), expected_frames);
}

#[test]
fn test_lockfree_dsp_context() {
    let eq_params = Arc::new(AtomicIirEqParams::new());
    let sat_params = Arc::new(AtomicSaturationParams::new());
    let cross_params = Arc::new(AtomicCrossfeedParams::new());
    let limiter_params = Arc::new(AtomicPeakLimiterParams::new());
    let vol_params = Arc::new(AtomicVolumeParams::new());
    let ns_params = Arc::new(AtomicNoiseShaperParams::new());
    let dl_params = Arc::new(AtomicDynamicLoudnessParams::new());
    let dl_telemetry = Arc::new(AtomicDynamicLoudnessTelemetry::new());

    let (_ctx, mut chain) = LockfreeDspContext::new(
        DspContextParameters {
            eq_params: Arc::clone(&eq_params),
            saturation_params: Arc::clone(&sat_params),
            crossfeed_params: Arc::clone(&cross_params),
            limiter_params: Arc::clone(&limiter_params),
            volume_params: Arc::clone(&vol_params),
            noise_shaper_params: Arc::clone(&ns_params),
            dynamic_loudness_params: Arc::clone(&dl_params),
            dynamic_loudness_telemetry: Arc::clone(&dl_telemetry),
        },
        2,
        44100,
    )
    .expect("dsp context");

    // Test that we can update params while processing
    eq_params.set_band_gain(0, 3.0);

    let mut buffer = vec![0.5; 100];
    // Process through owned chain (no Mutex!)
    process_full_block(&mut chain, &mut buffer, 2);
}

#[test]
fn dsp_chain_order_matches_core_canonical_callback_order() {
    // The realtime chain must follow audio-engine-core's canonical callback
    // stage order, except that NoiseShaper is applied separately after
    // resampling (at the output rate) rather than inside the source-rate
    // chain. Pinning to the core descriptor list makes any upstream
    // reordering a visible, deliberate change here instead of silent drift.
    let context = LockfreeDspContext::from_params(DspContextParameters::default());
    let (chain, _convolver_control) = context.build_dsp_chain(2, 48_000).expect("dsp chain");

    let mut expected: Vec<&'static str> = crate::processor::callback_stage_names()
        .into_iter()
        .filter(|name| *name != "NoiseShaper")
        .collect();

    // App-owned preamp is before EQ; core's remaining order is unchanged.
    expected.insert(1, "EqPreamp");
    assert_eq!(chain.processor_names(), expected);
}

#[test]
fn publishing_kernel_drains_parked_retired_convolvers() {
    let (ctx, _chain) =
        LockfreeDspContext::new(DspContextParameters::default(), 2, 48000).expect("dsp context");

    // Register an extra chain's convolver control, like the WASAPI output
    // path does, and drive its audio consumer by hand.
    let (mut extra_chain, extra_registration) =
        ctx.build_dsp_chain(2, 48000).expect("extra dsp chain");
    let extra_control = extra_registration.control();
    ctx.register_convolver_control(extra_registration, 48000);

    // Both the context's own chain and the extra chain are live, so both must
    // still be registered: registering a chain must never evict a live one.
    assert_eq!(
        ctx.registered_convolver_count(),
        2,
        "registering a second chain must not prune the live initial chain"
    );

    let mut buffer = vec![0.0f64; 512];

    // First kernel: the audio consumer adopts it on its next process call.
    ctx.set_external_ir_convolver(&[1.0, 0.0, 0.0, 0.0], 2)
        .expect("first kernel publish");
    process_full_block(&mut extra_chain, &mut buffer, 2);

    // Second kernel: adopting it retires the first one on the audio thread,
    // which must not free it there.
    ctx.set_external_ir_convolver(&[0.5, 0.0, 0.0, 0.0], 2)
        .expect("second kernel publish");
    process_full_block(&mut extra_chain, &mut buffer, 2);
    let retired = extra_control.status();
    assert!(
        retired.retired_kernels > 0,
        "adopting a newer kernel must retire the previous one"
    );

    // Publishing again must reclaim every parked retired kernel first, so
    // adoption never stalls on retirement backpressure.
    ctx.set_external_ir_convolver(&[0.25, 0.0, 0.0, 0.0], 2)
        .expect("third kernel publish");
    let drained = extra_control.status();
    assert_eq!(
        drained.pending_reclamations, 0,
        "retired kernels must be reclaimed before a new kernel is published"
    );
    assert!(
        drained.reclaimed_kernels >= retired.retired_kernels,
        "every retired kernel must be reclaimed off the audio thread"
    );
}

/// Blocks needed to drive the convolver's wet-activation ramp to steady state.
const CONVOLVER_RAMP_BLOCKS: usize = 8;

/// Regression: `DspChain::add` validates that a stage is 1:1 at the chain
/// rate but never pushes that rate into the stage. `ConvolverProcessor::new`
/// starts in core's internal 44_100 Hz default domain and passes audio
/// through whenever its kernel's rate does not match that field, so a chain
/// built at any other rate silently never convolved. `build_dsp_chain` must
/// publish the chain rate to its stages, as core's own
/// `OutputChainBuilder::build_callback_chain` does.

#[test]
fn built_chain_convolves_at_every_supported_sample_rate() {
    for rate in [44_100_u32, 48_000, 96_000] {
        let (ctx, mut chain) =
            LockfreeDspContext::new(DspContextParameters::default(), 2, rate).expect("dsp context");

        // A chain with no kernel is a passthrough, not silence, so the
        // no-kernel output is the only meaningful baseline to compare against.
        let mut baseline = vec![0.5f64; 512];
        for _ in 0..CONVOLVER_RAMP_BLOCKS {
            baseline.fill(0.5);
            process_full_block(&mut chain, &mut baseline, 2);
        }

        ctx.set_external_ir_convolver(&[0.25, 0.25], 2)
            .expect("kernel publish");

        let mut buffer = vec![0.5f64; 512];
        for _ in 0..CONVOLVER_RAMP_BLOCKS {
            buffer.fill(0.5);
            process_full_block(&mut chain, &mut buffer, 2);
        }

        assert!(
            buffer[0].abs() < baseline[0].abs() - 1e-6,
            "a chain built at {rate} Hz never applied its kernel: {} vs \
             no-kernel passthrough {}",
            buffer[0],
            baseline[0]
        );
    }
}

/// Regression: `ConvolverControl::is_quiescent()` is core's teardown check
/// for a *stopped* publisher set, and it is also true for a live chain that
/// is merely idle (no IR loaded yet). Pruning the registry on it dropped the
/// initial — and still playing — chain as soon as a second chain registered,
/// after which a later IR load published into nothing and convolution went
/// silently inaudible. Registration liveness must follow the owning chain's
/// actual lifetime instead.

#[test]
fn registering_another_chain_keeps_idle_live_chain_convolving() {
    let (ctx, mut initial_chain) =
        LockfreeDspContext::new(DspContextParameters::default(), 2, 48_000).expect("dsp context");

    // The initial chain is alive and installed in the callback, but has no
    // kernel yet, so its control is idle and `is_quiescent()` reports true.
    assert_eq!(ctx.registered_convolver_count(), 1);

    // A track load rebuilds the chain (`rebuild_pending_dsp_chain`), which
    // registers a second control while the first chain is still playing.
    let (_second_chain, second_registration) =
        ctx.build_dsp_chain(2, 48_000).expect("second dsp chain");
    ctx.register_convolver_control(second_registration, 48_000);

    assert_eq!(
        ctx.registered_convolver_count(),
        2,
        "the live initial chain must not be pruned as if its consumer were gone"
    );

    // An IR loaded afterwards must still reach the initial, still-playing
    // chain. Observe the kernel's actual effect rather than mere
    // non-silence: a chain with no kernel passes audio through unchanged
    // (`process_fixed_1_to_1` with no transform), so a non-silence assertion
    // alone would also hold for a chain the kernel never reached. A 0.25
    // single-frame impulse attenuates instead, which passthrough cannot fake.
    let mut baseline = vec![0.5f64; 512];
    for _ in 0..CONVOLVER_RAMP_BLOCKS {
        baseline.fill(0.5);
        process_full_block(&mut initial_chain, &mut baseline, 2);
    }

    ctx.set_external_ir_convolver(&[0.25, 0.25], 2)
        .expect("kernel publish");

    let mut buffer = vec![0.5f64; 512];
    // The convolver activates over a short wet ramp, so drive several blocks
    // before observing steady-state output.
    for _ in 0..CONVOLVER_RAMP_BLOCKS {
        buffer.fill(0.5);
        process_full_block(&mut initial_chain, &mut buffer, 2);
    }

    assert!(
        buffer.iter().any(|sample| sample.abs() > 1e-9),
        "the initial chain must still produce audio after a later chain registered"
    );
    // The kernel must have actually been adopted by this chain's consumer.
    assert!(
        (buffer[0] - baseline[0]).abs() > 1e-6,
        "the published kernel never reached the initial chain: output is \
         identical to the no-kernel passthrough ({} vs {})",
        buffer[0],
        baseline[0]
    );
    assert!(
        buffer[0].abs() < baseline[0].abs(),
        "a 0.25 impulse must attenuate the initial chain's output ({} vs {})",
        buffer[0],
        baseline[0]
    );
}

/// A chain that is genuinely dropped must not leak its registration forever;
/// the next registration prunes it and reclaims whatever it parked.

#[test]
fn dropping_a_chain_releases_its_convolver_registration() {
    let (ctx, initial_chain) =
        LockfreeDspContext::new(DspContextParameters::default(), 2, 48_000).expect("dsp context");

    // The audio thread retires a chain by handing it to the control thread
    // (`RetiredAudioResource::Chain`), which frees it here.
    drop(initial_chain);

    let (_replacement_chain, replacement_registration) = ctx
        .build_dsp_chain(2, 48_000)
        .expect("replacement dsp chain");
    ctx.register_convolver_control(replacement_registration, 48_000);

    assert_eq!(
        ctx.registered_convolver_count(),
        1,
        "a dropped chain's registration must be pruned, not retained forever"
    );
}
