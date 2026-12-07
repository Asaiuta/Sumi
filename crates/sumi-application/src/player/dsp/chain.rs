//! Off-thread construction of source-rate DSP chains.
use super::eq_handoff::{EqGate, GatedEqPreamp};
use super::{ConvolverChainRegistration, LockfreeDspContext, TrackedConvolverProcessor};
use crate::processor::{
    ConvolverControl, ConvolverProcessor, CrossfeedProcessor, DspChain, DynamicLoudnessProcessor,
    IirEqProcessor, PeakLimiterProcessor, SaturationProcessor, VolumeProcessor,
};
use std::sync::{Arc, atomic::AtomicBool};

impl LockfreeDspContext {
    /// Build a DSP chain plus the convolver registration that owns its kernel
    /// hand-off. The caller must register it with
    /// [`Self::register_convolver_control`] so published kernels reach this chain
    /// and its retired kernels are reclaimed off the audio thread.
    pub fn build_dsp_chain(
        &self,
        channels: usize,
        sample_rate: u32,
    ) -> Result<(DspChain, ConvolverChainRegistration), String> {
        // Stage order follows audio-engine-core's canonical output chain
        // (`canonical_output_stage_descriptors`): Volume → EQ → Saturation →
        // Crossfeed → Convolver → DynamicLoudness → PeakLimiter. NoiseShaper is
        // intentionally NOT added here: the realtime path applies it separately
        // after resampling (at the output rate) via `final_noise_shaper`, so it
        // must not also live inside the source-rate DSP chain.
        let sample_rate_f64 = sample_rate as f64;
        let convolver_control = ConvolverControl::new(self.convolver_is_enabled());
        let eq_gate = Arc::new(EqGate::new());
        let eq_kind = Arc::new(crate::processor::AtomicEqKind::new());
        let mut chain = DspChain::with_capacity(8, sample_rate)
            .map_err(|error| format!("Failed to create DSP chain: {error}"))?;
        chain
            .add(VolumeProcessor::new(Arc::clone(&self.volume_params)))
            .map_err(|error| format!("Failed to add volume stage: {error}"))?;
        chain
            .add(GatedEqPreamp::new(
                Arc::clone(&self.eq_preamp_params),
                channels,
                Arc::clone(&eq_gate),
                Arc::clone(&eq_kind),
                convolver_control.clone(),
            ))
            .map_err(|error| format!("Failed to add EQ preamp stage: {error}"))?;
        chain
            .add(IirEqProcessor::new(
                channels,
                sample_rate_f64,
                Arc::clone(&self.eq_params),
                // Only this chain's preamp boundary writes the selector.
                eq_kind,
            ))
            .map_err(|error| format!("Failed to add EQ stage: {error}"))?;
        chain
            .add(SaturationProcessor::new(
                channels,
                Arc::clone(&self.saturation_params),
            ))
            .map_err(|error| format!("Failed to add saturation stage: {error}"))?;
        chain
            .add(CrossfeedProcessor::new(
                sample_rate_f64,
                Arc::clone(&self.crossfeed_params),
            ))
            .map_err(|error| format!("Failed to add crossfeed stage: {error}"))?;

        let convolver = ConvolverProcessor::new(convolver_control.clone())
            .map_err(|error| format!("Failed to create convolver stage: {error}"))?;
        // The liveness flag must be owned by the chain, not derived from core
        // state, so the registry can tell an idle live chain from a dropped one.
        let chain_alive = Arc::new(AtomicBool::new(true));
        chain
            .add(TrackedConvolverProcessor {
                inner: convolver,
                alive: Arc::clone(&chain_alive),
                eq_gate: Arc::clone(&eq_gate),
            })
            .map_err(|error| format!("Failed to add convolver stage: {error}"))?;

        chain
            .add(
                DynamicLoudnessProcessor::new(
                    channels,
                    sample_rate,
                    Arc::clone(&self.dynamic_loudness_params),
                    Arc::clone(&self.dynamic_loudness_telemetry),
                )
                .map_err(|error| format!("Failed to create dynamic loudness stage: {error}"))?,
            )
            .map_err(|error| format!("Failed to add dynamic loudness stage: {error}"))?;
        chain
            .add(
                PeakLimiterProcessor::new(channels, sample_rate, Arc::clone(&self.limiter_params))
                    .map_err(|error| format!("Failed to create limiter stage: {error}"))?,
            )
            .map_err(|error| format!("Failed to add limiter stage: {error}"))?;

        // `DspChain::add` validates that each stage is 1:1 at the chain rate but
        // does NOT push that rate into the stage. Stages that carry their own
        // rate state and were not given one at construction therefore start in
        // core's internal default domain (`ConvolverProcessor::new` hardcodes
        // 44_100 Hz). The convolver compares its kernel's rate against that
        // stale field and silently passes audio through on every mismatch, so a
        // chain built at any other rate would never convolve. Core's own
        // `OutputChainBuilder::build_callback_chain` closes the same gap with
        // this call after adding its stages; mirror it here.
        chain
            .set_sample_rate(sample_rate)
            .map_err(|error| format!("Failed to set DSP chain sample rate: {error}"))?;

        Ok((
            chain,
            ConvolverChainRegistration {
                control: convolver_control,
                chain_alive,
                eq_gate,
            },
        ))
    }

    pub fn new(
        params: super::DspContextParameters,
        channels: usize,
        sample_rate: u32,
    ) -> Result<(Self, DspChain), String> {
        let ctx = Self::from_params(params);
        let (chain, registration) = ctx.build_dsp_chain(channels, sample_rate)?;
        ctx.register_convolver_control(registration, sample_rate);
        Ok((ctx, chain))
    }
}
