//! Control-side DSP construction, convolver registration and EQ publication.
//! Chains are built here and transferred to an output callback; mutexes and
//! kernel allocation belong exclusively to this control-side owner.
use crate::audio_block::AudioBlockMut;
use crate::processor::{
    AtomicCrossfeedParams, AtomicDynamicLoudnessParams, AtomicDynamicLoudnessTelemetry,
    AtomicIirEqParams, AtomicNoiseShaperParams, AtomicPeakLimiterParams, AtomicSaturationParams,
    AtomicVolumeParams, ConvolverControl, ConvolverProcessor, FFTConvolver, FixedInPlaceProcessor,
    ProcessBuffers, ProcessError, ProcessProgress, StreamingProcessor,
};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    Arc,
};

mod chain;
mod eq_handoff;
use eq_handoff::{EqGate, EqTransition, PendingEq};

pub(super) struct EqTransitionRequest {
    pub request_id: u64,
    pub ir_data: Option<Vec<f64>>,
    pub channels: usize,
    pub gains: [f64; 10],
    pub iir_enabled: bool,
    pub preamp_gain: f32,
}

/// `ConvolverProcessor` plus an application-owned liveness flag.
///
/// `ConvolverControl::is_quiescent()` is core's teardown check for a *stopped*
/// publisher set; it also returns `true` for a control whose consumer is very
/// much alive but simply idle (enabled false, no published/retired kernel). Core
/// exposes no public liveness signal — `consumer_active` is private and its
/// `ConsumerLease` only clears inside `ConvolverProcessor::drop`. Probing core
/// state therefore cannot distinguish "consumer gone" from "consumer idle", and
/// pruning the registry on `is_quiescent()` silently forgets a live chain, after
/// which a later IR/FIR load publishes into nothing and convolution goes
/// inaudible.
///
/// So the app tracks liveness itself. This wrapper owns the real convolver
/// consumer, so it is moved, parked, and dropped exactly with it — including
/// when the audio thread swaps a chain out and `RetiredAudioResource::Chain`
/// frees it on the control thread. Its `Drop` clears the shared flag, which is
/// the only signal [`LockfreeDspContext`] prunes on. Every trait method
/// delegates unchanged and `name()` still reports `"Convolver"`, so the chain's
/// stage identity and canonical order are unaffected.
struct TrackedConvolverProcessor {
    inner: ConvolverProcessor,
    alive: Arc<AtomicBool>,
    eq_gate: Arc<EqGate>,
}

impl Drop for TrackedConvolverProcessor {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

impl StreamingProcessor for TrackedConvolverProcessor {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn process(&mut self, buffers: ProcessBuffers<'_>) -> Result<ProcessProgress, ProcessError> {
        let progress = self.inner.process(buffers)?;
        if progress.produced_frames() > 0 {
            self.eq_gate.confirm_processed();
        }
        Ok(progress)
    }

    fn finish(&mut self, output: AudioBlockMut<'_>) -> Result<ProcessProgress, ProcessError> {
        self.inner.finish(output)
    }

    fn reset(&mut self) -> Result<(), ProcessError> {
        self.inner.reset()
    }

    fn latency(&self) -> crate::processor::FrameDuration {
        self.inner.latency()
    }

    fn tail(&self) -> crate::processor::TailSpec {
        self.inner.tail()
    }

    fn tail_energy_observation_barrier(&self) -> bool {
        self.inner.tail_energy_observation_barrier()
    }

    fn output_sample_rate_hz(&self, input_sample_rate_hz: u32) -> Result<u32, ProcessError> {
        self.inner.output_sample_rate_hz(input_sample_rate_hz)
    }

    fn set_sample_rate(&mut self, sample_rate_hz: u32) -> Result<(), ProcessError> {
        self.inner.set_sample_rate(sample_rate_hz)
    }
}

impl FixedInPlaceProcessor for TrackedConvolverProcessor {}

/// A registered chain's convolver control plus the state needed to publish into
/// it and to know when its owning chain is gone.
struct RegisteredConvolver {
    control: ConvolverControl,
    sample_rate_hz: u32,
    /// Cleared by `TrackedConvolverProcessor::drop` when the chain is freed.
    chain_alive: Arc<AtomicBool>,
    eq_gate: Arc<EqGate>,
    pending_eq: Option<PendingEq>,
    fir_active: bool,
}

impl RegisteredConvolver {
    fn chain_is_alive(&self) -> bool {
        self.chain_alive.load(Ordering::Acquire)
    }
}

/// One built DSP chain's convolver registration, returned by
/// [`LockfreeDspContext::build_dsp_chain`]. The caller must hand it to
/// [`LockfreeDspContext::register_convolver_control`] before installing the
/// chain for playback, so published kernels reach that chain and its retired
/// kernels are reclaimed off the audio thread.
pub struct ConvolverChainRegistration {
    control: ConvolverControl,
    chain_alive: Arc<AtomicBool>,
    eq_gate: Arc<EqGate>,
}

impl ConvolverChainRegistration {
    /// Clone the control-plane handle so a test or diagnostic can observe the
    /// same control the chain's audio consumer uses.
    #[cfg(test)]
    pub fn control(&self) -> ConvolverControl {
        self.control.clone()
    }
}

pub struct DspContextParameters {
    pub eq_params: Arc<AtomicIirEqParams>,
    pub saturation_params: Arc<AtomicSaturationParams>,
    pub crossfeed_params: Arc<AtomicCrossfeedParams>,
    pub limiter_params: Arc<AtomicPeakLimiterParams>,
    pub volume_params: Arc<AtomicVolumeParams>,
    pub noise_shaper_params: Arc<AtomicNoiseShaperParams>,
    pub dynamic_loudness_params: Arc<AtomicDynamicLoudnessParams>,
    pub dynamic_loudness_telemetry: Arc<AtomicDynamicLoudnessTelemetry>,
}

impl Default for DspContextParameters {
    fn default() -> Self {
        Self {
            eq_params: Arc::new(AtomicIirEqParams::new()),
            saturation_params: Arc::new(AtomicSaturationParams::new()),
            crossfeed_params: Arc::new(AtomicCrossfeedParams::new()),
            limiter_params: Arc::new(AtomicPeakLimiterParams::new()),
            volume_params: Arc::new(AtomicVolumeParams::new()),
            noise_shaper_params: Arc::new(AtomicNoiseShaperParams::new()),
            dynamic_loudness_params: Arc::new(AtomicDynamicLoudnessParams::new()),
            dynamic_loudness_telemetry: Arc::new(AtomicDynamicLoudnessTelemetry::new()),
        }
    }
}

pub struct LockfreeDspContext {
    /// Lock-free parameter references (shared with main thread, read atomically)
    pub eq_params: Arc<AtomicIirEqParams>,
    pub eq_preamp_params: Arc<crate::eq_preamp::AtomicEqPreampParams>,
    pub saturation_params: Arc<AtomicSaturationParams>,
    pub crossfeed_params: Arc<AtomicCrossfeedParams>,
    pub limiter_params: Arc<AtomicPeakLimiterParams>,
    pub volume_params: Arc<AtomicVolumeParams>,
    pub noise_shaper_params: Arc<AtomicNoiseShaperParams>,
    pub dynamic_loudness_params: Arc<AtomicDynamicLoudnessParams>,
    pub dynamic_loudness_telemetry: Arc<AtomicDynamicLoudnessTelemetry>,

    /// Control handles of every live `ConvolverProcessor` built for this context
    /// (main chain, WASAPI chain, fallback chains, rebuilds). The core owns the
    /// wait-free publish/adopt/retire hand-off; the publisher clones the handle
    /// per chain, publishes merged kernels into every live control, and reclaims
    /// retired kernels here so the audio thread never frees one. An entry is
    /// removed only after its owning chain has actually been dropped, tracked by
    /// [`TrackedConvolverProcessor`] rather than by probing core state. Only
    /// touched from non-realtime paths.
    convolver_controls: parking_lot::Mutex<Vec<RegisteredConvolver>>,
    /// Serializes control publication, registration and handoff maintenance.
    eq_transition: parking_lot::Mutex<EqTransition>,

    /// Control-plane enabled state mirrored onto every new control handle.
    convolver_enabled: AtomicBool,

    /// Sample rate of the currently published kernel domain, so a chain built
    /// later can be seeded with the same kernel. Zero means no kernel.
    convolver_published_rate_hz: AtomicU32,

    /// IR kernel sources — only accessed from non-realtime command handling path.
    /// Protected by Mutex because they are only read/written from the audio thread's
    /// command processing loop (not from the audio callback itself).
    external_ir_kernel: parking_lot::Mutex<Option<(Vec<f64>, usize)>>,
    fir_ir_kernel: parking_lot::Mutex<Option<(Vec<f64>, usize)>>,

    /// Merged interleaved IR kept so a chain built after publication can adopt
    /// the same kernel. Only touched from non-realtime paths.
    merged_ir_kernel: parking_lot::Mutex<Option<(Vec<f64>, usize)>>,
}

impl LockfreeDspContext {
    /// Create control state before a playback format is known. Chains are built
    /// and registered off the callback thread once their actual format is known.
    pub(super) fn from_params(params: DspContextParameters) -> Self {
        Self {
            eq_params: params.eq_params,
            eq_preamp_params: Arc::new(crate::eq_preamp::AtomicEqPreampParams::new()),
            saturation_params: params.saturation_params,
            crossfeed_params: params.crossfeed_params,
            limiter_params: params.limiter_params,
            volume_params: params.volume_params,
            noise_shaper_params: params.noise_shaper_params,
            dynamic_loudness_params: params.dynamic_loudness_params,
            dynamic_loudness_telemetry: params.dynamic_loudness_telemetry,
            convolver_controls: parking_lot::Mutex::new(Vec::new()),
            eq_transition: parking_lot::Mutex::new(EqTransition::default()),
            convolver_enabled: AtomicBool::new(false),
            convolver_published_rate_hz: AtomicU32::new(0),
            external_ir_kernel: parking_lot::Mutex::new(None),
            fir_ir_kernel: parking_lot::Mutex::new(None),
            merged_ir_kernel: parking_lot::Mutex::new(None),
        }
    }

    /// Register before installing the chain in a callback. Its seed can be
    /// published immediately because this consumer has processed no old block.
    pub fn register_convolver_control(
        &self,
        registration: ConvolverChainRegistration,
        sample_rate_hz: u32,
    ) {
        let transition = self.eq_transition.lock();
        let ConvolverChainRegistration {
            control,
            chain_alive,
            eq_gate,
        } = registration;
        let fir = self.fir_ir_kernel.lock().is_some();
        let merged = self.merged_ir_kernel.lock().clone();
        let mut entry = RegisteredConvolver {
            control,
            sample_rate_hz,
            chain_alive,
            eq_gate,
            pending_eq: None,
            fir_active: false,
        };
        let kernel = merged
            .as_ref()
            .map(|(ir, channels)| FFTConvolver::new(ir, *channels))
            .transpose()
            .map_err(|e| format!("Build seed EQ kernel: {e}"));
        match kernel {
            Ok(kernel) if fir || transition.request_id.is_some() => {
                let epoch = transition.epoch;
                entry.eq_gate.hold(epoch);
                match entry.publish_eq(epoch, kernel, fir) {
                    Ok(()) if !fir => entry.eq_gate.authorize_initial_iir(epoch),
                    Ok(()) => {}
                    Err(error) => {
                        log::warn!("Failed to seed convolver kernel for new chain: {error}")
                    }
                }
            }
            Ok(Some(kernel)) => match entry.control.publish_at_rate(kernel, sample_rate_hz) {
                Ok(_) => entry.control.set_enabled(true),
                Err(error) => log::warn!("Failed to seed convolver kernel for new chain: {error}"),
            },
            Ok(None) => entry.control.set_enabled(false),
            Err(error) => {
                // Fail closed if a required FIR seed cannot be constructed.
                entry.eq_gate.hold(transition.epoch.max(1));
                log::warn!("Failed to seed convolver kernel for new chain: {error}");
            }
        }
        let mut controls = self.convolver_controls.lock();
        Self::prune_convolvers(&mut controls);
        controls.push(entry);
    }

    fn prune_convolvers(controls: &mut Vec<RegisteredConvolver>) {
        controls.retain(|entry| {
            while entry.control.reclaim_retired() {}
            entry.chain_is_alive()
        });
    }

    /// Prepare every FFT before mutating the current plan. This method and
    /// registration/maintenance are serialized by `eq_transition`, never RT.
    fn replace_convolver_plan(
        &self,
        external: Option<(Vec<f64>, usize)>,
        fir: Option<(Vec<f64>, usize)>,
        transition: &mut EqTransition,
        receipt: bool,
    ) -> Result<(), String> {
        let merged = match (&external, &fir) {
            (None, None) => None,
            (Some(ir), None) | (None, Some(ir)) => Some(ir.clone()),
            (Some((external, channels)), Some((fir, fir_channels))) => {
                if channels != fir_channels {
                    return Err(format!("Cannot merge kernels with different channels: external={channels}, fir={fir_channels}"));
                }
                Some((
                    convolve_interleaved_ir(external, fir, *channels)?,
                    *channels,
                ))
            }
        };
        let mut controls = self.convolver_controls.lock();
        Self::prune_convolvers(&mut controls);
        let build = || {
            merged
                .as_ref()
                .map(|(ir, channels)| FFTConvolver::new(ir, *channels))
                .transpose()
                .map_err(|error| format!("Build convolver kernel: {error}"))
        };
        // Validate even with no installed consumer: deferred seeds must be valid.
        if controls.is_empty() {
            drop(build()?);
        }
        let mut kernels = Vec::with_capacity(controls.len());
        for entry in controls.iter() {
            if entry.sample_rate_hz == 0 {
                return Err("Convolver chain sample rate is zero".into());
            }
            kernels.push(build()?);
        }
        transition.epoch = transition
            .epoch
            .checked_add(1)
            .ok_or("EQ handoff epoch exhausted")?;
        let epoch = transition.epoch;
        transition.fast_poll_until =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(100));
        let has_fir = fir.is_some();
        *self.external_ir_kernel.lock() = external;
        *self.fir_ir_kernel.lock() = fir;
        *self.merged_ir_kernel.lock() = merged.clone();
        self.convolver_enabled
            .store(merged.is_some(), Ordering::Release);
        self.convolver_published_rate_hz.store(
            if merged.is_some() {
                controls.last().map_or(0, |entry| entry.sample_rate_hz)
            } else {
                0
            },
            Ordering::Release,
        );
        for (entry, kernel) in controls.iter_mut().zip(kernels) {
            if !receipt && !has_fir && !entry.fir_active && entry.pending_eq.is_none() {
                // External-only edits cannot introduce a second EQ path. Keep
                // their existing immediate publication semantics.
                if let Some(kernel) = kernel {
                    entry
                        .control
                        .publish_at_rate(kernel, entry.sample_rate_hz)
                        .map_err(|e| format!("Publish external kernel: {e}"))?;
                    entry.control.set_enabled(true);
                } else {
                    entry.control.set_enabled(false);
                }
            } else {
                entry.eq_gate.hold(epoch);
                entry.pending_eq = Some(PendingEq::Hold {
                    epoch,
                    kernel,
                    fir: has_fir,
                });
            }
        }
        Ok(())
    }

    pub(super) fn begin_eq_transition(
        &self,
        request: EqTransitionRequest,
        runtime: &super::settings_runtime::RuntimeSettingsState,
    ) {
        let EqTransitionRequest {
            request_id,
            ir_data,
            channels,
            gains,
            iir_enabled,
            preamp_gain,
        } = request;
        let mut transition = self.eq_transition.lock();
        let external = self.external_ir_kernel.lock().clone();
        let fir = ir_data.map(|ir| (ir, channels));
        if let Err(error) = self.replace_convolver_plan(external, fir, &mut transition, true) {
            runtime.acknowledge_eq(request_id, Err(error));
            return;
        }
        self.eq_preamp_params.set_gain(preamp_gain);
        self.eq_preamp_params.set_active(iir_enabled);
        self.eq_params.write(&gains, iir_enabled);
        transition.request_id = Some(request_id);
        drop(transition);
        self.maintain_eq_transition(runtime);
    }

    /// Drive each live consumer independently. At least one actual chain must
    /// confirm the current epoch; an unprocessed/parked chain never blocks an
    /// active one. With no chains, this acknowledges only a prepared plan,
    /// not callback execution or device delivery; registration seeds that plan.
    pub(super) fn maintain_eq_transition(
        &self,
        runtime: &super::settings_runtime::RuntimeSettingsState,
    ) -> bool {
        let mut transition = self.eq_transition.lock();
        let mut controls = self.convolver_controls.lock();
        Self::prune_convolvers(&mut controls);
        for entry in controls.iter_mut() {
            let advancing = matches!(entry.pending_eq.as_ref(), Some(PendingEq::Hold { epoch, .. }) if entry.eq_gate.is_held(*epoch));
            if advancing {
                transition.fast_poll_until =
                    Some(std::time::Instant::now() + std::time::Duration::from_millis(100));
            }
            if let Err(error) = entry.advance_eq() {
                if let Some(request) = transition.request_id.take() {
                    runtime.acknowledge_eq(request, Err(error));
                }
            }
            if let Some(PendingEq::Receipt { epoch }) = entry.pending_eq.as_ref() {
                if entry.eq_gate.is_applied(*epoch) {
                    entry.pending_eq = None;
                }
            }
        }
        if controls.is_empty()
            || controls
                .iter()
                .any(|entry| entry.eq_gate.is_applied(transition.epoch))
        {
            if let Some(request) = transition.request_id.take() {
                runtime.acknowledge_eq(request, Ok(()));
            }
        }
        // Paused/parked/finished chains may never reach another boundary. Keep
        // their pending state, but use the ordinary control-loop cadence once
        // the bounded fast window expires; resume will advance it there.
        let pending = transition.request_id.is_some()
            || controls.iter().any(|entry| entry.pending_eq.is_some());
        pending
            && transition
                .fast_poll_until
                .is_some_and(|until| std::time::Instant::now() < until)
    }

    /// Load/update external IR convolver (non-realtime path)
    pub fn set_external_ir_convolver(
        &self,
        ir_data: &[f64],
        channels: usize,
    ) -> Result<(), String> {
        if ir_data.is_empty() {
            return Err("IR data is empty".to_string());
        }
        let mut transition = self.eq_transition.lock();
        let fir = self.fir_ir_kernel.lock().clone();
        self.replace_convolver_plan(
            Some((ir_data.to_vec(), channels)),
            fir,
            &mut transition,
            false,
        )
    }

    /// Disable and clear external IR convolver
    pub fn clear_external_ir_convolver(&self) {
        let mut transition = self.eq_transition.lock();
        let fir = self.fir_ir_kernel.lock().clone();
        if let Err(error) = self.replace_convolver_plan(None, fir, &mut transition, false) {
            log::warn!("Failed to clear external IR: {error}");
        }
    }

    /// Load/update FIR convolver (non-realtime path)
    pub fn set_fir_convolver(&self, ir_data: &[f64], channels: usize) -> Result<(), String> {
        if ir_data.is_empty() {
            return Err("FIR data is empty".to_string());
        }
        let mut transition = self.eq_transition.lock();
        let external = self.external_ir_kernel.lock().clone();
        self.replace_convolver_plan(
            external,
            Some((ir_data.to_vec(), channels)),
            &mut transition,
            false,
        )
    }

    /// Disable and clear FIR convolver
    pub fn clear_fir_convolver(&self) {
        if let Err(error) = self.try_clear_fir_convolver() {
            log::warn!("Failed to clear FIR equalizer: {error}");
        }
    }

    pub(super) fn try_clear_fir_convolver(&self) -> Result<(), String> {
        let mut transition = self.eq_transition.lock();
        let external = self.external_ir_kernel.lock().clone();
        self.replace_convolver_plan(external, None, &mut transition, false)
    }

    /// Get parameter references for main thread updates
    pub fn eq_params(&self) -> &Arc<AtomicIirEqParams> {
        &self.eq_params
    }

    pub fn saturation_params(&self) -> &Arc<AtomicSaturationParams> {
        &self.saturation_params
    }

    pub fn crossfeed_params(&self) -> &Arc<AtomicCrossfeedParams> {
        &self.crossfeed_params
    }

    pub fn limiter_params(&self) -> &Arc<AtomicPeakLimiterParams> {
        &self.limiter_params
    }

    pub fn volume_params(&self) -> &Arc<AtomicVolumeParams> {
        &self.volume_params
    }

    pub fn dynamic_loudness_params(&self) -> &Arc<AtomicDynamicLoudnessParams> {
        &self.dynamic_loudness_params
    }

    pub fn noise_shaper_params(&self) -> &Arc<AtomicNoiseShaperParams> {
        &self.noise_shaper_params
    }

    /// Control-plane convolver enabled state, used to seed a chain built later.
    pub fn convolver_is_enabled(&self) -> bool {
        self.convolver_enabled.load(Ordering::Acquire)
    }

    /// Number of chains currently registered to receive published kernels.
    #[cfg(test)]
    fn registered_convolver_count(&self) -> usize {
        self.convolver_controls.lock().len()
    }
}
fn convolve_interleaved_ir(a: &[f64], b: &[f64], channels: usize) -> Result<Vec<f64>, String> {
    if channels == 0 {
        return Err("channels must be > 0".to_string());
    }
    if a.is_empty() || b.is_empty() {
        return Err("IR data must not be empty".to_string());
    }
    if !a.len().is_multiple_of(channels) || !b.len().is_multiple_of(channels) {
        return Err("IR data length is not divisible by channels".to_string());
    }

    let a_len = a.len() / channels;
    let b_len = b.len() / channels;
    let out_len = a_len + b_len - 1;
    let mut out = vec![0.0; out_len * channels];

    for ch in 0..channels {
        for i in 0..a_len {
            let ai = a[i * channels + ch];
            if ai == 0.0 {
                continue;
            }
            for j in 0..b_len {
                out[(i + j) * channels + ch] += ai * b[j * channels + ch];
            }
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests;
