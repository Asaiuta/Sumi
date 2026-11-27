//! Audio callback implementation (lock-free version)
//!
//! Contains the real-time audio processing callback using lock-free DSP chain.
//! All parameter updates use atomic operations, eliminating lock contention
//! between the audio thread and main thread.

use crossbeam::channel::Sender;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use super::spectrum::{SpectrumBatch, SPECTRUM_BATCH_CAPACITY};
use super::state::{
    PlayerState, RetiredAudioResource, SharedState, EVENT_NEEDS_PRELOAD_RESET,
    EVENT_PLAYBACK_SEEKED, EVENT_TRACK_CHANGED, EVENT_TRACK_EOF, OUTCOME_ABANDONED,
    OUTCOME_ACTIVATED,
};
use super::streaming::callback_window::{
    render_window_frames, CallbackWindowCache, WindowRenderProgress,
};
use super::streaming::memory::DecodedMemoryOwner;
use super::streaming::pcm_window::PcmWindowAccessError;
use super::streaming::rt_view::{
    AppliedWindowSeek, StreamingRtView, WindowSeekKind, WindowSeekResult,
};
use crate::audio_block::AudioBlockMut;
use crate::player::resample_stream;
use crate::processor::{
    process_checked, AtomicCrossfeedParams, AtomicDynamicLoudnessParams,
    AtomicDynamicLoudnessTelemetry, AtomicIirEqParams, AtomicLoudnessState,
    AtomicNoiseShaperParams, AtomicPeakLimiterParams, AtomicSaturationParams, AtomicVolumeParams,
    ConvolverControl, ConvolverProcessor, CrossfeedProcessor, DspChain, DynamicLoudnessProcessor,
    FFTConvolver, FixedInPlaceProcessor, IirEqProcessor, NoiseShaperProcessor,
    PeakLimiterProcessor, ProcessBuffers, ProcessError, ProcessProgress, SaturationProcessor,
    StreamingProcessor, StreamingResampler, VolumeProcessor,
};

mod eq_handoff;
mod resample_clock;
#[cfg(test)]
mod stretch_tests;
use eq_handoff::{EqGate, EqTransition, GatedEqPreamp, PendingEq};

pub const AUDIO_PROCESS_BUFFER_FRAMES: usize = 8192;
pub const AUDIO_RESAMPLE_BUFFER_FRAMES: usize = 16384;
const MIN_RESAMPLE_SOURCE_FRAMES: usize = 256;

pub struct CallbackScratch {
    stretch: Option<super::stretch::playback::Playback>,
    process_buffer: Vec<f64>,
    resample_leftover: Vec<f64>,
    resample_leftover_pos: usize,
    resample_clock: resample_clock::ResampleClock,
    streaming_local_generation: u64,
    callback_window: CallbackWindowCache,
    window_seek_serial: u64,
    final_output: Vec<f64>,
    spectrum_batch: SpectrumBatch,
    gapless_wait_frames: u64,
    pending_abandon_generation: u64,
    spectrum_sequence: u64,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CallbackScratchCapacities {
    process_buffer: usize,
    resample_leftover: usize,
    final_output: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OutputPath {
    Direct,
    ShaperOnly,
    ResamplerOnly,
    Full,
}

impl OutputPath {
    fn new(has_resampler: bool, has_shaper: bool) -> Self {
        match (has_resampler, has_shaper) {
            (false, false) => Self::Direct,
            (false, true) => Self::ShaperOnly,
            (true, false) => Self::ResamplerOnly,
            (true, true) => Self::Full,
        }
    }

    fn uses_resampler(self) -> bool {
        matches!(self, Self::ResamplerOnly | Self::Full)
    }

    fn uses_shaper(self) -> bool {
        matches!(self, Self::ShaperOnly | Self::Full)
    }

    fn uses_final_buffer(self) -> bool {
        matches!(self, Self::ShaperOnly | Self::Full)
    }
}

impl CallbackScratch {
    pub fn new(channels: usize) -> Self {
        let process_samples = AUDIO_PROCESS_BUFFER_FRAMES * channels;
        let resample_samples = AUDIO_RESAMPLE_BUFFER_FRAMES * channels;

        let mut process_buffer = Vec::with_capacity(process_samples);
        process_buffer.resize(process_samples, 0.0);

        Self {
            stretch: None,
            process_buffer,
            resample_leftover: Vec::with_capacity(resample_samples),
            resample_leftover_pos: 0,
            resample_clock: resample_clock::ResampleClock::new(),
            streaming_local_generation: 0,
            callback_window: CallbackWindowCache::default(),
            window_seek_serial: 0,
            final_output: Vec::with_capacity(resample_samples),
            spectrum_batch: SpectrumBatch::new(),
            gapless_wait_frames: 0,
            pending_abandon_generation: 0,
            spectrum_sequence: 0,
        }
    }

    pub(crate) fn attach_stretch(
        &mut self,
        shared: &Arc<SharedState>,
        rate: u32,
        channels: usize,
    ) -> Result<(), String> {
        self.stretch = super::stretch::playback::Playback::new(shared, rate, channels)?;
        Ok(())
    }

    /// Grow the `resample_leftover` reserve off the audio thread so a single
    /// resampler output chunk can never reallocate inside the callback.
    ///
    /// Per-call resampler output is bounded by the core's exact rational
    /// ceiling plus backend burst allowance, so the reserve is driven by
    /// `resample_stream::max_output_samples_for_input(resampler,
    /// AUDIO_PROCESS_BUFFER_FRAMES, channels)` — the output ceiling for the
    /// largest input chunk the render loop feeds in one call. Call this whenever
    /// a resampler is attached to this scratch (off the realtime path); it is a
    /// no-op once the capacity is already large enough.
    pub fn reserve_resample_leftover(&mut self, max_chunk_samples: usize) {
        if max_chunk_samples > self.resample_leftover.capacity() {
            let additional = max_chunk_samples - self.resample_leftover.len();
            self.resample_leftover.reserve_exact(additional);
        }
    }

    fn clear_resample_leftover(&mut self) {
        self.resample_leftover.clear();
        self.resample_leftover_pos = 0;
    }

    /// Install a freshly popped chunk into the active slot, stamping its
    /// output-frame start position from the running consumed playhead.
    #[cfg(test)]
    fn capacities(&self) -> CallbackScratchCapacities {
        CallbackScratchCapacities {
            process_buffer: self.process_buffer.capacity(),
            resample_leftover: self.resample_leftover.capacity(),
            final_output: self.final_output.capacity(),
        }
    }
}

#[allow(dead_code)]
fn render_callback_window_output(
    output: &mut [f64],
    shared: &SharedState,
    rt: &StreamingRtView,
    scratch: &mut CallbackScratch,
    start_frame: u64,
) -> WindowRenderProgress {
    let identity = scratch.callback_window.refresh(rt, |window| {
        shared.retire_audio_resource(RetiredAudioResource::Window(window));
    });
    if !identity.active {
        return WindowRenderProgress { rendered_frames: 0 };
    }
    let Some(reader) = scratch.callback_window.reader_mut() else {
        return WindowRenderProgress { rendered_frames: 0 };
    };
    render_window_frames(reader, identity.epoch, start_frame, output)
}

fn fill_callback_window_process_buffer(
    shared: &SharedState,
    rt: &StreamingRtView,
    scratch: &mut CallbackScratch,
    start_frame: u64,
    channels: usize,
    frames_to_read: usize,
) -> WindowRenderProgress {
    let requested_samples = frames_to_read * channels;
    scratch.process_buffer.clear();
    scratch.process_buffer.resize(requested_samples, 0.0);
    let identity = scratch.callback_window.refresh(rt, |window| {
        shared.retire_audio_resource(RetiredAudioResource::Window(window));
    });
    let progress = if identity.active {
        match scratch.callback_window.reader_mut() {
            Some(reader) => render_window_frames(
                reader,
                identity.epoch,
                start_frame,
                &mut scratch.process_buffer,
            ),
            None => WindowRenderProgress { rendered_frames: 0 },
        }
    } else {
        WindowRenderProgress { rendered_frames: 0 }
    };
    scratch
        .process_buffer
        .truncate(progress.rendered_frames * channels);
    progress
}

fn consume_window_seek(
    shared: &SharedState,
    rt: &StreamingRtView,
    scratch: &mut CallbackScratch,
    current_pos: &mut usize,
) -> bool {
    consume_window_seek_with_before_publish(shared, rt, scratch, current_pos, || {})
}

fn consume_window_seek_with_before_publish(
    shared: &SharedState,
    rt: &StreamingRtView,
    scratch: &mut CallbackScratch,
    current_pos: &mut usize,
    before_publish: impl FnOnce(),
) -> bool {
    let Some(request) = rt.seek_request() else {
        return false;
    };
    if !rt.identity().active {
        return false;
    }
    if request.serial == scratch.window_seek_serial {
        return false;
    }
    let identity = scratch.callback_window.refresh(rt, |window| {
        shared.retire_audio_resource(RetiredAudioResource::Window(window));
    });
    let producer = rt.producer();
    let _direction = request.kind;
    let mut result = if !identity.active
        || request.generation != identity.generation
        || request.epoch != identity.epoch
    {
        WindowSeekResult::StaleIdentity
    } else if request.target_frame < producer.retained_start_frame
        || request.target_frame >= producer.produced_end_frame
    {
        WindowSeekResult::OutsideResidentRange
    } else {
        match scratch.callback_window.reader_mut() {
            Some(reader) => match reader.try_claim_frame(identity.epoch, request.target_frame) {
                Ok(slot) => {
                    slot.release();
                    WindowSeekResult::Applied
                }
                // A worker's bounded copy can own this slot briefly. Leave the
                // request (and backward retention floor) pending for the next
                // callback; never spin, wake a worker or acknowledge a miss.
                Err(PcmWindowAccessError::SlotBusy { .. }) => return false,
                Err(_) => WindowSeekResult::SlotUnavailable,
            },
            None => WindowSeekResult::SlotUnavailable,
        }
    };
    before_publish();
    if !rt.is_latest_seek_serial(request.serial) {
        result = WindowSeekResult::Superseded;
    } else if rt.identity() != identity {
        result = WindowSeekResult::StaleIdentity;
    }
    scratch.window_seek_serial = request.serial;
    rt.publish_applied_seek(AppliedWindowSeek {
        serial: request.serial,
        result,
        audible_frame: if result == WindowSeekResult::Applied {
            request.target_frame
        } else {
            *current_pos as u64
        },
        observed_generation: identity.generation,
        observed_epoch: identity.epoch,
    });
    if result != WindowSeekResult::Applied {
        return false;
    }
    *current_pos = request.target_frame.min(usize::MAX as u64) as usize;
    shared
        .playback_clock
        .callback
        .position_frames
        .store(request.target_frame, Ordering::Release);
    // Publish completion after the clock, including while paused: there may
    // be no subsequent periodic position event to repair an early snapshot.
    // The seeked event below is the ready signal; stamp dispatch and
    // confirmation for the seek's generation.
    shared.mark_seek_ready_sent(request.generation);
    shared.seek_revision.fetch_add(1, Ordering::AcqRel);
    shared
        .event_flags
        .fetch_or(EVENT_PLAYBACK_SEEKED, Ordering::Release);
    shared.mark_seek_ready(request.generation);
    true
}

pub(crate) fn benchmark_resident_window_seeks(iterations: usize) -> Vec<(&'static str, Vec<u64>)> {
    use crate::player::streaming::pcm_window::{PcmWindow, PcmWindowGeometry};
    use crate::player::streaming::rt_view::{
        ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
    };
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
    let mut scratch = CallbackScratch::new(2);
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
            assert!(consume_window_seek(
                &shared,
                &rt,
                &mut scratch,
                &mut current_pos,
            ));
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

fn clear_streaming_scratch(shared: &SharedState, scratch: &mut CallbackScratch) {
    scratch.clear_resample_leftover();
    scratch.resample_clock.reset();
    let _ = shared;
}

fn refresh_streaming_scratch_generation(
    shared: &SharedState,
    scratch: &mut CallbackScratch,
    resampler: &mut Option<StreamingResampler>,
    generation: u64,
) {
    if scratch.streaming_local_generation == generation {
        return;
    }
    clear_streaming_scratch(shared, scratch);
    if let Some(ref mut rs) = resampler {
        if rs.reset().is_err() {
            shared.mark_dsp_stage_error();
        }
    }
    // A new generation restarts the consumed-frame playhead. Seed it from the
    // absolute output position this generation resumes at (`position_frames`)
    // rather than 0, so each retained chunk's `start_frame` is an absolute
    // track-output-frame — directly comparable to an in-window seek target. This
    // is the only callback-path change for PR2: a single atomic load plus integer
    // assignment, with no allocation, lock, or drop on the audio thread.
    scratch.streaming_local_generation = generation;
    scratch.window_seek_serial = 0;
    scratch.gapless_wait_frames = 0;
}

// ============================================================================
// CHANNEL NORMALIZATION
// ============================================================================

/// Channel normalization for gapless playback
///
/// Handles mono ↔ stereo conversion:
/// - mono → stereo: duplicate each sample to L/R
/// - stereo → mono: average L+R
pub fn normalize_channels(samples: Vec<f64>, from: usize, to: usize) -> Vec<f64> {
    if from == 1 && to == 2 {
        // mono → stereo: duplicate each sample to L/R
        let mut out = Vec::with_capacity(samples.len() * 2);
        for s in &samples {
            out.push(*s);
            out.push(*s);
        }
        out
    } else if from == 2 && to == 1 {
        // stereo → mono: average L+R
        let frames = samples.len() / 2;
        let mut out = Vec::with_capacity(frames);
        for i in 0..frames {
            out.push((samples[i * 2] + samples[i * 2 + 1]) * 0.5);
        }
        out
    } else if from > 2 && (to == 1 || to == 2) {
        // Multichannel (5.1/7.1/…) → mono/stereo. The naive truncate path below
        // would silently drop the center, LFE, and surround channels. Use
        // audio-engine-core's layout-aware `Downmixer` (ITU-R BS.775 fold) so
        // those channels are mixed into L/R instead of discarded. The 1↔2 paths
        // above are intentionally left untouched (BS.775 would shift their
        // gain). On any error we fall back to the legacy truncate/pad below.
        match downmix_multichannel(&samples, from, to) {
            Some(out) => out,
            None => truncate_or_pad_channels(&samples, from, to),
        }
    } else {
        truncate_or_pad_channels(&samples, from, to)
    }
}

/// Legacy channel fit: copy the first `to` source channels per frame, zero-pad
/// when `to > from`. Used for layouts the layout-aware downmixer does not cover
/// (e.g. upmix beyond stereo) and as a fallback if the downmixer fails to build.
fn truncate_or_pad_channels(samples: &[f64], from: usize, to: usize) -> Vec<f64> {
    let frames = samples.len() / from;
    let mut out = Vec::with_capacity(frames * to);
    for i in 0..frames {
        for ch in 0..to {
            out.push(if ch < from {
                samples[i * from + ch]
            } else {
                0.0
            });
        }
    }
    out
}

/// Layout-aware multichannel downmix to mono/stereo via core's `Downmixer`.
/// Returns `None` (so the caller can fall back) if the downmixer cannot be
/// built or the buffer is not frame-aligned.
fn downmix_multichannel(samples: &[f64], from: usize, to: usize) -> Option<Vec<f64>> {
    use crate::processor::{DownmixCoefficients, Downmixer};
    use audio_engine_core::ChannelLayout;

    let downmixer = Downmixer::new(
        ChannelLayout::from_count(from),
        ChannelLayout::from_count(to),
        DownmixCoefficients::default(),
    )
    .ok()?;

    let mut out = vec![0.0; downmixer.output_len(samples.len())];
    downmixer.process_into(samples, &mut out).ok()?;
    Some(out)
}

// ============================================================================
// LOCK-FREE DSP CONTEXT
// ============================================================================

/// Lock-free DSP context for audio callback
///
/// This structure manages DSP processing state. The DspChain and convolver
/// are owned by the audio callback closure (&mut), NOT shared via Mutex.
///
/// - DspChain: owned exclusively by callback closure (created once, moved in)
/// - ConvolverProcessor: owned by DspChain, updated via ArcSwapOption
/// - IR kernels: stored for rebuild on non-realtime path only
/// - Parameters: read atomically from shared AtomicXxxParams
///
/// # Architecture
///
/// ```text
/// Main Thread                    Audio Thread
///     |                              |
///     v                              v
/// LoudnessState.process_gain()
///                    |
///                    v
/// AtomicParams ───> DspChain.process() (owned &mut, no Mutex)
/// (non-blocking)     |
///                    v
///               [Volume → EQ → Saturation → Crossfeed → Convolver → DynamicLoudness → PeakLimiter]
///                    |
///                    v
///               resampler → NoiseShaper → output
/// ```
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

    /// Control handles of every live `ConvolverProcessor` built for this context
    /// (main chain, WASAPI chain, fallback chains, rebuilds). The core owns the
    /// wait-free publish/adopt/retire hand-off; the publisher clones the handle
    /// per chain, publishes merged kernels into every live control, and reclaims
    /// retired kernels here so the audio thread never frees one. An entry is
    /// removed only after its owning chain has actually been dropped, tracked by
    /// [`ConvolverChainLiveness`] rather than by probing core state. Only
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
    pub(super) fn from_params(
        eq_params: Arc<AtomicIirEqParams>,
        saturation_params: Arc<AtomicSaturationParams>,
        crossfeed_params: Arc<AtomicCrossfeedParams>,
        limiter_params: Arc<AtomicPeakLimiterParams>,
        volume_params: Arc<AtomicVolumeParams>,
        noise_shaper_params: Arc<AtomicNoiseShaperParams>,
        dynamic_loudness_params: Arc<AtomicDynamicLoudnessParams>,
    ) -> Self {
        Self {
            eq_params,
            eq_preamp_params: Arc::new(crate::eq_preamp::AtomicEqPreampParams::new()),
            saturation_params,
            crossfeed_params,
            limiter_params,
            volume_params,
            noise_shaper_params,
            dynamic_loudness_params,
            convolver_controls: parking_lot::Mutex::new(Vec::new()),
            eq_transition: parking_lot::Mutex::new(EqTransition::default()),
            convolver_enabled: AtomicBool::new(false),
            convolver_published_rate_hz: AtomicU32::new(0),
            external_ir_kernel: parking_lot::Mutex::new(None),
            fir_ir_kernel: parking_lot::Mutex::new(None),
            merged_ir_kernel: parking_lot::Mutex::new(None),
        }
    }

    /// Build a DSP chain plus the convolver registration that owns its kernel
    /// hand-off. The caller must register it with
    /// [`Self::register_convolver_control`] so published kernels reach this chain
    /// and its retired kernels are reclaimed off the audio thread.
    #[allow(clippy::too_many_arguments)]
    pub fn build_dsp_chain(
        channels: usize,
        sample_rate: u32,
        eq_params: Arc<AtomicIirEqParams>,
        saturation_params: Arc<AtomicSaturationParams>,
        crossfeed_params: Arc<AtomicCrossfeedParams>,
        limiter_params: Arc<AtomicPeakLimiterParams>,
        volume_params: Arc<AtomicVolumeParams>,
        noise_shaper_params: Arc<AtomicNoiseShaperParams>,
        dynamic_loudness_params: Arc<AtomicDynamicLoudnessParams>,
        dynamic_loudness_telemetry: Arc<AtomicDynamicLoudnessTelemetry>,
        convolver_enabled: bool,
    ) -> Result<(DspChain, ConvolverChainRegistration), String> {
        Self::build_dsp_chain_with_eq_preamp(
            channels,
            sample_rate,
            eq_params,
            saturation_params,
            crossfeed_params,
            limiter_params,
            volume_params,
            noise_shaper_params,
            dynamic_loudness_params,
            dynamic_loudness_telemetry,
            convolver_enabled,
            Arc::new(crate::eq_preamp::AtomicEqPreampParams::new()),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_dsp_chain_with_eq_preamp(
        channels: usize,
        sample_rate: u32,
        eq_params: Arc<AtomicIirEqParams>,
        saturation_params: Arc<AtomicSaturationParams>,
        crossfeed_params: Arc<AtomicCrossfeedParams>,
        limiter_params: Arc<AtomicPeakLimiterParams>,
        volume_params: Arc<AtomicVolumeParams>,
        _noise_shaper_params: Arc<AtomicNoiseShaperParams>,
        dynamic_loudness_params: Arc<AtomicDynamicLoudnessParams>,
        dynamic_loudness_telemetry: Arc<AtomicDynamicLoudnessTelemetry>,
        convolver_enabled: bool,
        eq_preamp_params: Arc<crate::eq_preamp::AtomicEqPreampParams>,
    ) -> Result<(DspChain, ConvolverChainRegistration), String> {
        // Stage order follows audio-engine-core's canonical output chain
        // (`canonical_output_stage_descriptors`): Volume → EQ → Saturation →
        // Crossfeed → Convolver → DynamicLoudness → PeakLimiter. NoiseShaper is
        // intentionally NOT added here: the realtime path applies it separately
        // after resampling (at the output rate) via `final_noise_shaper`, so it
        // must not also live inside the source-rate DSP chain.
        let sample_rate_f64 = sample_rate as f64;
        let convolver_control = ConvolverControl::new(convolver_enabled);
        let eq_gate = Arc::new(EqGate::new());
        let eq_kind = Arc::new(crate::processor::AtomicEqKind::new());
        let mut chain = DspChain::with_capacity(8, sample_rate)
            .map_err(|error| format!("Failed to create DSP chain: {error}"))?;
        chain
            .add(VolumeProcessor::new(volume_params))
            .map_err(|error| format!("Failed to add volume stage: {error}"))?;
        chain
            .add(GatedEqPreamp::new(
                eq_preamp_params,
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
                eq_params,
                // Only this chain's preamp boundary writes the selector.
                eq_kind,
            ))
            .map_err(|error| format!("Failed to add EQ stage: {error}"))?;
        chain
            .add(SaturationProcessor::new(channels, saturation_params))
            .map_err(|error| format!("Failed to add saturation stage: {error}"))?;
        chain
            .add(CrossfeedProcessor::new(sample_rate_f64, crossfeed_params))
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
                    dynamic_loudness_params,
                    dynamic_loudness_telemetry,
                )
                .map_err(|error| format!("Failed to create dynamic loudness stage: {error}"))?,
            )
            .map_err(|error| format!("Failed to add dynamic loudness stage: {error}"))?;
        chain
            .add(
                PeakLimiterProcessor::new(channels, sample_rate, limiter_params)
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

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        channels: usize,
        sample_rate: u32,
        eq_params: Arc<AtomicIirEqParams>,
        saturation_params: Arc<AtomicSaturationParams>,
        crossfeed_params: Arc<AtomicCrossfeedParams>,
        limiter_params: Arc<AtomicPeakLimiterParams>,
        volume_params: Arc<AtomicVolumeParams>,
        noise_shaper_params: Arc<AtomicNoiseShaperParams>,
        dynamic_loudness_params: Arc<AtomicDynamicLoudnessParams>,
        dynamic_loudness_telemetry: Arc<AtomicDynamicLoudnessTelemetry>,
    ) -> Result<(Self, DspChain), String> {
        let ctx = Self::from_params(
            eq_params,
            saturation_params,
            crossfeed_params,
            limiter_params,
            volume_params,
            noise_shaper_params,
            dynamic_loudness_params,
        );
        let (chain, registration) = Self::build_dsp_chain_with_eq_preamp(
            channels,
            sample_rate,
            Arc::clone(&ctx.eq_params),
            Arc::clone(&ctx.saturation_params),
            Arc::clone(&ctx.crossfeed_params),
            Arc::clone(&ctx.limiter_params),
            Arc::clone(&ctx.volume_params),
            Arc::clone(&ctx.noise_shaper_params),
            Arc::clone(&ctx.dynamic_loudness_params),
            dynamic_loudness_telemetry,
            false,
            Arc::clone(&ctx.eq_preamp_params),
        )?;
        ctx.register_convolver_control(registration, sample_rate);
        Ok((ctx, chain))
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

    #[allow(clippy::too_many_arguments)]
    pub(super) fn begin_eq_transition(
        &self,
        request_id: u64,
        ir_data: Option<Vec<f64>>,
        channels: usize,
        gains: [f64; 10],
        iir_enabled: bool,
        preamp_gain: f32,
        runtime: &super::settings_runtime::RuntimeSettingsState,
    ) {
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

/// Output-domain noise shaper plus the lock-free parameter handle used to read
/// its enabled state.
///
/// `audio-engine-core` 1.0 removed `NoiseShaperProcessor::refresh_is_enabled()`:
/// the adapter now syncs its snapshot inside `process`. The callback still has
/// to pick an output path before processing, so it reads the same lock-free
/// parameter source the adapter will observe. Reading an atomic snapshot is
/// allocation-free and lock-free, so it is safe on the audio thread.
pub struct FinalNoiseShaper {
    processor: NoiseShaperProcessor,
    params: Arc<AtomicNoiseShaperParams>,
}

impl FinalNoiseShaper {
    /// Build the output-domain shaper for `channels` at `sample_rate_hz`.
    pub fn new(
        channels: usize,
        sample_rate_hz: u32,
        params: Arc<AtomicNoiseShaperParams>,
    ) -> Result<Self, String> {
        let processor = NoiseShaperProcessor::new(channels, sample_rate_hz, Arc::clone(&params))
            .map_err(|error| format!("Failed to create output noise shaper: {error}"))?;
        Ok(Self { processor, params })
    }

    pub fn reset(&mut self) -> Result<(), crate::processor::ProcessError> {
        self.processor.reset()
    }

    /// Read the control-plane enabled state the adapter will observe.
    pub fn is_enabled(&self) -> bool {
        self.params.is_enabled()
    }

    /// Apply output-domain shaping in place over one complete interleaved block.
    pub fn process_in_place(
        &mut self,
        samples: &mut [f64],
        channels: usize,
    ) -> Result<(), crate::processor::ProcessError> {
        let block = AudioBlockMut::new(samples, channels)?;
        let _ = process_checked(&mut self.processor, ProcessBuffers::in_place(block))?;
        Ok(())
    }
}
/// Resample one processed source chunk into the preallocated leftover buffer.
///
/// `audio-engine-core` 1.0 requires caller-owned output storage, so the render
/// loop reuses `scratch.resample_leftover` as that storage: the loop always
/// drains and clears it first, and its capacity is reserved off the realtime
/// thread by [`CallbackScratch::reserve_resample_leftover`]. Growing back to the
/// existing capacity and truncating afterwards therefore neither allocates nor
/// frees inside the callback.
///
/// Returns the number of interleaved output samples now held in `leftover`.
fn resample_chunk_into_leftover(
    resampler: &mut StreamingResampler,
    input: &[f64],
    leftover: &mut Vec<f64>,
    channels: usize,
) -> Result<usize, crate::processor::ProcessError> {
    let capacity = leftover.capacity();
    leftover.clear();
    leftover.resize(capacity, 0.0);
    let produced = resample_stream::resample_into(resampler, input, leftover, channels)?;
    leftover.truncate(produced);
    Ok(produced)
}

fn output_sample_rate(shared: &SharedState, resampler: &Option<StreamingResampler>) -> u32 {
    resampler
        .as_ref()
        .map(|rs| rs.to_rate())
        .unwrap_or_else(|| shared.sample_rate.load(Ordering::Relaxed).max(1) as u32)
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

// ============================================================================
// AUDIO CALLBACK
// ============================================================================

/// Consume the lock-free seek-request slot at the top of a callback
/// invocation (M1 fix).
///
/// Requesters ([`SharedState::request_seek_to_frame`]) store the target frame
/// (`Release`) and then bump `seek_slot_serial` (`AcqRel`); the `Acquire`
/// serial load here therefore guarantees the target read below is at least as
/// new as the request that bumped the observed serial. Consumption re-stores
/// the target into `position_frames` so this invocation starts from the
/// authoritative frame even if a non-slot legacy writer or an older build's
/// stale callback publish disturbed the requester's immediate UI store.
///
/// Setting `dsp_reset_pending` makes the DSP/resampler state reset part of
/// seek consumption itself (m3 fix): `reset_dsp_state_if_requested` runs
/// right after this in the same invocation and resets the chain, noise
/// shaper, and resampler, and clears `scratch.resample_leftover`, so no
/// pre-seek audio leaks across the discontinuity.
///
/// Returns the serial observed for this invocation; every later
/// `position_frames` publish in the same invocation must re-check it via
/// [`publish_callback_position`]. Atomics only: no lock, no allocation.
fn consume_pending_seek_slot(shared: &SharedState) -> u64 {
    let (serial, consumed) = shared.playback_clock.consume_pending_seek();
    if consumed {
        shared.dsp_reset_pending.store(true, Ordering::Release);
    }
    serial
}

/// Publish a callback-derived `position_frames` value unless a fresh seek
/// request landed after `observed_serial` was read at the top of this
/// invocation (M1 fix). On a serial mismatch the publish is refused: the
/// seek target must remain authoritative, and the callback picks the new
/// target up at its next invocation via [`consume_pending_seek_slot`]. A
/// second post-store check closes the tiny check/store window by immediately
/// restoring the seek target if the serial changed after the pre-store check.
///
/// Returns whether the position was published; callers must also skip their
/// render-clock span publication when this returns `false` so the
/// interpolated position display cannot run past a refused publish.
#[inline]
fn publish_callback_position(shared: &SharedState, new_pos: u64, observed_serial: u64) -> bool {
    publish_callback_position_after_precheck(shared, new_pos, observed_serial, || {})
}

#[inline]
fn publish_callback_position_after_precheck(
    shared: &SharedState,
    new_pos: u64,
    observed_serial: u64,
    after_precheck: impl FnOnce(),
) -> bool {
    if !shared
        .playback_clock
        .publish_callback_position_after_precheck(new_pos, observed_serial, after_precheck)
    {
        return false;
    }
    shared.mark_first_position_advanced_after_play();
    true
}

fn rebuild_dsp_chain_if_requested(
    shared: &SharedState,
    dsp_chain: &mut DspChain,
    final_noise_shaper: Option<&mut FinalNoiseShaper>,
    resampler: &Option<StreamingResampler>,
) {
    if shared
        .dsp_needs_rebuild
        .compare_exchange(true, false, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    if let Some(new_chain) = shared.pending_dsp_chain.pop() {
        // Swap the old chain out and offload its drop: freeing a DspChain (and its
        // processors' buffers) on the audio thread would hit the allocator.
        let retired_chain = std::mem::replace(dsp_chain, new_chain);
        shared.retire_audio_resource(RetiredAudioResource::Chain(retired_chain));
    } else {
        // The audio thread must never panic (error-handling.md): a rejected rate
        // or a stage-level failure leaves the previous chain state in place and
        // is recorded as a DSP error for the diagnostics plane.
        let new_sr = shared.sample_rate.load(Ordering::Relaxed).max(1) as u32;
        if dsp_chain.set_sample_rate(new_sr).is_err() || dsp_chain.reset().is_err() {
            shared.mark_dsp_stage_error();
        }
    }

    if let Some(noise_shaper) = final_noise_shaper {
        let output_rate = output_sample_rate(shared, resampler);
        if noise_shaper.processor.set_sample_rate(output_rate).is_err()
            || noise_shaper.processor.reset().is_err()
        {
            shared.mark_dsp_stage_error();
        }
    }
}

fn reset_dsp_state_if_requested(
    shared: &SharedState,
    dsp_chain: &mut DspChain,
    final_noise_shaper: Option<&mut FinalNoiseShaper>,
    resampler: &mut Option<StreamingResampler>,
    scratch: &mut CallbackScratch,
) {
    if shared
        .dsp_reset_pending
        .compare_exchange(true, false, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    if dsp_chain.reset().is_err() {
        shared.mark_dsp_stage_error();
    }
    if let Some(noise_shaper) = final_noise_shaper {
        if noise_shaper.processor.reset().is_err() {
            shared.mark_dsp_stage_error();
        }
    }
    if let Some(ref mut rs) = resampler {
        if rs.reset().is_err() {
            shared.mark_dsp_stage_error();
        }
    }
    clear_streaming_scratch(shared, scratch);
}

fn request_gapless_preload_if_needed(shared: &SharedState, total: usize, current_pos: usize) {
    // Signal preload early enough to allow full decode + optional resampling
    // before EOF. Five seconds also covers slower remote streams.
    // Works for both engines: legacy preload consumes `pending_ready`,
    // streaming-v2 preload consumes `streaming_pending_ready`.
    let sr = shared.sample_rate.load(Ordering::Relaxed) as usize;
    let remaining_frames = total.saturating_sub(current_pos);
    if !shared.queue_preload_disabled.load(Ordering::Relaxed)
        && remaining_frames > 0
        && remaining_frames < sr * 5
        && !shared.pending_ready.load(Ordering::Relaxed)
        && !shared.streaming_pending_ready.load(Ordering::Acquire)
        && !shared.needs_preload.load(Ordering::Acquire)
        && !shared.preload_failed_for_load(shared.load_generation.load(Ordering::Acquire))
    {
        shared.needs_preload.store(true, Ordering::Release);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GaplessTransition {
    Activated,
    Waiting,
    Unavailable,
    Obsolete,
}

/// Swap in a gapless-preloaded v2 streaming session at the current track's
/// EOF, mirroring [`try_activate_pending_gapless`] for the windowed engine.
///
/// Protocol (single audio-callback thread):
/// 1. Validate the pending slot still belongs to the current load generation.
/// 2. Claim the pending RT exclusively, then replace the exact active RT that
///    reached EOF. A concurrent new load makes this callback obsolete.
/// 3. Publish the completion signal after the new RT and metadata. The control
///    thread retains a claimed producer until it sees that signal or abandon.
fn try_activate_pending_v2(
    shared: &SharedState,
    scratch: &mut CallbackScratch,
    current: &Arc<StreamingRtView>,
) -> GaplessTransition {
    scratch.pending_abandon_generation = 0;
    let pending_guard = shared.streaming_pending_v2_rt.load();
    let Some(pending_arc) = pending_guard.as_ref() else {
        let in_flight_generation = shared.preload_inflight_generation.load(Ordering::Acquire);
        return if shared.preload_in_progress() {
            scratch.pending_abandon_generation = in_flight_generation;
            GaplessTransition::Waiting
        } else {
            GaplessTransition::Unavailable
        };
    };
    let Some(identity) = pending_arc.pending_preload_identity() else {
        return GaplessTransition::Unavailable;
    };
    scratch.pending_abandon_generation = identity.preload_generation;
    if identity.load_generation != shared.load_generation.load(Ordering::Acquire)
        || identity.preload_generation != shared.preload_generation.load(Ordering::Acquire)
        || identity.queue_entry_id != shared.pending_queue_entry_id()
        || shared.streaming_pending_generation.load(Ordering::Acquire) != identity.load_generation
    {
        return GaplessTransition::Unavailable;
    }
    use super::streaming::rt_view::StreamingDecodeState;
    match pending_arc.producer().decode_state {
        StreamingDecodeState::Loading | StreamingDecodeState::Inactive => {
            return GaplessTransition::Waiting
        }
        StreamingDecodeState::Ready | StreamingDecodeState::EndOfStream => {}
        StreamingDecodeState::Failed => return GaplessTransition::Unavailable,
    }
    if scratch
        .stretch
        .as_ref()
        .is_some_and(|stretch| !stretch.successor_ready(Arc::as_ptr(pending_arc) as usize))
    {
        return GaplessTransition::Waiting;
    }
    if !shared.claim_staged_preload() {
        return GaplessTransition::Unavailable;
    }
    let pending = Arc::clone(pending_arc);
    // The audio thread's session teardown competes for this exact slot.
    let removed = shared
        .streaming_pending_v2_rt
        .compare_and_swap(&*pending_guard, None);
    let claimed = removed.as_ref().is_some_and(|rt| Arc::ptr_eq(rt, &pending));
    drop(removed);
    drop(pending_guard);
    if !claimed {
        shared.unclaim_staged_preload();
        shared.retire_audio_resource(RetiredAudioResource::StreamingRtView(pending));
        return GaplessTransition::Obsolete;
    }
    let next_frames = shared
        .streaming_pending_total_frames
        .load(Ordering::Acquire);
    let next_channels = shared.streaming_pending_channels.load(Ordering::Acquire);

    let expected = Some(Arc::clone(current));
    let displaced = shared
        .streaming_v2_rt
        .compare_and_swap(&expected, Some(Arc::clone(&pending)));
    let activated = displaced
        .as_ref()
        .is_some_and(|rt| Arc::ptr_eq(rt, current));
    drop(displaced);
    if !activated {
        shared.unclaim_staged_preload();
        shared.retire_audio_resource(RetiredAudioResource::StreamingRtView(pending));
        return GaplessTransition::Obsolete;
    }
    shared.retire_audio_resource(RetiredAudioResource::StreamingRtView(Arc::clone(current)));
    // The control thread retains the claimed producer until this completion signal.
    shared.gapless_swap_pending.store(true, Ordering::Release);
    shared
        .streaming_pending_ready
        .store(false, Ordering::Release);

    shared.total_frames.store(next_frames, Ordering::Release);
    shared.channels.store(next_channels, Ordering::Release);
    shared.needs_preload.store(false, Ordering::Relaxed);
    shared.pending_ready.store(false, Ordering::Relaxed);
    shared.event_flags.fetch_or(
        EVENT_TRACK_CHANGED | EVENT_NEEDS_PRELOAD_RESET,
        Ordering::Release,
    );

    // Same-format tracks share the running DSP and resampler history. The
    // output stage continues filling the current device buffer after swapping.
    // The promoted preload session carries the SAME generation as the
    // displaced active session (both derive from load_generation), so the
    // window cache's generation check would keep rendering from the OLD
    // track's window. Drop the reader here; the next frame rebinds to the
    // promoted rt's window (refresh rebinds when the reader is absent).
    scratch.callback_window.retire_reader(|window| {
        shared.retire_audio_resource(RetiredAudioResource::Window(window));
    });
    scratch.window_seek_serial = 0;
    shared
        .preload_inflight_generation
        .store(0, Ordering::Release);
    shared
        .streaming_swap_requested
        .store(true, Ordering::Release);
    scratch.pending_abandon_generation = 0;
    GaplessTransition::Activated
}

fn try_activate_pending_gapless(
    shared: &SharedState,
    loudness_state: &Arc<AtomicLoudnessState>,
) -> bool {
    if !shared.pending_ready.load(Ordering::Acquire) || !shared.claim_staged_preload() {
        return false;
    }

    let Some(next) = shared.pending_buffer.swap(None) else {
        shared.unclaim_staged_preload();
        return false;
    };
    let next_reservation = shared.pending_buffer_reservation.swap(None);

    let next_frames = shared.pending_total_frames.load(Ordering::Relaxed);
    let next_sr = shared.pending_sample_rate.load(Ordering::Relaxed);
    let next_ch = shared.pending_channels.load(Ordering::Relaxed);
    let pending_gain_db = f64::from_bits(shared.pending_target_gain_db.load(Ordering::Relaxed));

    // Offload the outgoing buffer's drop to the command loop; freeing a large
    // decoded `Vec<f64>` on the audio thread would hit the allocator.
    let retired_buffer = shared.audio_buffer.swap(next);
    let retired_reservation = shared.audio_buffer_reservation.swap(next_reservation);
    shared.retire_audio_resource(RetiredAudioResource::Buffer {
        samples: retired_buffer,
        reservation: retired_reservation,
    });
    shared.total_frames.store(next_frames, Ordering::Relaxed);
    shared.sample_rate.store(next_sr, Ordering::Relaxed);
    shared.channels.store(next_ch, Ordering::Relaxed);
    // Route the track-boundary position reset through the seek slot: this
    // supersedes any not-yet-consumed seek request that targeted the outgoing
    // track, so it can never be applied to the new one. Atomics only — safe on
    // the audio thread.

    // Metadata still belongs to the promoted buffer until off-RT publication.
    shared.gapless_swap_pending.store(true, Ordering::Release);
    shared.pending_ready.store(false, Ordering::Release);
    shared.needs_preload.store(false, Ordering::Relaxed);

    shared.event_flags.fetch_or(
        EVENT_TRACK_CHANGED | EVENT_NEEDS_PRELOAD_RESET,
        Ordering::Release,
    );

    loudness_state.set_target_gain(pending_gain_db);
    shared
        .preload_inflight_generation
        .store(0, Ordering::Release);
    true
}

#[allow(clippy::too_many_arguments)]
fn render_audio_output(
    data: &mut [f32],
    shared: &SharedState,
    dsp_chain: &mut DspChain,
    loudness_state: &Arc<AtomicLoudnessState>,
    channels: usize,
    resampler: &mut Option<StreamingResampler>,
    scratch: &mut CallbackScratch,
    output_path: OutputPath,
    current_pos: &mut usize,
    mut observed_seek_serial: u64,
    streaming: bool,
) -> usize {
    let output_len = data.len();
    let mut samples_written = 0;
    let mut natural_eof = false;
    let mut swapped = false;
    let mut v2_rt = shared
        .streaming_v2_enabled
        .load(Ordering::Acquire)
        .then(|| shared.streaming_v2_rt.load());
    if let Some(rt) = v2_rt.as_ref().and_then(|guard| guard.as_ref()) {
        refresh_streaming_scratch_generation(shared, scratch, resampler, rt.identity().generation);
        if consume_window_seek(shared, rt, scratch, current_pos) {
            if dsp_chain.reset().is_err() {
                shared.mark_dsp_stage_error();
            }
            if let Some(resampler) = resampler.as_mut() {
                if resampler.reset().is_err() {
                    shared.mark_dsp_stage_error();
                }
            }
            scratch.clear_resample_leftover();
            scratch.resample_clock.reset();
        }
    }

    if output_path.uses_final_buffer() && scratch.final_output.len() < output_len {
        scratch.final_output.resize(output_len, 0.0);
    }

    if output_path.uses_resampler()
        && scratch.resample_leftover_pos < scratch.resample_leftover.len()
    {
        let available = scratch.resample_leftover.len() - scratch.resample_leftover_pos;
        let take = available.min(output_len);
        let start = scratch.resample_leftover_pos;
        let end = start + take;
        if matches!(output_path, OutputPath::ResamplerOnly) {
            for (dst, src) in data[..take]
                .iter_mut()
                .zip(scratch.resample_leftover[start..end].iter())
            {
                *dst = *src as f32;
            }
        } else {
            for (dst, src) in scratch.final_output[..take]
                .iter_mut()
                .zip(scratch.resample_leftover[start..end].iter())
            {
                *dst = *src;
            }
        }
        scratch.resample_leftover_pos += take;
        scratch.resample_clock.consume(shared, take / channels);
        if scratch.resample_leftover_pos >= scratch.resample_leftover.len() {
            scratch.clear_resample_leftover();
        }
        samples_written = take;
    }

    while samples_written < output_len {
        // A manual next asks for the ready v2 preload to become the current
        // track without waiting for EOF. This reuses exactly the swap the
        // natural boundary performs below, including the window-reader
        // retirement and the track-boundary position reset; a second swap
        // protocol here would be a second chance to get those two wrong.
        if streaming && !swapped && shared.streaming_promote_requested.load(Ordering::Acquire) {
            shared
                .manual_next_promote_seen_count
                .fetch_add(1, Ordering::Relaxed);
            // The request is armed from the control thread, so its generation is
            // the only thing tying it to a track. A request that outlived its load
            // must be dropped rather than allowed to swap a stale session.
            if shared.streaming_promote_generation.load(Ordering::Acquire)
                != shared.load_generation.load(Ordering::Acquire)
            {
                shared
                    .manual_next_promote_abandoned_count
                    .fetch_add(1, Ordering::Relaxed);
                shared
                    .streaming_promote_outcome
                    .store(OUTCOME_ABANDONED, Ordering::Release);
                shared
                    .streaming_promote_requested
                    .store(false, Ordering::Release);
                continue;
            }
            let transition = v2_rt
                .as_ref()
                .and_then(|guard| guard.as_ref())
                .map_or(GaplessTransition::Unavailable, |rt| {
                    try_activate_pending_v2(shared, scratch, rt)
                });
            match transition {
                GaplessTransition::Activated => {
                    observed_seek_serial = shared.begin_gapless_track(|| {});
                    *current_pos = 0;
                    scratch.gapless_wait_frames = 0;
                    swapped = true;
                    shared
                        .manual_next_promote_activated_count
                        .fetch_add(1, Ordering::Relaxed);
                    shared
                        .streaming_promote_outcome
                        .store(OUTCOME_ACTIVATED, Ordering::Release);
                    shared
                        .streaming_promote_requested
                        .store(false, Ordering::Release);
                    v2_rt = Some(shared.streaming_v2_rt.load());
                    continue;
                }
                GaplessTransition::Waiting => {
                    // The producer has not published a renderable window yet.
                    // Leave the request pending; the requester's own bounded
                    // wait decides when to give up and load cold.
                    shared
                        .manual_next_promote_waiting_count
                        .fetch_add(1, Ordering::Relaxed);
                }
                GaplessTransition::Unavailable | GaplessTransition::Obsolete => {
                    shared
                        .manual_next_promote_abandoned_count
                        .fetch_add(1, Ordering::Relaxed);
                    shared
                        .streaming_promote_outcome
                        .store(OUTCOME_ABANDONED, Ordering::Release);
                    shared
                        .streaming_promote_requested
                        .store(false, Ordering::Release);
                }
            }
        }

        let frames_needed_out = (output_len - samples_written) / channels;
        if frames_needed_out == 0 {
            break;
        }

        let source_frames_needed = if let Some(rs) = resampler.as_ref() {
            resample_stream::input_frames_for_output_frames(rs, frames_needed_out)
                .clamp(MIN_RESAMPLE_SOURCE_FRAMES, AUDIO_PROCESS_BUFFER_FRAMES)
        } else {
            frames_needed_out
        };
        let max_frames_from_capacity = scratch.process_buffer.capacity() / channels;
        let mut frames_to_read = source_frames_needed.min(max_frames_from_capacity);
        if let Some(stretch) = scratch.stretch.as_mut() {
            stretch.sync(shared, *current_pos as u64);
            if !stretch.active() {
                frames_to_read = stretch.direct_limit(*current_pos as u64, frames_to_read);
            }
        }
        let delivery =
            if let Some(stretch) = scratch.stretch.as_mut().filter(|stretch| stretch.active()) {
                scratch
                    .process_buffer
                    .resize(frames_to_read * channels, 0.0);
                let delivery = stretch.read(&mut scratch.process_buffer);
                scratch
                    .process_buffer
                    .truncate(delivery.span.frames * channels);
                stretch.leave_unity(delivery);
                Some(delivery)
            } else {
                None
            };
        let frames_read = if let Some(delivery) = delivery {
            delivery.span.frames
        } else if !streaming {
            let buffer = shared.audio_buffer.load();
            let end =
                (shared.total_frames.load(Ordering::Acquire) as usize).min(buffer.len() / channels);
            let take = frames_to_read.min(end.saturating_sub(*current_pos));
            scratch.process_buffer.clear();
            scratch.process_buffer.extend_from_slice(
                &buffer[(*current_pos).min(end) * channels
                    ..((*current_pos).min(end) + take) * channels],
            );
            take
        } else if let Some(rt) = v2_rt.as_ref().and_then(|guard| guard.as_ref()) {
            let producer = rt.producer();
            let available_frames = producer
                .produced_end_frame
                .saturating_sub(*current_pos as u64)
                .min(usize::MAX as u64) as usize;
            let bounded_frames = frames_to_read.min(available_frames);
            if bounded_frames == 0 {
                scratch.process_buffer.clear();
                0
            } else {
                fill_callback_window_process_buffer(
                    shared,
                    rt,
                    scratch,
                    *current_pos as u64,
                    channels,
                    bounded_frames,
                )
                .rendered_frames
            }
        } else {
            scratch.process_buffer.clear();
            0
        };

        if frames_read == 0 {
            let v2_producer = v2_rt
                .as_ref()
                .and_then(|guard| guard.as_ref())
                .map(|rt| rt.producer());
            let identity_active = v2_rt
                .as_ref()
                .and_then(|rt| rt.as_ref())
                .is_some_and(|rt| rt.identity().active);
            let seek_applied = v2_rt.as_ref().and_then(|rt| rt.as_ref()).is_none_or(|rt| {
                rt.seek_request()
                    .is_none_or(|request| request.serial == scratch.window_seek_serial)
            });
            let at_eof = delivery.map_or(
                !streaming
                    || (identity_active
                        && seek_applied
                        && v2_producer.is_some_and(|producer| {
                            producer.decode_state
                                == super::streaming::rt_view::StreamingDecodeState::EndOfStream
                                && (*current_pos as u64) >= producer.produced_end_frame
                        })),
                |delivery| delivery.span.eof,
            );
            if at_eof {
                let transition = if swapped {
                    GaplessTransition::Unavailable
                } else if streaming {
                    v2_rt
                        .as_ref()
                        .and_then(|rt| rt.as_ref())
                        .map_or(GaplessTransition::Unavailable, |rt| {
                            try_activate_pending_v2(shared, scratch, rt)
                        })
                } else if scratch.stretch.as_ref().is_some_and(|stretch| {
                    shared.pending_buffer.load().as_ref().is_some_and(|buffer| {
                        !stretch.successor_ready(Arc::as_ptr(buffer) as usize)
                    })
                }) {
                    GaplessTransition::Waiting
                } else if try_activate_pending_gapless(shared, loudness_state) {
                    GaplessTransition::Activated
                } else if shared.preload_in_progress() {
                    GaplessTransition::Waiting
                } else {
                    GaplessTransition::Unavailable
                };
                if transition == GaplessTransition::Activated {
                    // Consume the boundary position change immediately; it must
                    // not schedule another DSP reset on the next callback.
                    observed_seek_serial = shared.begin_gapless_track(|| {});
                    *current_pos = 0;
                    scratch.gapless_wait_frames = 0;
                    swapped = true;
                    if streaming {
                        v2_rt = Some(shared.streaming_v2_rt.load());
                    }
                    continue;
                }
                if transition == GaplessTransition::Obsolete {
                    // A new load owns transport state. Silence only this old callback.
                    natural_eof = true;
                    break;
                }
                if transition == GaplessTransition::Waiting {
                    scratch.gapless_wait_frames = scratch
                        .gapless_wait_frames
                        .saturating_add((output_len / channels) as u64);
                    let limit = shared.sample_rate.load(Ordering::Relaxed).max(1) * 5;
                    if scratch.gapless_wait_frames < limit {
                        break;
                    }
                }
                natural_eof = true;
                if let Some(rs) = resampler
                    .as_mut()
                    .filter(|_| !scratch.resample_clock.finished)
                {
                    let capacity = scratch.resample_leftover.capacity();
                    scratch.resample_leftover.resize(capacity, 0.0);
                    match resample_stream::drain_into(rs, &mut scratch.resample_leftover, channels)
                    {
                        Ok((produced, finished)) => {
                            scratch.resample_leftover.truncate(produced);
                            scratch.resample_clock.finished = finished;
                            let take = produced.min(output_len - samples_written);
                            for index in 0..take {
                                if output_path.uses_final_buffer() {
                                    scratch.final_output[samples_written + index] =
                                        scratch.resample_leftover[index];
                                } else {
                                    data[samples_written + index] =
                                        scratch.resample_leftover[index] as f32;
                                }
                            }
                            samples_written += take;
                            scratch.resample_leftover_pos = take;
                            scratch.resample_clock.consume(shared, take / channels);
                            if take < produced || !finished {
                                break;
                            }
                        }
                        Err(_) => {
                            shared.mark_dsp_stage_error();
                            scratch.resample_clock.finished = true;
                        }
                    }
                }
                scratch.gapless_wait_frames = 0;
                if shared.state.load() == PlayerState::Playing {
                    shared.state.store(PlayerState::Stopped);
                    shared.playback_end_count.fetch_add(1, Ordering::AcqRel);
                    shared
                        .event_flags
                        .fetch_or(EVENT_TRACK_EOF, Ordering::Release);
                }
                if streaming && scratch.pending_abandon_generation != 0 {
                    shared
                        .streaming_pending_abandon_generation
                        .fetch_max(scratch.pending_abandon_generation, Ordering::AcqRel);
                }
            } else if !shared.is_loading.load(Ordering::Acquire) {
                let silence_frames = ((output_len - samples_written) / channels) as u64;
                shared.audio_underrun_count.fetch_add(1, Ordering::Relaxed);
                shared
                    .audio_underrun_silence_frames
                    .fetch_add(silence_frames, Ordering::Relaxed);
            }
            break;
        }

        let rendered_start =
            delivery.map_or(*current_pos as f64, |delivery| delivery.span.source_start);
        let rendered_end = delivery.map_or((*current_pos + frames_read) as f64, |delivery| {
            delivery.span.source_end
        });
        let rendered_start_frame = rendered_start.round() as u64;
        *current_pos = rendered_end.round() as usize;
        if let Some(delivery) = delivery.filter(|_| resampler.is_none()) {
            shared.stretch.publish(delivery.controls, delivery.speed);
        }
        if let Some(rt) = v2_rt.as_ref().and_then(|guard| guard.as_ref()) {
            rt.publish_render_cursor(*current_pos as u64);
        }
        let position_published =
            publish_callback_position(shared, *current_pos as u64, observed_seek_serial);

        let linear_gain = loudness_state.process_gain(frames_read);
        for sample in scratch.process_buffer.iter_mut() {
            *sample *= linear_gain;
        }
        if dsp_chain
            .process(&mut scratch.process_buffer, channels)
            .is_err()
        {
            shared.mark_dsp_stage_error();
        }

        if let Some(rs) = resampler.as_mut() {
            let desired = shared.stretch.desired();
            let (controls, rate) = delivery.map_or(
                (
                    if desired.bypass() {
                        desired
                    } else {
                        super::PlaybackSpeed::default()
                    },
                    1.,
                ),
                |delivery| (delivery.controls, delivery.speed),
            );
            if !scratch.resample_clock.push(
                rs,
                frames_read,
                rendered_start,
                rendered_end,
                controls,
                rate,
                observed_seek_serial,
            ) {
                shared.mark_dsp_stage_error();
                break;
            }
            let produced = match resample_chunk_into_leftover(
                rs,
                &scratch.process_buffer,
                &mut scratch.resample_leftover,
                channels,
            ) {
                Ok(produced) => produced,
                Err(_) => {
                    shared.mark_dsp_stage_error();
                    scratch.clear_resample_leftover();
                    break;
                }
            };

            let mut chunk_idx = 0;
            while samples_written < output_len && chunk_idx < produced {
                if matches!(output_path, OutputPath::ResamplerOnly) {
                    data[samples_written] = scratch.resample_leftover[chunk_idx] as f32;
                } else {
                    scratch.final_output[samples_written] = scratch.resample_leftover[chunk_idx];
                }
                samples_written += 1;
                chunk_idx += 1;
            }

            let rendered_output_frames = chunk_idx / channels;
            scratch
                .resample_clock
                .consume(shared, rendered_output_frames);

            if chunk_idx < produced {
                scratch.resample_leftover_pos = chunk_idx;
            } else {
                scratch.clear_resample_leftover();
            }
        } else {
            let take = scratch
                .process_buffer
                .len()
                .min(output_len - samples_written);
            if matches!(output_path, OutputPath::Direct) {
                for (dst, src) in data[samples_written..samples_written + take]
                    .iter_mut()
                    .zip(scratch.process_buffer[..take].iter())
                {
                    *dst = *src as f32;
                }
            } else {
                for (dst, src) in scratch.final_output[samples_written..samples_written + take]
                    .iter_mut()
                    .zip(scratch.process_buffer[..take].iter())
                {
                    *dst = *src;
                }
            }
            let rendered_output_frames = take / channels;
            if position_published && rendered_output_frames > 0 {
                shared.mark_render_clock_span(rendered_start_frame, rendered_end.round() as u64);
            }
            samples_written += take;
        }
    }

    if samples_written < output_len {
        let silence_frames = ((output_len - samples_written) / channels) as u64;
        if !natural_eof && !shared.is_loading.load(Ordering::Acquire) {
            if streaming {
                shared.mark_streaming_output_shortfall(silence_frames);
            } else {
                shared.mark_audio_buffer_output_shortfall(silence_frames);
            }
        }
        if output_path.uses_final_buffer() {
            scratch.final_output[samples_written..output_len].fill(0.0);
        } else {
            data[samples_written..output_len].fill(0.0);
        }
    }

    samples_written
}

fn publish_spectrum_batch(
    data: &[f32],
    spectrum_tx: &Sender<SpectrumBatch>,
    scratch: &mut CallbackScratch,
    channels: usize,
    samples_written: usize,
    shared: &SharedState,
    sample_rate: u32,
) {
    let sequence = scratch.spectrum_sequence;
    scratch.spectrum_sequence = sequence.wrapping_add((samples_written / channels.max(1)) as u64);
    if !shared.spectrum_wanted.load(Ordering::Acquire) || channels == 0 {
        return;
    }
    for (index, chunk) in data[..samples_written]
        .chunks(SPECTRUM_BATCH_CAPACITY * channels)
        .enumerate()
    {
        scratch.spectrum_batch.clear();
        scratch.spectrum_batch.sample_rate = sample_rate;
        scratch.spectrum_batch.sequence = sequence + (index * SPECTRUM_BATCH_CAPACITY) as u64;
        for frame in chunk.chunks_exact(channels) {
            scratch
                .spectrum_batch
                .push(frame.iter().map(|sample| f64::from(*sample)).sum::<f64>() / channels as f64);
        }
        let _ = spectrum_tx.try_send(scratch.spectrum_batch.clone());
    }
}

/// Main audio callback for cpal output stream (lock-free)
///
/// Zero-Mutex audio processing:
/// - `dsp_chain`: exclusively owned by this closure (&mut), no lock needed
/// - Parameters: read atomically from shared AtomicXxxParams
#[allow(clippy::too_many_arguments)]
pub fn audio_callback_lockfree(
    data: &mut [f32],
    shared: &SharedState,
    dsp_chain: &mut DspChain,
    mut final_noise_shaper: Option<&mut FinalNoiseShaper>,
    loudness_state: &Arc<AtomicLoudnessState>,
    spectrum_tx: &Sender<SpectrumBatch>,
    channels: usize,
    resampler: &mut Option<StreamingResampler>,
    scratch: &mut CallbackScratch,
) {
    // Consume any pending seek request BEFORE the DSP reset check: consumption
    // sets `dsp_reset_pending`, so the reset (including the resample-leftover
    // clear) is applied in this same invocation, ahead of any rendering.
    let observed_seek_serial = consume_pending_seek_slot(shared);
    // Shared output keeps delivering silent callbacks while paused. Resident
    // streaming seeks still need their normal identity/range validation and
    // acknowledgement; waiting for the rendering path leaves the clock frozen
    // until Play. Apply only the cursor here, then reset DSP before returning
    // silence. No samples are rendered or consumed by a paused seek.
    if shared.state.load() == PlayerState::Paused
        && shared.streaming_v2_enabled.load(Ordering::Acquire)
    {
        let rt = shared.streaming_v2_rt.load();
        if let Some(rt) = rt.as_ref() {
            refresh_streaming_scratch_generation(
                shared,
                scratch,
                resampler,
                rt.identity().generation,
            );
            let mut position = shared.position_frames().min(usize::MAX as u64) as usize;
            if consume_window_seek(shared, rt, scratch, &mut position) {
                shared.reset_render_clock(position as u64);
                shared.dsp_reset_pending.store(true, Ordering::Release);
            }
        }
    }
    rebuild_dsp_chain_if_requested(
        shared,
        dsp_chain,
        final_noise_shaper.as_deref_mut(),
        resampler,
    );
    reset_dsp_state_if_requested(
        shared,
        dsp_chain,
        final_noise_shaper.as_deref_mut(),
        resampler,
        scratch,
    );
    shared.mark_output_callback_activity();
    if shared.state.load() == PlayerState::Paused {
        if let Some(stretch) = scratch.stretch.as_mut() {
            stretch.sync(shared, shared.position_frames());
        }
    }

    // The shaper adapter now syncs its snapshot inside `process`, so the enabled
    // decision is read from the same lock-free parameter source it will observe.
    let shaper_enabled = final_noise_shaper
        .as_deref()
        .is_some_and(FinalNoiseShaper::is_enabled);
    let output_path = OutputPath::new(resampler.is_some(), shaper_enabled);

    if shared.state.load() != PlayerState::Playing {
        shared.mark_output_callback_silenced_inactive();
        data.fill(0.0);
        return;
    }
    if shared.is_loading.load(Ordering::Acquire) && !shared.streaming_active.load(Ordering::Acquire)
    {
        shared.mark_output_callback_silenced_loading();
        data.fill(0.0);
        return;
    }
    if shared
        .active_stream_source_sample_rate
        .load(Ordering::Acquire)
        != 0
        && !shared.active_output_stream_matches_current()
    {
        shared.mark_output_callback_silenced_stream_mismatch();
        data.fill(0.0);
        return;
    }
    shared.mark_first_callback_after_play();

    let total = shared.total_frames.load(Ordering::Relaxed) as usize;
    let mut current_pos = shared
        .playback_clock
        .callback
        .position_frames
        .load(Ordering::Relaxed) as usize;
    let streaming_active = shared.streaming_active.load(Ordering::Acquire);
    // Windowed-v2 playback also needs the gapless preload signal (its EOF swap
    // consumes `streaming_pending_ready`), so the 5s-before-end trigger runs
    // for both engines.
    let streaming_v2 = shared.streaming_v2_enabled.load(Ordering::Acquire);
    if !streaming_active || streaming_v2 {
        request_gapless_preload_if_needed(shared, total, current_pos);
    }

    let samples_written = render_audio_output(
        data,
        shared,
        dsp_chain,
        loudness_state,
        channels,
        resampler,
        scratch,
        output_path,
        &mut current_pos,
        observed_seek_serial,
        streaming_active,
    );

    let output_len = data.len();
    if output_path.uses_final_buffer() && output_len > 0 {
        if output_path.uses_shaper() {
            // `uses_shaper()` implies the shaper was present when `OutputPath` was
            // computed, but the audio thread must never panic (error-handling.md):
            // if it is somehow absent, skip shaping and emit the unshaped buffer.
            if let Some(noise_shaper) = final_noise_shaper {
                match AudioBlockMut::new(&mut scratch.final_output[..output_len], channels) {
                    Ok(block) => {
                        if process_checked(
                            &mut noise_shaper.processor,
                            ProcessBuffers::in_place(block),
                        )
                        .is_err()
                        {
                            shared.mark_dsp_stage_error();
                        }
                    }
                    Err(_) => shared.mark_dsp_stage_error(),
                }
            }
        }
        for (dst, src) in data
            .iter_mut()
            .zip(scratch.final_output[..output_len].iter())
        {
            *dst = *src as f32;
        }
    }

    let spectrum_rate = if resampler.is_some() {
        shared
            .active_stream_output_sample_rate
            .load(Ordering::Acquire)
    } else {
        shared.sample_rate.load(Ordering::Acquire)
    };
    publish_spectrum_batch(
        data,
        spectrum_tx,
        scratch,
        channels,
        samples_written,
        shared,
        spectrum_rate.max(1) as u32,
    );
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn render_streaming_audio_output(
    data: &mut [f32],
    shared: &SharedState,
    dsp_chain: &mut DspChain,
    loudness_state: &Arc<AtomicLoudnessState>,
    channels: usize,
    resampler: &mut Option<StreamingResampler>,
    scratch: &mut CallbackScratch,
    output_path: OutputPath,
    current_pos: &mut usize,
    observed_seek_serial: u64,
) -> usize {
    render_audio_output(
        data,
        shared,
        dsp_chain,
        loudness_state,
        channels,
        resampler,
        scratch,
        output_path,
        current_pos,
        observed_seek_serial,
        true,
    )
}

// ============================================================================
// TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::state::OUTCOME_PENDING;

    const TEST_CHANNELS: usize = 2;
    const TEST_SAMPLE_RATE: u32 = 44_100;
    const TEST_FRAMES: usize = 512;

    fn build_test_buffer(frames: usize, channels: usize) -> Vec<f64> {
        (0..frames * channels)
            .map(|sample| (sample as f64 % 17.0) / 17.0 - 0.5)
            .collect()
    }

    fn prepare_playing_shared(frames: usize, channels: usize) -> SharedState {
        let shared = SharedState::new();
        shared
            .audio_buffer
            .store(Arc::new(build_test_buffer(frames, channels)));
        shared.total_frames.store(frames as u64, Ordering::Relaxed);
        shared
            .sample_rate
            .store(TEST_SAMPLE_RATE as u64, Ordering::Relaxed);
        shared.channels.store(channels as u64, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);
        shared
    }

    #[test]
    fn radio_preload_gate_stays_quiet_until_normal_queue_playback_resumes() {
        let shared = prepare_playing_shared(100_000, TEST_CHANNELS);
        shared.queue_preload_disabled.store(true, Ordering::Release);
        for current in [90_000, 95_000, 99_000] {
            request_gapless_preload_if_needed(&shared, 100_000, current);
            assert!(!shared.needs_preload.load(Ordering::Acquire));
        }
        shared
            .queue_preload_disabled
            .store(false, Ordering::Release);
        request_gapless_preload_if_needed(&shared, 100_000, 99_000);
        assert!(shared.needs_preload.load(Ordering::Acquire));
    }

    #[test]
    fn failed_preload_suppresses_retries_only_for_its_load_generation() {
        let shared = prepare_playing_shared(100_000, TEST_CHANNELS);
        shared.load_generation.store(4, Ordering::Release);
        shared.preload_generation.store(9, Ordering::Release);
        shared.set_pending_queue_entry_id(Some(17));
        shared.report_preload_failure(4, 9, Some(17));

        request_gapless_preload_if_needed(&shared, 100_000, 90_000);
        assert!(!shared.needs_preload.load(Ordering::Acquire));

        shared.preload_generation.store(10, Ordering::Release);
        shared.set_pending_queue_entry_id(Some(18));
        request_gapless_preload_if_needed(&shared, 100_000, 90_000);
        assert!(shared.needs_preload.load(Ordering::Acquire));

        shared.load_generation.store(5, Ordering::Release);
        shared.needs_preload.store(false, Ordering::Release);
        request_gapless_preload_if_needed(&shared, 100_000, 90_000);
        assert!(shared.needs_preload.load(Ordering::Acquire));
    }

    fn run_capacity_probe(
        scratch: &mut CallbackScratch,
        use_resampler: bool,
        use_shaper: bool,
    ) -> CallbackScratchCapacities {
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
            &shared,
            &mut chain,
            Some(&mut final_noise_shaper),
            &loudness,
            &tx,
            TEST_CHANNELS,
            &mut resampler,
            scratch,
        );

        scratch.capacities()
    }

    fn assert_capacity_stable_after_warmup(use_resampler: bool, use_shaper: bool) {
        let mut scratch = CallbackScratch::new(TEST_CHANNELS);
        let warmed = run_capacity_probe(&mut scratch, use_resampler, use_shaper);
        let steady = run_capacity_probe(&mut scratch, use_resampler, use_shaper);

        assert_eq!(steady, warmed);
    }

    #[test]
    fn test_normalize_channels_mono_to_stereo() {
        let mono = vec![1.0, 2.0, 3.0];
        let stereo = normalize_channels(mono, 1, 2);
        assert_eq!(stereo, vec![1.0, 1.0, 2.0, 2.0, 3.0, 3.0]);
    }

    #[test]
    fn test_normalize_channels_stereo_to_mono() {
        let stereo = vec![1.0, 3.0, 2.0, 4.0];
        let mono = normalize_channels(stereo, 2, 1);
        assert_eq!(mono, vec![2.0, 3.0]); // (1+3)/2, (2+4)/2
    }

    #[test]
    fn normalize_channels_5_1_to_stereo_folds_center_and_surround() {
        // 5.1 layout order (from_count(6)): FL, FR, FC, LFE, RL, RR.
        // One frame with energy only in the center channel must reach BOTH
        // L and R (the old truncate path dropped FC/LFE/surround entirely).
        const INV_SQRT2: f64 = std::f64::consts::FRAC_1_SQRT_2;
        let frame = vec![0.0, 0.0, 1.0, 0.0, 0.0, 0.0]; // FC = 1.0
        let stereo = normalize_channels(frame, 6, 2);
        assert_eq!(stereo.len(), 2);
        // BS.775: center contributes INV_SQRT2 to each of L and R.
        assert!((stereo[0] - INV_SQRT2).abs() < 1e-9, "L = {}", stereo[0]);
        assert!((stereo[1] - INV_SQRT2).abs() < 1e-9, "R = {}", stereo[1]);
    }

    #[test]
    fn normalize_channels_5_1_surround_reaches_output() {
        // Surround channels (RL/RR) must not be discarded. Put energy only in
        // RL and confirm it lands in the left output.
        let frame = vec![0.0, 0.0, 0.0, 0.0, 1.0, 0.0]; // RL = 1.0
        let stereo = normalize_channels(frame, 6, 2);
        assert!(stereo[0].abs() > 1e-6, "rear-left should reach L output");
    }

    #[test]
    fn normalize_channels_multichannel_to_mono_frame_count() {
        // Two 5.1 frames → two mono samples (no dropped/extra frames).
        let two_frames = vec![0.1; 12];
        let mono = normalize_channels(two_frames, 6, 1);
        assert_eq!(mono.len(), 2);
    }

    #[test]
    fn callback_scratch_preallocates_hot_path_buffers() {
        let scratch = CallbackScratch::new(2);

        assert_eq!(
            scratch.process_buffer.len(),
            AUDIO_PROCESS_BUFFER_FRAMES * 2
        );
        assert_eq!(
            scratch.process_buffer.capacity(),
            AUDIO_PROCESS_BUFFER_FRAMES * 2
        );
        assert_eq!(
            scratch.resample_leftover.capacity(),
            AUDIO_RESAMPLE_BUFFER_FRAMES * 2
        );
        assert_eq!(
            scratch.final_output.capacity(),
            AUDIO_RESAMPLE_BUFFER_FRAMES * 2
        );
        assert_eq!(scratch.resample_leftover_pos, 0);
    }

    #[test]
    fn seek_slot_request_wins_over_concurrent_callback_position_publish() {
        // Deterministic M1 interleaving: the callback read the slot serial at
        // the top of its invocation, a seek request lands mid-render, and the
        // callback then tries to publish an incremented position derived from
        // its stale pre-seek read. The serial re-check must refuse the publish
        // so the seek's `position_frames` store survives.
        let shared = SharedState::new();
        shared
            .playback_clock
            .callback
            .position_frames
            .store(1_000, Ordering::Relaxed);
        let observed_serial = consume_pending_seek_slot(&shared);

        // Seek from another thread, after the callback's top-of-invocation read.
        shared.request_seek_to_frame(44_100);

        // Callback-derived publish computed from the stale pre-seek position.
        let published = publish_callback_position(&shared, 1_000 + 512, observed_serial);

        assert!(
            !published,
            "a publish after a fresh seek request must be refused"
        );
        assert_eq!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed),
            44_100,
            "the seek target must never be overwritten by a stale callback position"
        );

        // The next invocation consumes the seek and publishes from the target.
        let next_serial = consume_pending_seek_slot(&shared);
        assert_ne!(next_serial, observed_serial);
        assert_eq!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed),
            44_100
        );
        assert!(publish_callback_position(
            &shared,
            44_100 + 512,
            next_serial
        ));
        assert_eq!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed),
            44_100 + 512
        );
    }

    #[test]
    fn seek_slot_request_wins_if_it_lands_between_publish_check_and_store() {
        // Even after the pre-store serial check passes, a requester can land in
        // the tiny window before the callback stores its stale position. The
        // post-store check must repair that overwrite immediately.
        let shared = SharedState::new();
        shared
            .playback_clock
            .callback
            .position_frames
            .store(1_000, Ordering::Relaxed);
        let observed_serial = consume_pending_seek_slot(&shared);

        let published =
            publish_callback_position_after_precheck(&shared, 1_000 + 512, observed_serial, || {
                shared.request_seek_to_frame(44_100)
            });

        assert!(
            !published,
            "a publish raced by a fresh seek request must be refused"
        );
        assert_eq!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed),
            44_100,
            "the post-store serial check must immediately restore the seek target"
        );
    }

    #[test]
    fn seek_slot_consumption_requests_dsp_reset_and_repairs_position() {
        let shared = SharedState::new();
        shared.request_seek_to_frame(22_050);
        // Simulate the residual tail window: a previous callback's publish
        // passed the guard just before the request and its store landed on top
        // of the requester's position store.
        shared
            .playback_clock
            .callback
            .position_frames
            .store(9_999, Ordering::Relaxed);

        let serial = consume_pending_seek_slot(&shared);

        assert_eq!(
            serial,
            shared
                .playback_clock
                .callback
                .seek_slot_consumed_serial
                .load(Ordering::Acquire)
        );
        assert_eq!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed),
            22_050,
            "consumption must repair a clobbered requester position store"
        );
        assert!(
            shared.dsp_reset_pending.load(Ordering::Acquire),
            "m3: seek consumption must schedule a DSP/resampler state reset"
        );

        // Same serial again is a no-op (no repeated reset or position rewrite).
        shared.dsp_reset_pending.store(false, Ordering::Release);
        shared
            .playback_clock
            .callback
            .position_frames
            .store(23_000, Ordering::Relaxed);
        let repeat_serial = consume_pending_seek_slot(&shared);
        assert_eq!(repeat_serial, serial);
        assert_eq!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed),
            23_000
        );
        assert!(!shared.dsp_reset_pending.load(Ordering::Acquire));
    }

    #[test]
    fn callback_renders_from_seek_slot_target_after_request() {
        let shared = prepare_playing_shared(TEST_FRAMES, TEST_CHANNELS);
        let mut chain = DspChain::new(TEST_SAMPLE_RATE).expect("dsp chain");
        let loudness = Arc::new(AtomicLoudnessState::default());
        loudness.set_enabled(false);
        let (tx, _rx) = crossbeam::channel::bounded(16);
        let mut resampler: Option<StreamingResampler> = None;
        let mut scratch = CallbackScratch::new(TEST_CHANNELS);
        let out_frames = 256;
        let mut out = vec![0.0f32; out_frames * TEST_CHANNELS];

        audio_callback_lockfree(
            &mut out,
            &shared,
            &mut chain,
            None,
            &loudness,
            &tx,
            TEST_CHANNELS,
            &mut resampler,
            &mut scratch,
        );
        assert_eq!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed),
            out_frames as u64
        );

        // Seek backward through the slot; the next callback must adopt the
        // target at its top and render audio from exactly that frame.
        let target_frame = 64u64;
        shared.request_seek_to_frame(target_frame);

        audio_callback_lockfree(
            &mut out,
            &shared,
            &mut chain,
            None,
            &loudness,
            &tx,
            TEST_CHANNELS,
            &mut resampler,
            &mut scratch,
        );

        assert_eq!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed),
            target_frame + out_frames as u64,
            "the callback must resume rendering from the seek target"
        );
        let buffer = shared.audio_buffer.load();
        let expected = buffer[target_frame as usize * TEST_CHANNELS] as f32;
        assert_eq!(
            out[0], expected,
            "the first rendered sample must come from the seek target frame"
        );
        assert!(
            !shared.dsp_reset_pending.load(Ordering::Acquire),
            "the reset scheduled by consumption is applied within the same invocation"
        );
    }

    #[test]
    fn seek_slot_stress_interleaved_requests_converge_to_last_target() {
        // Bounded secondary stress: a writer thread issues slot seeks while a
        // simulated callback follows the consume/publish protocol. The final
        // consume must land on the last requested target — under the old
        // bare-store protocol a request could be silently lost to a stale
        // callback store instead.
        const ITERS: u64 = 5_000;
        const STEP: u64 = 1_000;
        let shared = Arc::new(SharedState::new());
        let writer_shared = Arc::clone(&shared);
        let writer = std::thread::spawn(move || {
            for i in 1..=ITERS {
                writer_shared.request_seek_to_frame(i * STEP);
            }
        });

        let mut done = false;
        while !done {
            done = writer.is_finished();
            let serial = consume_pending_seek_slot(&shared);
            let pos = shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed);
            let _ = publish_callback_position(&shared, pos + 128, serial);
        }
        writer.join().expect("writer thread must not panic");

        consume_pending_seek_slot(&shared);
        let final_target = ITERS * STEP;
        assert_eq!(
            shared
                .playback_clock
                .requested
                .seek_slot_target_frames
                .load(Ordering::Acquire),
            final_target
        );
        assert!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed)
                >= final_target,
            "the last seek must never be lost to a stale callback position store"
        );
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
        shared.audio_buffer.store(Arc::new(samples));
        shared.total_frames.store(frames as u64, Ordering::Relaxed);
        shared.sample_rate.store(96_000, Ordering::Relaxed);
        shared.channels.store(channels as u64, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);

        let mut chain = DspChain::new(96_000).expect("dsp chain");
        let loudness = Arc::new(AtomicLoudnessState::default());
        loudness.set_enabled(false);
        let (tx, _rx) = crossbeam::channel::bounded(16);
        let mut resampler = Some(StreamingResampler::new(channels, 96_000, 48_000).unwrap());
        let mut scratch = CallbackScratch::new(channels);
        let mut out = vec![0.0f32; 2112 * channels];

        audio_callback_lockfree(
            &mut out,
            &shared,
            &mut chain,
            None,
            &loudness,
            &tx,
            channels,
            &mut resampler,
            &mut scratch,
        );

        assert!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed)
                > 0
        );
        assert!(scratch.resample_leftover_pos <= scratch.resample_leftover.len());

        let leftover_len = scratch.resample_leftover.len();
        let mut next_out = vec![0.0f32; 256 * channels];
        audio_callback_lockfree(
            &mut next_out,
            &shared,
            &mut chain,
            None,
            &loudness,
            &tx,
            channels,
            &mut resampler,
            &mut scratch,
        );

        if leftover_len > 0 {
            assert!(scratch.resample_leftover_pos <= scratch.resample_leftover.len());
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
        shared.audio_buffer.store(Arc::new(samples));
        shared.total_frames.store(frames as u64, Ordering::Relaxed);
        shared.sample_rate.store(44_100, Ordering::Relaxed);
        shared.channels.store(channels as u64, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);

        let mut chain = DspChain::new(44_100).expect("dsp chain");
        let loudness = Arc::new(AtomicLoudnessState::default());
        loudness.set_enabled(false);
        let (tx, _rx) = crossbeam::channel::bounded(16);
        let mut resampler = Some(StreamingResampler::new(channels, 44_100, 384_000).unwrap());
        let mut scratch = CallbackScratch::new(channels);
        let mut out = vec![0.0f32; 512 * channels];

        audio_callback_lockfree(
            &mut out,
            &shared,
            &mut chain,
            None,
            &loudness,
            &tx,
            channels,
            &mut resampler,
            &mut scratch,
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
        assert!(scratch.resample_leftover.len() < scratch.resample_leftover.capacity());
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
        shared.audio_buffer.store(Arc::new(samples));
        shared.total_frames.store(frames as u64, Ordering::Relaxed);
        shared.sample_rate.store(8_000, Ordering::Relaxed);
        shared.channels.store(channels as u64, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);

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
        let initial_capacity = scratch.resample_leftover.capacity();

        // Tiny output buffer => maximum burst per producing callback. Run enough
        // callbacks to cover more than one full produce + drain cycle.
        let mut out = vec![0.0f32; 32 * channels];
        let mut peak_leftover = 0;
        for _ in 0..512 {
            audio_callback_lockfree(
                &mut out,
                &shared,
                &mut chain,
                None,
                &loudness,
                &tx,
                channels,
                &mut resampler,
                &mut scratch,
            );
            peak_leftover = peak_leftover.max(scratch.resample_leftover.len());
            assert!(
                scratch.resample_leftover.len() <= scratch.resample_leftover.capacity(),
                "leftover exceeded capacity: {} > {}",
                scratch.resample_leftover.len(),
                scratch.resample_leftover.capacity()
            );
            assert_eq!(
                scratch.resample_leftover.capacity(),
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
    fn callback_full_buffer_estimate_exceeds_decoded_stops_at_eof() {
        // Regression for the audio-thread hang in full-buffer mode: when the decoded
        // buffer is shorter than the advertised `total_frames` estimate, reaching the
        // end of the real samples must stop at EOF instead of spinning on reads that
        // can never be satisfied.
        let shared = SharedState::new();
        // Two real frames decoded...
        shared
            .audio_buffer
            .store(Arc::new(vec![0.1, 0.2, 0.3, 0.4]));
        // ...but the advertised length is a larger estimate, and we are already at
        // the end of the real data.
        shared.total_frames.store(10, Ordering::Relaxed);
        shared
            .playback_clock
            .callback
            .position_frames
            .store(2, Ordering::Relaxed);
        shared.sample_rate.store(44_100, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);

        let mut chain = DspChain::new(44_100).expect("dsp chain");
        let loudness = Arc::new(AtomicLoudnessState::default());
        loudness.set_enabled(false);
        let (tx, _rx) = crossbeam::channel::bounded(16);
        let mut scratch = CallbackScratch::new(2);
        let mut out = vec![1.0f32; 4];

        audio_callback_lockfree(
            &mut out,
            &shared,
            &mut chain,
            None,
            &loudness,
            &tx,
            2,
            &mut None,
            &mut scratch,
        );

        assert_eq!(out, vec![0.0; 4]);
        assert_eq!(shared.state.load(), PlayerState::Stopped);
        assert_eq!(shared.playback_end_count.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn gapless_activation_retires_previous_buffer_off_realtime_thread() {
        // The audio callback must not free the outgoing decoded buffer inline (that
        // would hit the allocator on the realtime thread). At a gapless swap it hands
        // the old buffer to the retire queue for the command loop to drop.
        let shared = SharedState::new();
        shared
            .audio_buffer
            .store(Arc::new(vec![0.1, 0.2, 0.3, 0.4]));
        shared.total_frames.store(2, Ordering::Relaxed);
        shared
            .playback_clock
            .callback
            .position_frames
            .store(2, Ordering::Relaxed);
        shared.sample_rate.store(44_100, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);

        // Arm a pending gapless track so EOF activates it instead of stopping.
        shared
            .pending_buffer
            .store(Some(Arc::new(vec![0.5, 0.6, 0.7, 0.8])));
        shared.pending_total_frames.store(2, Ordering::Relaxed);
        shared.pending_sample_rate.store(44_100, Ordering::Relaxed);
        shared.pending_channels.store(2, Ordering::Relaxed);
        shared.pending_ready.store(true, Ordering::Release);

        let mut chain = DspChain::new(44_100).expect("dsp chain");
        let loudness = Arc::new(AtomicLoudnessState::default());
        loudness.set_enabled(false);
        let (tx, _rx) = crossbeam::channel::bounded(16);
        let mut scratch = CallbackScratch::new(2);
        let mut out = vec![1.0f32; 4];

        assert_no_alloc::assert_no_alloc(|| {
            audio_callback_lockfree(
                &mut out,
                &shared,
                &mut chain,
                None,
                &loudness,
                &tx,
                2,
                &mut None,
                &mut scratch,
            )
        });

        // The new buffer is now active and the old one was retired, not dropped in RT.
        assert_eq!(shared.audio_buffer.load().as_slice(), &[0.5, 0.6, 0.7, 0.8]);
        assert_eq!(
            shared
                .retired_resource_drop_in_rt_count
                .load(Ordering::Relaxed),
            0
        );
        assert!(
            matches!(
                shared.retired_resources.pop(),
                Some(RetiredAudioResource::Buffer { .. })
            ),
            "expected the previous buffer to be retired for off-thread drop"
        );

        // The command loop drains the rest without panicking.
        shared.drain_retired_audio_resources();
    }

    #[test]
    fn direct_output_path_skips_final_buffer_when_no_resampler_or_shaper() {
        let shared = SharedState::new();
        shared
            .audio_buffer
            .store(Arc::new(vec![0.25, -0.5, 0.75, -1.0]));
        shared.total_frames.store(2, Ordering::Relaxed);
        shared.sample_rate.store(44_100, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);

        let mut chain = DspChain::new(44_100).expect("dsp chain");
        let loudness = Arc::new(AtomicLoudnessState::default());
        loudness.set_enabled(false);
        let (tx, _rx) = crossbeam::channel::bounded(16);
        let mut out = vec![0.0f32; 4];
        let mut scratch = CallbackScratch::new(2);

        audio_callback_lockfree(
            &mut out,
            &shared,
            &mut chain,
            None,
            &loudness,
            &tx,
            2,
            &mut None,
            &mut scratch,
        );

        assert_eq!(out, vec![0.25, -0.5, 0.75, -1.0]);
        assert_eq!(scratch.final_output.len(), 0);
    }

    #[test]
    fn disabled_final_shaper_uses_direct_output_path() {
        let shared = SharedState::new();
        shared
            .audio_buffer
            .store(Arc::new(vec![0.1, 0.2, 0.3, 0.4]));
        shared.total_frames.store(2, Ordering::Relaxed);
        shared.sample_rate.store(44_100, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);

        let mut chain = DspChain::new(44_100).expect("dsp chain");
        let loudness = Arc::new(AtomicLoudnessState::default());
        loudness.set_enabled(false);
        let noise_shaper_params = Arc::new(AtomicNoiseShaperParams::new());
        noise_shaper_params.set_enabled(false);
        let mut final_noise_shaper =
            FinalNoiseShaper::new(2, 44_100, Arc::clone(&noise_shaper_params))
                .expect("final noise shaper");
        let (tx, _rx) = crossbeam::channel::bounded(16);
        let mut out = vec![0.0f32; 4];
        let mut scratch = CallbackScratch::new(2);

        audio_callback_lockfree(
            &mut out,
            &shared,
            &mut chain,
            Some(&mut final_noise_shaper),
            &loudness,
            &tx,
            2,
            &mut None,
            &mut scratch,
        );

        assert_eq!(out, vec![0.1, 0.2, 0.3, 0.4]);
        assert_eq!(scratch.final_output.len(), 0);
    }

    #[test]
    fn disabled_final_shaper_with_resampler_skips_final_buffer() {
        let shared = SharedState::new();
        shared
            .audio_buffer
            .store(Arc::new(vec![0.1, 0.2, 0.3, 0.4]));
        shared.total_frames.store(2, Ordering::Relaxed);
        shared.sample_rate.store(44_100, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);

        let mut chain = DspChain::new(44_100).expect("dsp chain");
        let loudness = Arc::new(AtomicLoudnessState::default());
        loudness.set_enabled(false);
        let noise_shaper_params = Arc::new(AtomicNoiseShaperParams::new());
        noise_shaper_params.set_enabled(false);
        let mut final_noise_shaper =
            FinalNoiseShaper::new(2, 44_100, Arc::clone(&noise_shaper_params))
                .expect("final noise shaper");
        let mut resampler = Some(StreamingResampler::new(2, 44_100, 44_100).unwrap());
        let (tx, _rx) = crossbeam::channel::bounded(16);
        let mut out = vec![0.0f32; 4];
        let mut scratch = CallbackScratch::new(2);

        audio_callback_lockfree(
            &mut out,
            &shared,
            &mut chain,
            Some(&mut final_noise_shaper),
            &loudness,
            &tx,
            2,
            &mut resampler,
            &mut scratch,
        );

        assert_eq!(out, vec![0.1, 0.2, 0.3, 0.4]);
        assert_eq!(scratch.final_output.len(), 0);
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
            2,
            44100,
            Arc::clone(&eq_params),
            Arc::clone(&sat_params),
            Arc::clone(&cross_params),
            Arc::clone(&limiter_params),
            Arc::clone(&vol_params),
            Arc::clone(&ns_params),
            Arc::clone(&dl_params),
            Arc::clone(&dl_telemetry),
        )
        .expect("dsp context");

        // Test that we can update params while processing
        eq_params.set_band_gain(0, 3.0);

        let mut buffer = vec![0.5; 100];
        // Process through owned chain (no Mutex!)
        let _ = chain.process(&mut buffer, 2).expect("chain process");
    }

    #[test]
    fn dsp_chain_order_matches_core_canonical_callback_order() {
        // The realtime chain must follow audio-engine-core's canonical callback
        // stage order, except that NoiseShaper is applied separately after
        // resampling (at the output rate) rather than inside the source-rate
        // chain. Pinning to the core descriptor list makes any upstream
        // reordering a visible, deliberate change here instead of silent drift.
        let (chain, _convolver_control) = LockfreeDspContext::build_dsp_chain(
            2,
            48_000,
            Arc::new(AtomicIirEqParams::new()),
            Arc::new(AtomicSaturationParams::new()),
            Arc::new(AtomicCrossfeedParams::new()),
            Arc::new(AtomicPeakLimiterParams::new()),
            Arc::new(AtomicVolumeParams::new()),
            Arc::new(AtomicNoiseShaperParams::new()),
            Arc::new(AtomicDynamicLoudnessParams::new()),
            Arc::new(AtomicDynamicLoudnessTelemetry::new()),
            false,
        )
        .expect("dsp chain");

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
        let (ctx, _chain) = LockfreeDspContext::new(
            2,
            48000,
            Arc::new(AtomicIirEqParams::new()),
            Arc::new(AtomicSaturationParams::new()),
            Arc::new(AtomicCrossfeedParams::new()),
            Arc::new(AtomicPeakLimiterParams::new()),
            Arc::new(AtomicVolumeParams::new()),
            Arc::new(AtomicNoiseShaperParams::new()),
            Arc::new(AtomicDynamicLoudnessParams::new()),
            Arc::new(AtomicDynamicLoudnessTelemetry::new()),
        )
        .expect("dsp context");

        // Register an extra chain's convolver control, like the WASAPI output
        // path does, and drive its audio consumer by hand.
        let (mut extra_chain, extra_registration) = LockfreeDspContext::build_dsp_chain(
            2,
            48000,
            Arc::new(AtomicIirEqParams::new()),
            Arc::new(AtomicSaturationParams::new()),
            Arc::new(AtomicCrossfeedParams::new()),
            Arc::new(AtomicPeakLimiterParams::new()),
            Arc::new(AtomicVolumeParams::new()),
            Arc::new(AtomicNoiseShaperParams::new()),
            Arc::new(AtomicDynamicLoudnessParams::new()),
            Arc::new(AtomicDynamicLoudnessTelemetry::new()),
            ctx.convolver_is_enabled(),
        )
        .expect("extra dsp chain");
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
        let _ = extra_chain.process(&mut buffer, 2).expect("chain process");

        // Second kernel: adopting it retires the first one on the audio thread,
        // which must not free it there.
        ctx.set_external_ir_convolver(&[0.5, 0.0, 0.0, 0.0], 2)
            .expect("second kernel publish");
        let _ = extra_chain.process(&mut buffer, 2).expect("chain process");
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
            let (ctx, mut chain) = LockfreeDspContext::new(
                2,
                rate,
                Arc::new(AtomicIirEqParams::new()),
                Arc::new(AtomicSaturationParams::new()),
                Arc::new(AtomicCrossfeedParams::new()),
                Arc::new(AtomicPeakLimiterParams::new()),
                Arc::new(AtomicVolumeParams::new()),
                Arc::new(AtomicNoiseShaperParams::new()),
                Arc::new(AtomicDynamicLoudnessParams::new()),
                Arc::new(AtomicDynamicLoudnessTelemetry::new()),
            )
            .expect("dsp context");

            // A chain with no kernel is a passthrough, not silence, so the
            // no-kernel output is the only meaningful baseline to compare against.
            let mut baseline = vec![0.5f64; 512];
            for _ in 0..CONVOLVER_RAMP_BLOCKS {
                baseline.fill(0.5);
                let _ = chain.process(&mut baseline, 2).expect("chain process");
            }

            ctx.set_external_ir_convolver(&[0.25, 0.25], 2)
                .expect("kernel publish");

            let mut buffer = vec![0.5f64; 512];
            for _ in 0..CONVOLVER_RAMP_BLOCKS {
                buffer.fill(0.5);
                let _ = chain.process(&mut buffer, 2).expect("chain process");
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
        let (ctx, mut initial_chain) = LockfreeDspContext::new(
            2,
            48_000,
            Arc::new(AtomicIirEqParams::new()),
            Arc::new(AtomicSaturationParams::new()),
            Arc::new(AtomicCrossfeedParams::new()),
            Arc::new(AtomicPeakLimiterParams::new()),
            Arc::new(AtomicVolumeParams::new()),
            Arc::new(AtomicNoiseShaperParams::new()),
            Arc::new(AtomicDynamicLoudnessParams::new()),
            Arc::new(AtomicDynamicLoudnessTelemetry::new()),
        )
        .expect("dsp context");

        // The initial chain is alive and installed in the callback, but has no
        // kernel yet, so its control is idle and `is_quiescent()` reports true.
        assert_eq!(ctx.registered_convolver_count(), 1);

        // A track load rebuilds the chain (`rebuild_pending_dsp_chain`), which
        // registers a second control while the first chain is still playing.
        let (_second_chain, second_registration) = LockfreeDspContext::build_dsp_chain(
            2,
            48_000,
            Arc::new(AtomicIirEqParams::new()),
            Arc::new(AtomicSaturationParams::new()),
            Arc::new(AtomicCrossfeedParams::new()),
            Arc::new(AtomicPeakLimiterParams::new()),
            Arc::new(AtomicVolumeParams::new()),
            Arc::new(AtomicNoiseShaperParams::new()),
            Arc::new(AtomicDynamicLoudnessParams::new()),
            Arc::new(AtomicDynamicLoudnessTelemetry::new()),
            ctx.convolver_is_enabled(),
        )
        .expect("second dsp chain");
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
            let _ = initial_chain
                .process(&mut baseline, 2)
                .expect("chain process");
        }

        ctx.set_external_ir_convolver(&[0.25, 0.25], 2)
            .expect("kernel publish");

        let mut buffer = vec![0.5f64; 512];
        // The convolver activates over a short wet ramp, so drive several blocks
        // before observing steady-state output.
        for _ in 0..CONVOLVER_RAMP_BLOCKS {
            buffer.fill(0.5);
            let _ = initial_chain
                .process(&mut buffer, 2)
                .expect("chain process");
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
        let (ctx, initial_chain) = LockfreeDspContext::new(
            2,
            48_000,
            Arc::new(AtomicIirEqParams::new()),
            Arc::new(AtomicSaturationParams::new()),
            Arc::new(AtomicCrossfeedParams::new()),
            Arc::new(AtomicPeakLimiterParams::new()),
            Arc::new(AtomicVolumeParams::new()),
            Arc::new(AtomicNoiseShaperParams::new()),
            Arc::new(AtomicDynamicLoudnessParams::new()),
            Arc::new(AtomicDynamicLoudnessTelemetry::new()),
        )
        .expect("dsp context");

        // The audio thread retires a chain by handing it to the control thread
        // (`RetiredAudioResource::Chain`), which frees it here.
        drop(initial_chain);

        let (_replacement_chain, replacement_registration) = LockfreeDspContext::build_dsp_chain(
            2,
            48_000,
            Arc::new(AtomicIirEqParams::new()),
            Arc::new(AtomicSaturationParams::new()),
            Arc::new(AtomicCrossfeedParams::new()),
            Arc::new(AtomicPeakLimiterParams::new()),
            Arc::new(AtomicVolumeParams::new()),
            Arc::new(AtomicNoiseShaperParams::new()),
            Arc::new(AtomicDynamicLoudnessParams::new()),
            Arc::new(AtomicDynamicLoudnessTelemetry::new()),
            ctx.convolver_is_enabled(),
        )
        .expect("replacement dsp chain");
        ctx.register_convolver_control(replacement_registration, 48_000);

        assert_eq!(
            ctx.registered_convolver_count(),
            1,
            "a dropped chain's registration must be pruned, not retained forever"
        );
    }

    #[test]
    fn test_gapless_swap_reuses_pending_arc() {
        let shared = SharedState::new();
        let pending = Arc::new(vec![0.25, 0.5, 0.75, 1.0]);
        let pending_ptr = Arc::as_ptr(&pending);
        shared.pending_buffer.store(Some(Arc::clone(&pending)));
        shared.pending_total_frames.store(2, Ordering::Relaxed);
        shared.pending_sample_rate.store(44100, Ordering::Relaxed);
        shared.pending_channels.store(2, Ordering::Relaxed);
        shared.pending_ready.store(true, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);
        shared
            .playback_clock
            .callback
            .position_frames
            .store(2, Ordering::Relaxed);

        let eq_params = Arc::new(AtomicIirEqParams::new());
        let sat_params = Arc::new(AtomicSaturationParams::new());
        let cross_params = Arc::new(AtomicCrossfeedParams::new());
        let limiter_params = Arc::new(AtomicPeakLimiterParams::new());
        let vol_params = Arc::new(AtomicVolumeParams::new());
        let ns_params = Arc::new(AtomicNoiseShaperParams::new());
        let dl_params = Arc::new(AtomicDynamicLoudnessParams::new());
        let dl_telemetry = Arc::new(AtomicDynamicLoudnessTelemetry::new());
        let (_ctx, mut chain) = LockfreeDspContext::new(
            2,
            44100,
            eq_params,
            sat_params,
            cross_params,
            limiter_params,
            vol_params,
            ns_params,
            dl_params,
            dl_telemetry,
        )
        .expect("dsp context");
        let loudness = Arc::new(AtomicLoudnessState::default());
        let (tx, _rx) = crossbeam::channel::bounded(16);
        let mut out = vec![0.0f32; 16];
        let mut scratch = CallbackScratch::new(2);
        let mut final_noise_shaper =
            FinalNoiseShaper::new(2, 44100, Arc::new(AtomicNoiseShaperParams::new()))
                .expect("final noise shaper");

        assert_no_alloc::assert_no_alloc(|| {
            audio_callback_lockfree(
                &mut out,
                &shared,
                &mut chain,
                Some(&mut final_noise_shaper),
                &loudness,
                &tx,
                2,
                &mut None,
                &mut scratch,
            )
        });

        let current = shared.audio_buffer.load_full();
        assert_eq!(Arc::as_ptr(&current), pending_ptr);
        assert!(shared.pending_buffer.load_full().is_none());
    }

    #[test]
    fn test_dsp_rebuild_swaps_prebuilt_chain() {
        let shared = SharedState::new();
        let (initial, _initial_control) = LockfreeDspContext::build_dsp_chain(
            2,
            44100,
            Arc::new(AtomicIirEqParams::new()),
            Arc::new(AtomicSaturationParams::new()),
            Arc::new(AtomicCrossfeedParams::new()),
            Arc::new(AtomicPeakLimiterParams::new()),
            Arc::new(AtomicVolumeParams::new()),
            Arc::new(AtomicNoiseShaperParams::new()),
            Arc::new(AtomicDynamicLoudnessParams::new()),
            Arc::new(AtomicDynamicLoudnessTelemetry::new()),
            false,
        )
        .expect("initial dsp chain");
        let (rebuilt, _rebuilt_control) = LockfreeDspContext::build_dsp_chain(
            1,
            48000,
            Arc::new(AtomicIirEqParams::new()),
            Arc::new(AtomicSaturationParams::new()),
            Arc::new(AtomicCrossfeedParams::new()),
            Arc::new(AtomicPeakLimiterParams::new()),
            Arc::new(AtomicVolumeParams::new()),
            Arc::new(AtomicNoiseShaperParams::new()),
            Arc::new(AtomicDynamicLoudnessParams::new()),
            Arc::new(AtomicDynamicLoudnessTelemetry::new()),
            false,
        )
        .expect("rebuilt dsp chain");
        let _ = shared.pending_dsp_chain.push(rebuilt);
        shared.dsp_needs_rebuild.store(true, Ordering::Relaxed);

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
            &shared,
            &mut chain,
            Some(&mut final_noise_shaper),
            &loudness,
            &tx,
            1,
            &mut None,
            &mut scratch,
        );

        assert_eq!(chain.len(), 8);
        assert!(!shared.dsp_needs_rebuild.load(Ordering::Relaxed));
        assert!(shared.pending_dsp_chain.is_empty());
    }

    #[test]
    fn callback_window_helper_renders_and_retires_displaced_generation() {
        use crate::player::streaming::pcm_window::{PcmWindow, PcmWindowGeometry};
        use crate::player::streaming::rt_view::WindowIdentitySnapshot;

        let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");
        let first = PcmWindow::create(geometry, 1, 100, DecodedMemoryOwner::ActiveWindow)
            .expect("first window");
        let mut writer = first.writer;
        let mut slot = writer.try_claim_owned(1, 0, 0).expect("claim slot");
        let samples = vec![0.25; geometry.slot_samples()];
        slot.append_interleaved(&samples).expect("append samples");
        slot.publish().expect("publish slot");

        let rt = StreamingRtView::new();
        rt.install_window(Some(Arc::clone(&first.window)));
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        let shared = SharedState::new();
        let mut scratch = CallbackScratch::new(2);
        let mut output = [0.0; 8];
        let progress = render_callback_window_output(&mut output, &shared, &rt, &mut scratch, 100);
        assert_eq!(progress.rendered_frames, 4);
        assert_eq!(output, [0.25; 8]);

        let second = PcmWindow::create(geometry, 2, 200, DecodedMemoryOwner::ActiveWindow)
            .expect("second window");
        rt.install_window(Some(Arc::clone(&second.window)));
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 2,
            epoch: 2,
            active: true,
        });
        let _ = render_callback_window_output(&mut output, &shared, &rt, &mut scratch, 200);

        assert!(matches!(
            shared.retired_resources.pop(),
            Some(RetiredAudioResource::Window(_))
        ));
    }

    #[test]
    fn replacement_session_accepts_reused_seek_serial_on_warm_callback() {
        use crate::player::streaming::pcm_window::{PcmWindow, PcmWindowGeometry};
        use crate::player::streaming::rt_view::{
            ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
        };

        let shared = SharedState::new();
        shared.streaming_active.store(true, Ordering::Release);
        shared.streaming_v2_enabled.store(true, Ordering::Release);
        let mut scratch = CallbackScratch::new(2);
        let mut chain = DspChain::with_capacity(0, 44_100).unwrap();
        let loudness = Arc::new(AtomicLoudnessState::default());
        let (spectrum_tx, _spectrum_rx) = crossbeam::channel::bounded(4);
        // The same warm output callback survives both file reloads and ordinary
        // track changes. Each producer starts its seek serial at one.
        for (generation, state) in [(1, PlayerState::Playing), (2, PlayerState::Paused)] {
            let geometry = PcmWindowGeometry::for_slot_count(2, 1).unwrap();
            let parts =
                PcmWindow::create(geometry, 1, 100, DecodedMemoryOwner::ActiveWindow).unwrap();
            let mut writer = parts.writer;
            let mut slot = writer.try_claim_owned(1, 0, 0).unwrap();
            slot.append_interleaved(&vec![0.5; geometry.slot_samples()])
                .unwrap();
            slot.publish().unwrap();
            let rt = Arc::new(StreamingRtView::new());
            rt.install_window(Some(parts.window));
            rt.publish_identity(WindowIdentitySnapshot {
                generation,
                epoch: 1,
                active: true,
            });
            rt.publish_producer(ProducerSnapshot {
                retained_start_frame: 100,
                produced_end_frame: 100 + geometry.slot_frames() as u64,
                decode_state: StreamingDecodeState::Ready,
            });
            shared.publish_streaming_v2_rt(Some(rt.clone()));
            shared.request_seek_to_frame(0);
            shared.state.store(state);
            assert_eq!(
                rt.request_seek(104, generation, 1, WindowSeekKind::Forward),
                1
            );
            audio_callback_lockfree(
                &mut [0.; 8],
                &shared,
                &mut chain,
                None,
                &loudness,
                &spectrum_tx,
                2,
                &mut None,
                &mut scratch,
            );
            assert_eq!(rt.applied_seek().unwrap().result, WindowSeekResult::Applied);
            assert!(shared.position_frames() >= 104);
        }
    }

    #[test]
    fn paused_window_seek_retries_reader_contention_and_applies_only_the_latest_request() {
        use crate::player::streaming::pcm_window::{PcmWindow, PcmWindowGeometry};
        use crate::player::streaming::rt_view::{
            ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
        };

        let geometry = PcmWindowGeometry::for_slot_count(2, 1).unwrap();
        let parts = PcmWindow::create(geometry, 1, 100, DecodedMemoryOwner::ActiveWindow).unwrap();
        let mut writer = parts.writer;
        let mut slot = writer.try_claim_owned(1, 0, 0).unwrap();
        slot.append_interleaved(&[0.5; 32]).unwrap();
        slot.publish().unwrap();
        let mut worker_reader = parts.reader;
        let rt = Arc::new(StreamingRtView::new());
        rt.install_window(Some(parts.window));
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 100,
            produced_end_frame: 116,
            decode_state: StreamingDecodeState::Ready,
        });
        let shared = SharedState::new();
        shared.streaming_active.store(true, Ordering::Release);
        shared.streaming_v2_enabled.store(true, Ordering::Release);
        shared.publish_streaming_v2_rt(Some(Arc::clone(&rt)));
        shared
            .playback_clock
            .callback
            .position_frames
            .store(100, Ordering::Release);
        shared.state.store(PlayerState::Paused);
        let mut scratch = CallbackScratch::new(2);
        let mut chain = DspChain::with_capacity(0, 44_100).unwrap();
        let loudness = Arc::new(AtomicLoudnessState::default());
        let (spectrum_tx, _spectrum_rx) = crossbeam::channel::bounded(4);
        let mut resampler = None;
        let mut output = [1.0; 8];

        let held = worker_reader.try_claim_frame(1, 102).unwrap();
        let first = rt.request_seek(104, 1, 1, WindowSeekKind::Forward);
        for _ in 0..2 {
            assert_no_alloc::assert_no_alloc(|| {
                audio_callback_lockfree(
                    &mut output,
                    &shared,
                    &mut chain,
                    None,
                    &loudness,
                    &spectrum_tx,
                    2,
                    &mut resampler,
                    &mut scratch,
                );
            });
            assert_eq!(output, [0.0; 8]);
            assert_eq!(shared.position_frames(), 100);
            assert_eq!(
                rt.applied_seek(),
                None,
                "a short read claim must leave the seek pending"
            );
            assert_eq!(scratch.window_seek_serial, 0);
            assert_eq!(shared.seek_revision.load(Ordering::Acquire), 0);
            assert_eq!(rt.seek_telemetry().misses, 0);
        }
        let latest = rt.request_seek(108, 1, 1, WindowSeekKind::Forward);
        assert!(latest > first);
        held.release();
        audio_callback_lockfree(
            &mut output,
            &shared,
            &mut chain,
            None,
            &loudness,
            &spectrum_tx,
            2,
            &mut resampler,
            &mut scratch,
        );
        assert_eq!(output, [0.0; 8]);
        assert_eq!(shared.position_frames(), 108);
        let applied = rt.applied_seek().unwrap();
        assert_eq!(
            (applied.serial, applied.result),
            (latest, WindowSeekResult::Applied)
        );
        assert_eq!(shared.seek_revision.load(Ordering::Acquire), 1);
        assert_eq!(rt.seek_telemetry().applied, 1);
        assert_eq!(shared.state.load(), PlayerState::Paused);

        rt.request_seek(110, 1, 1, WindowSeekKind::Forward);
        let mut position = 108;
        assert!(!consume_window_seek_with_before_publish(
            &shared,
            &rt,
            &mut scratch,
            &mut position,
            || rt.publish_identity(WindowIdentitySnapshot {
                generation: 2,
                epoch: 1,
                active: true
            }),
        ));
        assert_eq!(position, 108);
        assert_eq!(
            rt.applied_seek().unwrap().result,
            WindowSeekResult::StaleIdentity
        );
        assert_eq!(shared.seek_revision.load(Ordering::Acquire), 1);
    }

    #[test]
    fn streaming_render_selects_v2_window_and_advances_position() {
        use crate::player::streaming::pcm_window::{PcmWindow, PcmWindowGeometry};
        use crate::player::streaming::rt_view::{
            ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
        };

        let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");
        let parts =
            PcmWindow::create(geometry, 1, 100, DecodedMemoryOwner::ActiveWindow).expect("window");
        let mut writer = parts.writer;
        let mut slot = writer.try_claim_owned(1, 0, 0).expect("claim slot");
        slot.append_interleaved(&vec![0.5; geometry.slot_samples()])
            .expect("append samples");
        slot.publish().expect("publish slot");

        let rt = Arc::new(StreamingRtView::new());
        rt.install_window(Some(parts.window));
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 100,
            produced_end_frame: 100 + geometry.slot_frames() as u64,
            decode_state: StreamingDecodeState::Ready,
        });

        let shared = SharedState::new();
        shared.streaming_active.store(true, Ordering::Release);
        shared.streaming_v2_enabled.store(true, Ordering::Release);
        shared.publish_streaming_v2_rt(Some(Arc::clone(&rt)));
        let mut scratch = CallbackScratch::new(2);
        let mut chain = DspChain::with_capacity(0, 44_100).expect("dsp chain");
        let loudness = Arc::new(AtomicLoudnessState::default());
        let (spectrum_tx, _spectrum_rx) = crossbeam::channel::bounded(4);
        shared
            .playback_clock
            .callback
            .position_frames
            .store(100, Ordering::Release);
        shared.state.store(PlayerState::Paused);
        let mut paused_output = [1.0; 8];
        audio_callback_lockfree(
            &mut paused_output,
            &shared,
            &mut chain,
            None,
            &loudness,
            &spectrum_tx,
            2,
            &mut None,
            &mut scratch,
        );
        assert_eq!(paused_output, [0.0; 8]);
        assert_eq!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Acquire),
            100
        );
        // A paused seek must update the authoritative clock without producing
        // audio. Invalid requests retain the last validated cursor.
        for (target, epoch, expected, result) in [
            (104, 1, 104, WindowSeekResult::Applied),
            (u64::MAX, 1, 104, WindowSeekResult::OutsideResidentRange),
            (102, 2, 104, WindowSeekResult::StaleIdentity),
            (101, 1, 101, WindowSeekResult::Applied),
        ] {
            let revision_before = shared.seek_revision.load(Ordering::Acquire);
            shared.event_flags.store(0, Ordering::Release);
            let serial = rt.request_seek(target, 1, epoch, WindowSeekKind::Forward);
            assert_eq!(
                shared.seek_revision.load(Ordering::Acquire),
                revision_before
            );
            assert_eq!(shared.event_flags.load(Ordering::Acquire), 0);
            paused_output.fill(1.0);
            audio_callback_lockfree(
                &mut paused_output,
                &shared,
                &mut chain,
                None,
                &loudness,
                &spectrum_tx,
                2,
                &mut None,
                &mut scratch,
            );
            assert_eq!(paused_output, [0.0; 8]);
            assert_eq!(shared.position_frames(), expected);
            assert_eq!(shared.state.load(), PlayerState::Paused);
            let applied = rt.applied_seek().expect("paused seek acknowledged");
            assert_eq!(applied.serial, serial);
            assert_eq!(applied.result, result);
            let applied_count = u64::from(result == WindowSeekResult::Applied);
            assert_eq!(
                shared.seek_revision.load(Ordering::Acquire),
                revision_before + applied_count,
            );
            assert_eq!(
                shared.event_flags.swap(0, Ordering::AcqRel) & EVENT_PLAYBACK_SEEKED != 0,
                result == WindowSeekResult::Applied,
            );
            // Consuming the same request again must not publish another seek.
            let mut current_pos = expected as usize;
            assert!(!consume_window_seek(
                &shared,
                &rt,
                &mut scratch,
                &mut current_pos,
            ));
            assert_eq!(
                shared.seek_revision.load(Ordering::Acquire),
                revision_before + applied_count,
            );
            assert_eq!(shared.event_flags.load(Ordering::Acquire), 0);
        }
        shared.state.store(PlayerState::Playing);
        let seek_serial = rt.request_seek(102, 1, 1, WindowSeekKind::Forward);
        let mut output = [0.0; 8];
        let mut current_pos = 100;

        let written = render_streaming_audio_output(
            &mut output,
            &shared,
            &mut chain,
            &loudness,
            2,
            &mut None,
            &mut scratch,
            OutputPath::Direct,
            &mut current_pos,
            0,
        );

        assert_eq!(written, 8);
        assert!(output.iter().all(|sample| (*sample - 0.5).abs() < 0.000_1));
        assert_eq!(current_pos, 106);
        assert_eq!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Acquire),
            106
        );
        assert_eq!(
            rt.applied_seek(),
            Some(AppliedWindowSeek {
                serial: seek_serial,
                result: WindowSeekResult::Applied,
                audible_frame: 102,
                observed_generation: 1,
                observed_epoch: 1,
            })
        );

        let backward_serial = rt.request_seek(101, 1, 1, WindowSeekKind::Backward);
        let mut backward_output = [0.0; 8];
        let backward_written = render_streaming_audio_output(
            &mut backward_output,
            &shared,
            &mut chain,
            &loudness,
            2,
            &mut None,
            &mut scratch,
            OutputPath::Direct,
            &mut current_pos,
            0,
        );
        assert_eq!(backward_written, 8);
        assert_eq!(current_pos, 105);
        assert_eq!(
            rt.applied_seek(),
            Some(AppliedWindowSeek {
                serial: backward_serial,
                result: WindowSeekResult::Applied,
                audible_frame: 101,
                observed_generation: 1,
                observed_epoch: 1,
            })
        );

        let superseded_serial = rt.request_seek(104, 1, 1, WindowSeekKind::Backward);
        let latest_serial = rt.request_seek(103, 1, 1, WindowSeekKind::Backward);
        assert!(latest_serial > superseded_serial);
        let mut latest_output = [0.0; 8];
        assert_eq!(
            render_streaming_audio_output(
                &mut latest_output,
                &shared,
                &mut chain,
                &loudness,
                2,
                &mut None,
                &mut scratch,
                OutputPath::Direct,
                &mut current_pos,
                0,
            ),
            8
        );
        assert_eq!(current_pos, 107);
        assert_eq!(
            rt.applied_seek(),
            Some(AppliedWindowSeek {
                serial: latest_serial,
                result: WindowSeekResult::Applied,
                audible_frame: 103,
                observed_generation: 1,
                observed_epoch: 1,
            })
        );

        let stale_serial = rt.request_seek(102, 99, 1, WindowSeekKind::Backward);
        assert!(!consume_window_seek(
            &shared,
            &rt,
            &mut scratch,
            &mut current_pos,
        ));
        assert_eq!(current_pos, 107);
        assert_eq!(
            rt.applied_seek(),
            Some(AppliedWindowSeek {
                serial: stale_serial,
                result: WindowSeekResult::StaleIdentity,
                audible_frame: 107,
                observed_generation: 1,
                observed_epoch: 1,
            })
        );

        let epoch_stale_serial = rt.request_seek(102, 1, 99, WindowSeekKind::Backward);
        assert!(!consume_window_seek(
            &shared,
            &rt,
            &mut scratch,
            &mut current_pos,
        ));
        assert_eq!(current_pos, 107);
        assert_eq!(
            rt.applied_seek(),
            Some(AppliedWindowSeek {
                serial: epoch_stale_serial,
                result: WindowSeekResult::StaleIdentity,
                audible_frame: 107,
                observed_generation: 1,
                observed_epoch: 1,
            })
        );

        let before_retained_serial = rt.request_seek(99, 1, 1, WindowSeekKind::Backward);
        assert!(!consume_window_seek(
            &shared,
            &rt,
            &mut scratch,
            &mut current_pos,
        ));
        assert_eq!(current_pos, 107);
        assert_eq!(
            rt.applied_seek(),
            Some(AppliedWindowSeek {
                serial: before_retained_serial,
                result: WindowSeekResult::OutsideResidentRange,
                audible_frame: 107,
                observed_generation: 1,
                observed_epoch: 1,
            })
        );

        let at_produced_end_serial = rt.request_seek(
            100 + geometry.slot_frames() as u64,
            1,
            1,
            WindowSeekKind::Forward,
        );
        assert!(!consume_window_seek(
            &shared,
            &rt,
            &mut scratch,
            &mut current_pos,
        ));
        assert_eq!(current_pos, 107);
        assert_eq!(
            rt.applied_seek(),
            Some(AppliedWindowSeek {
                serial: at_produced_end_serial,
                result: WindowSeekResult::OutsideResidentRange,
                audible_frame: 107,
                observed_generation: 1,
                observed_epoch: 1,
            })
        );

        let superseded_during_apply_serial = rt.request_seek(102, 1, 1, WindowSeekKind::Backward);
        let mut newer_serial = 0;
        assert!(!consume_window_seek_with_before_publish(
            &shared,
            &rt,
            &mut scratch,
            &mut current_pos,
            || {
                newer_serial = rt.request_seek(103, 1, 1, WindowSeekKind::Backward);
            },
        ));
        assert!(newer_serial > superseded_during_apply_serial);
        assert_eq!(current_pos, 107);
        assert_eq!(
            rt.applied_seek(),
            Some(AppliedWindowSeek {
                serial: superseded_during_apply_serial,
                result: WindowSeekResult::Superseded,
                audible_frame: 107,
                observed_generation: 1,
                observed_epoch: 1,
            })
        );
        assert!(consume_window_seek(
            &shared,
            &rt,
            &mut scratch,
            &mut current_pos,
        ));
        assert_eq!(current_pos, 103);
        assert_eq!(
            rt.applied_seek(),
            Some(AppliedWindowSeek {
                serial: newer_serial,
                result: WindowSeekResult::Applied,
                audible_frame: 103,
                observed_generation: 1,
                observed_epoch: 1,
            })
        );
        current_pos = 107;
        shared
            .playback_clock
            .callback
            .position_frames
            .store(107, Ordering::Release);

        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 100,
            produced_end_frame: 107,
            decode_state: StreamingDecodeState::EndOfStream,
        });
        shared.state.store(PlayerState::Playing);
        let mut eof_output = [1.0; 8];
        let eof_written = render_streaming_audio_output(
            &mut eof_output,
            &shared,
            &mut chain,
            &loudness,
            2,
            &mut None,
            &mut scratch,
            OutputPath::Direct,
            &mut current_pos,
            0,
        );
        assert_eq!(eof_written, 0);
        assert_eq!(eof_output, [0.0; 8]);
        assert_eq!(shared.state.load(), PlayerState::Stopped);
        assert_eq!(shared.playback_end_count.load(Ordering::Acquire), 1);
        assert_ne!(
            shared.event_flags.load(Ordering::Acquire) & EVENT_TRACK_EOF,
            0
        );
        assert!(shared.streaming_active.load(Ordering::Acquire));
    }

    #[test]
    fn v_gapless_swap_consumes_pending_rt_and_resets_position() {
        use crate::player::streaming::pcm_window::{PcmWindow, PcmWindowGeometry};
        use crate::player::streaming::rt_view::{
            ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
        };

        let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");

        // Active session at EOF.
        let active_parts = PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow)
            .expect("active window");
        let mut active_writer = active_parts.writer;
        let mut active_slot = active_writer
            .try_claim_owned(1, 0, 0)
            .expect("active claim");
        active_slot
            .append_interleaved(&vec![0.5; geometry.slot_samples()])
            .expect("append");
        active_slot.publish().expect("publish");
        let active_rt = Arc::new(StreamingRtView::new());
        active_rt.install_window(Some(active_parts.window));
        active_rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        active_rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: geometry.slot_frames() as u64,
            decode_state: StreamingDecodeState::EndOfStream,
        });

        // Pending preloaded session, Ready.
        let pending_parts = PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow)
            .expect("pending window");
        let mut pending_writer = pending_parts.writer;
        let mut pending_slot = pending_writer
            .try_claim_owned(1, 0, 0)
            .expect("pending claim");
        pending_slot
            .append_interleaved(&vec![0.25; geometry.slot_samples()])
            .expect("pending append");
        pending_slot.publish().expect("pending publish");
        let pending_rt = Arc::new(StreamingRtView::new());
        pending_rt.install_window(Some(pending_parts.window));
        pending_rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        pending_rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: geometry.slot_frames() as u64,
            decode_state: StreamingDecodeState::Ready,
        });

        let shared = SharedState::new();
        shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        pending_rt.publish_pending_preload_identity(
            super::super::streaming::rt_view::PendingPreloadIdentity {
                load_generation: 1,
                preload_generation: shared.preload_generation.load(Ordering::Acquire),
                queue_entry_id: Some(9),
            },
        );
        shared.load_generation.store(1, Ordering::Release);
        shared.streaming_active.store(true, Ordering::Release);
        shared.streaming_v2_enabled.store(true, Ordering::Release);
        shared.publish_streaming_v2_rt(Some(Arc::clone(&active_rt)));
        shared
            .streaming_pending_v2_rt
            .store(Some(Arc::clone(&pending_rt)));
        shared
            .streaming_pending_ready
            .store(true, Ordering::Release);
        shared
            .streaming_pending_generation
            .store(1, Ordering::Release);
        shared
            .streaming_pending_total_frames
            .store(2_000, Ordering::Release);
        shared
            .streaming_pending_channels
            .store(2, Ordering::Release);
        shared.total_frames.store(500, Ordering::Release);
        shared
            .playback_clock
            .callback
            .position_frames
            .store(geometry.slot_frames() as u64, Ordering::Release);
        shared.state.store(PlayerState::Playing);

        let mut scratch = CallbackScratch::new(2);
        let mut chain = DspChain::with_capacity(0, 44_100).expect("dsp chain");
        let loudness = Arc::new(AtomicLoudnessState::default());
        let mut current_pos = geometry.slot_frames();

        // The same callback renders the next track without inserting silence.
        let mut swap_frame = [1.0; 8];
        let written = assert_no_alloc::assert_no_alloc(|| {
            render_streaming_audio_output(
                &mut swap_frame,
                &shared,
                &mut chain,
                &loudness,
                2,
                &mut None,
                &mut scratch,
                OutputPath::Direct,
                &mut current_pos,
                0,
            )
        });
        assert_eq!(written, 8);
        assert!(swap_frame.iter().all(|s| (*s - 0.25).abs() < 0.000_1));
        assert!(shared.streaming_swap_requested.load(Ordering::Acquire));
        assert!(!shared.streaming_pending_ready.load(Ordering::Acquire));
        assert!(shared.streaming_pending_v2_rt.load_full().is_none());
        assert!(
            Arc::ptr_eq(
                shared.streaming_v2_rt.load_full().as_ref().unwrap(),
                &pending_rt
            ),
            "pending RT must be promoted to the active slot"
        );
        assert_eq!(shared.total_frames.load(Ordering::Acquire), 2_000);
        assert_eq!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Acquire),
            4
        );
        assert!(shared.gapless_swap_pending.load(Ordering::Acquire));
        // A cancel landing after the swap leaves the promoted identity for the
        // post-swap publication.
        crate::player::gapless::GaplessManager::cancel_preload(&shared);
        assert!(shared.gapless_swap_pending.load(Ordering::Acquire));
        assert_eq!(shared.pending_file_path.read().as_deref(), Some("next.wav"));
        assert_eq!(shared.pending_queue_entry_id(), Some(9));

        // Next callback renders from the swapped-in pending window at frame 4.
        shared
            .streaming_swap_requested
            .store(false, Ordering::Release);
        let mut next_output = [0.0; 8];
        let mut next_pos = 4;
        let second_written = assert_no_alloc::assert_no_alloc(|| {
            render_streaming_audio_output(
                &mut next_output,
                &shared,
                &mut chain,
                &loudness,
                2,
                &mut None,
                &mut scratch,
                OutputPath::Direct,
                &mut next_pos,
                0,
            )
        });
        assert_eq!(second_written, 8);
        assert!(next_output.iter().all(|s| (*s - 0.25).abs() < 0.000_1));
        assert_eq!(next_pos, 8);
        assert!(shared.streaming_active.load(Ordering::Acquire));
    }

    #[test]
    fn manual_promote_swaps_mid_track_and_consumes_the_request() {
        use crate::player::streaming::pcm_window::{PcmWindow, PcmWindowGeometry};
        use crate::player::streaming::rt_view::{
            ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
        };

        let geometry = PcmWindowGeometry::for_slot_count(2, 2).expect("geometry");

        // Active session is NOT at EOF: this is the case a manual next hits.
        let active_parts = PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow)
            .expect("active window");
        let mut active_writer = active_parts.writer;
        let mut active_slot = active_writer
            .try_claim_owned(1, 0, 0)
            .expect("active claim");
        active_slot
            .append_interleaved(&vec![0.5; geometry.slot_samples()])
            .expect("append");
        active_slot.publish().expect("publish");
        let active_rt = Arc::new(StreamingRtView::new());
        active_rt.install_window(Some(active_parts.window));
        active_rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        active_rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: geometry.slot_frames() as u64,
            // Still decoding: no natural boundary is available.
            decode_state: StreamingDecodeState::Ready,
        });

        let pending_parts = PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow)
            .expect("pending window");
        let mut pending_writer = pending_parts.writer;
        let mut pending_slot = pending_writer
            .try_claim_owned(1, 0, 0)
            .expect("pending claim");
        pending_slot
            .append_interleaved(&vec![0.25; geometry.slot_samples()])
            .expect("pending append");
        pending_slot.publish().expect("pending publish");
        let pending_rt = Arc::new(StreamingRtView::new());
        pending_rt.install_window(Some(pending_parts.window));
        pending_rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        pending_rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: geometry.slot_frames() as u64,
            decode_state: StreamingDecodeState::Ready,
        });

        let shared = SharedState::new();
        shared.load_generation.store(1, Ordering::Release);
        shared.preload_generation.store(1, Ordering::Release);
        pending_rt.publish_pending_preload_identity(
            super::super::streaming::rt_view::PendingPreloadIdentity {
                load_generation: 1,
                preload_generation: 1,
                queue_entry_id: None,
            },
        );
        shared.streaming_active.store(true, Ordering::Release);
        shared.streaming_v2_enabled.store(true, Ordering::Release);
        shared.publish_streaming_v2_rt(Some(Arc::clone(&active_rt)));
        shared
            .streaming_pending_v2_rt
            .store(Some(Arc::clone(&pending_rt)));
        shared
            .streaming_pending_ready
            .store(true, Ordering::Release);
        shared
            .streaming_pending_generation
            .store(1, Ordering::Release);
        shared
            .streaming_pending_total_frames
            .store(4_000, Ordering::Release);
        shared
            .streaming_pending_channels
            .store(2, Ordering::Release);
        shared.total_frames.store(9_000, Ordering::Release);
        shared.state.store(PlayerState::Playing);

        // Arm the request exactly as the control thread does, including the
        // generation it was admitted under.
        shared
            .streaming_promote_generation
            .store(1, Ordering::Release);
        shared
            .streaming_promote_outcome
            .store(OUTCOME_PENDING, Ordering::Release);
        shared
            .streaming_promote_requested
            .store(true, Ordering::Release);

        let mut scratch = CallbackScratch::new(2);
        let mut chain = DspChain::with_capacity(0, 44_100).expect("dsp chain");
        let loudness = Arc::new(AtomicLoudnessState::default());
        let mut current_pos = 0;

        let mut frame = [0.0; 8];
        let written = assert_no_alloc::assert_no_alloc(|| {
            render_streaming_audio_output(
                &mut frame,
                &shared,
                &mut chain,
                &loudness,
                2,
                &mut None,
                &mut scratch,
                OutputPath::Direct,
                &mut current_pos,
                0,
            )
        });

        // The swap happened and the promoted window is what rendered.
        assert_eq!(written, 8);
        assert!(
            frame.iter().all(|sample| (*sample - 0.25).abs() < 0.000_1),
            "promoted track must render, got {:?}",
            frame
        );
        assert_eq!(
            shared.streaming_promote_outcome.load(Ordering::Acquire),
            OUTCOME_ACTIVATED
        );
        assert!(
            !shared.streaming_promote_requested.load(Ordering::Acquire),
            "a served request must be disarmed, or the next callback swaps again"
        );
        assert!(Arc::ptr_eq(
            shared.streaming_v2_rt.load_full().as_ref().unwrap(),
            &pending_rt
        ));
        assert_eq!(shared.total_frames.load(Ordering::Acquire), 4_000);
        assert!(shared.streaming_swap_requested.load(Ordering::Acquire));

        // A later callback must not swap a second time: there is nothing pending.
        shared
            .streaming_swap_requested
            .store(false, Ordering::Release);
        let mut next_frame = [0.0; 8];
        let mut next_pos = current_pos;
        render_streaming_audio_output(
            &mut next_frame,
            &shared,
            &mut chain,
            &loudness,
            2,
            &mut None,
            &mut scratch,
            OutputPath::Direct,
            &mut next_pos,
            0,
        );
        assert!(next_frame
            .iter()
            .all(|sample| (*sample - 0.25).abs() < 0.000_1));
        assert_eq!(
            shared.streaming_promote_outcome.load(Ordering::Acquire),
            OUTCOME_ACTIVATED
        );
    }

    #[test]
    fn manual_promote_without_a_pending_slot_reports_abandoned() {
        let shared = SharedState::new();
        shared.load_generation.store(1, Ordering::Release);
        shared.streaming_active.store(true, Ordering::Release);
        shared.streaming_v2_enabled.store(true, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        shared
            .streaming_promote_generation
            .store(1, Ordering::Release);
        shared
            .streaming_promote_outcome
            .store(OUTCOME_PENDING, Ordering::Release);
        shared
            .streaming_promote_requested
            .store(true, Ordering::Release);

        let mut scratch = CallbackScratch::new(2);
        let mut chain = DspChain::with_capacity(0, 44_100).expect("dsp chain");
        let loudness = Arc::new(AtomicLoudnessState::default());
        let mut current_pos = 0;
        let mut frame = [0.0; 8];
        render_streaming_audio_output(
            &mut frame,
            &shared,
            &mut chain,
            &loudness,
            2,
            &mut None,
            &mut scratch,
            OutputPath::Direct,
            &mut current_pos,
            0,
        );

        // No pending publication exists, so the caller must stop waiting now
        // rather than burn its whole budget on a swap that cannot happen.
        // (The generation matches, so this exercises the swap's own rejection.)
        assert_eq!(
            shared.streaming_promote_outcome.load(Ordering::Acquire),
            OUTCOME_ABANDONED
        );
        assert!(!shared.streaming_promote_requested.load(Ordering::Acquire));
    }

    #[test]
    fn v_gapless_swap_ignores_stale_pending_generation() {
        use crate::player::streaming::pcm_window::{PcmWindow, PcmWindowGeometry};
        use crate::player::streaming::rt_view::{
            ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
        };

        let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");
        let active_parts = PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow)
            .expect("active window");
        let mut active_writer = active_parts.writer;
        let mut active_slot = active_writer
            .try_claim_owned(1, 0, 0)
            .expect("active claim");
        active_slot
            .append_interleaved(&vec![0.5; geometry.slot_samples()])
            .expect("append");
        active_slot.publish().expect("publish");
        let active_rt = Arc::new(StreamingRtView::new());
        active_rt.install_window(Some(active_parts.window));
        active_rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        active_rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: geometry.slot_frames() as u64,
            decode_state: StreamingDecodeState::EndOfStream,
        });

        let pending_parts = PcmWindow::create(geometry, 2, 0, DecodedMemoryOwner::ActiveWindow)
            .expect("pending window");
        let mut pending_writer = pending_parts.writer;
        let mut pending_slot = pending_writer
            .try_claim_owned(2, 0, 0)
            .expect("pending claim");
        pending_slot
            .append_interleaved(&vec![0.25; geometry.slot_samples()])
            .expect("append");
        pending_slot.publish().expect("publish");
        let pending_rt = Arc::new(StreamingRtView::new());
        pending_rt.install_window(Some(pending_parts.window));
        pending_rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        pending_rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: geometry.slot_frames() as u64,
            decode_state: StreamingDecodeState::Ready,
        });

        let shared = SharedState::new();
        shared.load_generation.store(2, Ordering::Release); // track changed
        shared.preload_generation.store(1, Ordering::Release);
        shared.streaming_v2_enabled.store(true, Ordering::Release);
        pending_rt.publish_pending_preload_identity(
            super::super::streaming::rt_view::PendingPreloadIdentity {
                load_generation: 1,
                preload_generation: 1,
                queue_entry_id: None,
            },
        );
        shared.publish_streaming_v2_rt(Some(Arc::clone(&active_rt)));
        shared
            .streaming_pending_v2_rt
            .store(Some(Arc::clone(&pending_rt)));
        shared
            .streaming_pending_ready
            .store(true, Ordering::Release);
        shared
            .streaming_pending_generation
            .store(1, Ordering::Release);
        shared
            .streaming_pending_total_frames
            .store(2_000, Ordering::Release);
        shared
            .streaming_pending_channels
            .store(2, Ordering::Release);
        shared
            .playback_clock
            .callback
            .position_frames
            .store(geometry.slot_frames() as u64, Ordering::Release);
        shared.state.store(PlayerState::Playing);

        let mut scratch = CallbackScratch::new(2);
        let mut chain = DspChain::with_capacity(0, 44_100).expect("dsp chain");
        let loudness = Arc::new(AtomicLoudnessState::default());
        let mut current_pos = geometry.slot_frames();
        let mut output = [1.0; 8];
        let written = render_streaming_audio_output(
            &mut output,
            &shared,
            &mut chain,
            &loudness,
            2,
            &mut None,
            &mut scratch,
            OutputPath::Direct,
            &mut current_pos,
            0,
        );
        assert_eq!(written, 0); // EOF path: no frames rendered
        assert_eq!(output, [0.0; 8]);
        // Stale pending stays owned until the control thread reaps it.
        assert!(!shared.streaming_swap_requested.load(Ordering::Acquire));
        assert!(shared.streaming_pending_v2_rt.load_full().is_some());
        assert_eq!(
            shared
                .streaming_pending_abandon_generation
                .load(Ordering::Acquire),
            1
        );
        assert!(!Arc::ptr_eq(
            shared.streaming_v2_rt.load_full().as_ref().unwrap(),
            &pending_rt
        ));
        assert_eq!(shared.state.load(), PlayerState::Stopped);
    }
    #[test]
    fn obsolete_gapless_promotion_preserves_new_active_track() {
        use super::super::streaming::rt_view::{ProducerSnapshot, StreamingDecodeState};
        let shared = SharedState::new();
        let old = Arc::new(StreamingRtView::new());
        let next = Arc::new(StreamingRtView::new());
        let pending = Arc::new(StreamingRtView::new());
        shared.load_generation.store(1, Ordering::Release);
        shared.preload_generation.store(1, Ordering::Release);
        shared
            .streaming_pending_generation
            .store(1, Ordering::Release);
        pending.publish_pending_preload_identity(
            super::super::streaming::rt_view::PendingPreloadIdentity {
                load_generation: 1,
                preload_generation: 1,
                queue_entry_id: None,
            },
        );
        pending.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: 1024,
            decode_state: StreamingDecodeState::Ready,
        });
        shared.streaming_pending_v2_rt.store(Some(pending));
        // Model a control-thread load replacing the active session after the
        // callback took its old RT guard but before it reached the boundary.
        shared.publish_streaming_v2_rt(Some(Arc::clone(&next)));
        shared.state.store(PlayerState::Playing);
        shared.total_frames.store(9000, Ordering::Release);
        let transition = try_activate_pending_v2(&shared, &mut CallbackScratch::new(2), &old);
        assert_eq!(transition, GaplessTransition::Obsolete);
        assert!(Arc::ptr_eq(
            shared.streaming_v2_rt.load().as_ref().unwrap(),
            &next
        ));
        assert_eq!(shared.state.load(), PlayerState::Playing);
        assert_eq!(shared.total_frames.load(Ordering::Acquire), 9000);
        assert_eq!(shared.playback_end_count.load(Ordering::Acquire), 0);
        assert_eq!(
            shared.event_flags.load(Ordering::Acquire) & EVENT_TRACK_EOF,
            0
        );
        assert!(!shared.streaming_swap_requested.load(Ordering::Acquire));
    }

    #[test]
    fn stale_v2_preload_failure_does_not_suppress_or_requeue_new_successor() {
        use super::super::streaming::rt_view::{
            PendingPreloadIdentity, ProducerSnapshot, StreamingDecodeState,
        };

        let shared = SharedState::new();
        shared.load_generation.store(4, Ordering::Release);
        shared.preload_generation.store(10, Ordering::Release);
        shared
            .streaming_pending_generation
            .store(4, Ordering::Release);
        shared.set_pending_queue_entry_id(Some(18));
        let old_pending = Arc::new(StreamingRtView::new());
        old_pending.publish_pending_preload_identity(PendingPreloadIdentity {
            load_generation: 4,
            preload_generation: 9,
            queue_entry_id: Some(17),
        });
        old_pending.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: 0,
            decode_state: StreamingDecodeState::Failed,
        });
        shared
            .streaming_pending_v2_rt
            .store(Some(Arc::clone(&old_pending)));

        let mut scratch = CallbackScratch::new(2);
        let transition =
            try_activate_pending_v2(&shared, &mut scratch, &Arc::new(StreamingRtView::new()));

        assert_eq!(transition, GaplessTransition::Unavailable);
        assert_eq!(scratch.pending_abandon_generation, 9);
        assert!(!shared.preload_failed_for_load(4));
        assert_eq!(shared.failed_preload_entry_for_load(4), None);
        assert!(shared.lock_preload_publication(9).is_none());
        assert!(shared.claim_staged_preload());
        assert!(Arc::ptr_eq(
            shared.streaming_pending_v2_rt.load().as_ref().unwrap(),
            &old_pending
        ));
    }

    #[test]
    fn gapless_boundary_preserves_a_later_user_seek() {
        let shared = SharedState::new();
        let boundary = shared.begin_gapless_track(|| shared.request_seek_to_frame(123));
        assert!(!publish_callback_position(&shared, 4, boundary));
        assert_eq!(shared.position_frames(), 123);
        let (user, consumed) = shared.playback_clock.consume_pending_seek();
        assert!(user > boundary && consumed);
        assert_eq!(shared.position_frames(), 123);
    }

    #[test]
    fn buffered_gapless_keeps_tail_and_head_in_same_shaped_callback() {
        let shared = SharedState::new();
        shared.state.store(PlayerState::Playing);
        shared.audio_buffer.store(Arc::new(vec![0.5; 4]));
        shared.total_frames.store(2, Ordering::Release);
        shared.pending_buffer.store(Some(Arc::new(vec![0.25; 16])));
        shared.pending_total_frames.store(8, Ordering::Release);
        shared.pending_channels.store(2, Ordering::Release);
        shared.pending_sample_rate.store(44100, Ordering::Release);
        shared.pending_ready.store(true, Ordering::Release);
        let loudness = Arc::new(AtomicLoudnessState::default());
        let mut chain = DspChain::with_capacity(0, 44100).unwrap();
        let params = Arc::new(AtomicNoiseShaperParams::new());
        params.set_enabled(true);
        params.set_bits(16);
        let mut shaper = FinalNoiseShaper::new(2, 44100, params).unwrap();
        let (tx, _) = crossbeam::channel::bounded(4);
        let mut scratch = CallbackScratch::new(2);
        scratch.final_output.resize(8, 0.9);
        let mut output = [0.; 8];
        assert_no_alloc::assert_no_alloc(|| {
            audio_callback_lockfree(
                &mut output,
                &shared,
                &mut chain,
                Some(&mut shaper),
                &loudness,
                &tx,
                2,
                &mut None,
                &mut scratch,
            )
        });
        assert!(output[..4].iter().all(|value| (*value - 0.5).abs() < 0.001));
        assert!(output[4..]
            .iter()
            .all(|value| (*value - 0.25).abs() < 0.001));
        assert_eq!(shared.position_frames(), 2);
        assert!(!shared.dsp_reset_pending.load(Ordering::Acquire));
    }

    #[test]
    fn pending_open_waits_at_eof_and_source_seek_does_not_end_track() {
        use crate::player::streaming::rt_view::{
            ProducerSnapshot, StreamingDecodeState, WindowIdentitySnapshot,
        };
        let shared = SharedState::new();
        let rt = Arc::new(StreamingRtView::new());
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: false,
        });
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: 0,
            decode_state: StreamingDecodeState::EndOfStream,
        });
        shared.streaming_v2_enabled.store(true, Ordering::Release);
        shared.publish_streaming_v2_rt(Some(rt.clone()));
        shared.state.store(PlayerState::Playing);
        let mut chain = DspChain::with_capacity(0, 44100).unwrap();
        let loudness = Arc::new(AtomicLoudnessState::default());
        let mut scratch = CallbackScratch::new(2);
        let mut output = [1.; 8];
        let mut position = 0;
        render_streaming_audio_output(
            &mut output,
            &shared,
            &mut chain,
            &loudness,
            2,
            &mut None,
            &mut scratch,
            OutputPath::Direct,
            &mut position,
            0,
        );
        assert_eq!(shared.state.load(), PlayerState::Playing);
        assert_eq!(shared.playback_end_count.load(Ordering::Acquire), 0);
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        shared.begin_preload("next.wav".into(), None).unwrap();
        render_streaming_audio_output(
            &mut output,
            &shared,
            &mut chain,
            &loudness,
            2,
            &mut None,
            &mut scratch,
            OutputPath::Direct,
            &mut position,
            0,
        );
        assert_eq!(shared.state.load(), PlayerState::Playing);
        assert_eq!(shared.playback_end_count.load(Ordering::Acquire), 0);
    }

    #[test]
    fn spectrum_is_demand_driven_and_preserves_large_callback_continuity() {
        let shared = SharedState::new();
        let mut scratch = CallbackScratch::new(2);
        let (tx, rx) = crossbeam::channel::bounded(8);
        let data = vec![0.5; 2400];
        publish_spectrum_batch(&data, &tx, &mut scratch, 2, data.len(), &shared, 48000);
        assert!(rx.is_empty());
        shared.request_spectrum();
        publish_spectrum_batch(&data, &tx, &mut scratch, 2, data.len(), &shared, 48000);
        let batches: Vec<_> = rx.try_iter().collect();
        assert_eq!(
            batches
                .iter()
                .map(|batch| batch.as_slice().len())
                .sum::<usize>(),
            1200
        );
        assert_eq!(
            batches
                .iter()
                .map(|batch| batch.sequence)
                .collect::<Vec<_>>(),
            vec![1200, 1712, 2224]
        );
        assert!(batches.iter().all(|batch| batch.sample_rate == 48000));
    }
}
