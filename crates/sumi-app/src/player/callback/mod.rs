//! Realtime callback entry and off-thread construction of per-output storage.
//! Control-side chain/kernel construction lives in player::dsp.
use crate::player::{
    spectrum::SpectrumBatch,
    state::{PlayerState, SharedState},
};
use crate::processor::{AtomicLoudnessState, DspChain, StreamingProcessor, StreamingResampler};
use crossbeam::channel::Sender;
use std::sync::{atomic::Ordering, Arc};

mod output;
mod render;
pub(super) mod source;
mod spectrum;
mod stages;
mod transport;

pub use output::FinalNoiseShaper;
use output::OutputPath;
use render::render_audio_output;
pub(crate) use render::RenderContext;
use stages::{rebuild_dsp_chain_if_requested, reset_dsp_state_if_requested};
use transport::{consume_pending_seek_slot, request_gapless_preload_if_needed};

pub const AUDIO_PROCESS_BUFFER_FRAMES: usize = 8192;
pub const AUDIO_RESAMPLE_BUFFER_FRAMES: usize = 16384;
const MIN_RESAMPLE_SOURCE_FRAMES: usize = 256;

pub struct CallbackScratch {
    source: source::SourceState,
    output: output::OutputState,
    spectrum: spectrum::SpectrumPublisher,
    gapless: transport::GaplessState,
}

pub struct CallbackContext<'a> {
    pub shared: &'a SharedState,
    pub dsp_chain: &'a mut DspChain,
    pub final_noise_shaper: Option<&'a mut FinalNoiseShaper>,
    pub loudness_state: &'a Arc<AtomicLoudnessState>,
    pub spectrum_tx: &'a Sender<SpectrumBatch>,
    pub channels: usize,
    pub resampler: &'a mut Option<StreamingResampler>,
    pub scratch: &'a mut CallbackScratch,
}
impl CallbackScratch {
    /// Allocate callback storage off the realtime thread.
    pub fn new(channels: usize) -> Self {
        Self {
            source: source::SourceState::new(channels),
            output: output::OutputState::new(channels),
            spectrum: spectrum::SpectrumPublisher::new(),
            gapless: transport::GaplessState::default(),
        }
    }
    pub(crate) fn attach_stretch(
        &mut self,
        shared: &Arc<SharedState>,
        rate: u32,
        channels: usize,
    ) -> Result<(), String> {
        self.source.attach_stretch(shared, rate, channels)
    }
    #[cfg(test)]
    pub(crate) fn source_sample_for_test(&self) -> f64 {
        self.source
            .process_buffer
            .first()
            .copied()
            .unwrap_or(f64::NAN)
    }
    #[cfg(test)]
    pub(crate) fn has_cached_window_for_test(&self) -> bool {
        self.source.has_cached_window()
    }
    /// Reserve the backend's maximum chunk before entering the callback.
    pub fn reserve_resample_leftover(&mut self, max_chunk_samples: usize) {
        self.output.reserve_resample_leftover(max_chunk_samples);
    }
    fn refresh_generation(
        &mut self,
        shared: &SharedState,
        resampler: &mut Option<StreamingResampler>,
        generation: u64,
    ) {
        if !self.source.refresh_generation(generation) {
            return;
        }
        self.output.reset();
        if let Some(rs) = resampler {
            if rs.reset().is_err() {
                shared.mark_dsp_stage_error();
            }
        }
        self.gapless.reset_wait();
    }
}

/// Main audio callback for cpal output stream (lock-free)
///
/// Zero-Mutex audio processing:
/// - `dsp_chain`: exclusively owned by this closure (&mut), no lock needed
/// - Parameters: read atomically from shared AtomicXxxParams
pub fn audio_callback_lockfree(data: &mut [f32], context: CallbackContext<'_>) {
    let CallbackContext {
        shared,
        dsp_chain,
        mut final_noise_shaper,
        loudness_state,
        spectrum_tx,
        channels,
        resampler,
        scratch,
    } = context;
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
        && shared
            .streaming
            .windowed_streaming_enabled
            .load(Ordering::Acquire)
    {
        let rt = shared.streaming.windowed_session_rt.load();
        if let Some(rt) = rt.as_ref() {
            scratch.refresh_generation(shared, resampler, rt.identity().generation);
            let mut position = shared.position_frames().min(usize::MAX as u64) as usize;
            if scratch
                .source
                .consume_window_seek(shared, rt, &mut position)
            {
                shared.reset_render_clock(position as u64);
                shared
                    .preload
                    .dsp_reset_pending
                    .store(true, Ordering::Release);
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
        &mut scratch.output,
    );
    shared.mark_output_callback_activity();
    if shared.state.load() == PlayerState::Paused {
        scratch.source.sync_paused(shared);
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
    if shared.loading.is_loading.load(Ordering::Acquire)
        && !shared.streaming.streaming_active.load(Ordering::Acquire)
    {
        shared.mark_output_callback_silenced_loading();
        data.fill(0.0);
        return;
    }
    if shared
        .output_runtime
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
    let streaming_active = shared.streaming.streaming_active.load(Ordering::Acquire);
    // Trigger preload before the active window reaches its natural boundary.
    let windowed_streaming = shared
        .streaming
        .windowed_streaming_enabled
        .load(Ordering::Acquire);
    if !streaming_active || windowed_streaming {
        request_gapless_preload_if_needed(shared, total, current_pos);
    }

    let samples_written = render_audio_output(
        data,
        RenderContext {
            shared,
            dsp_chain,
            loudness_state,
            channels,
            resampler,
            scratch,
            output_path,
            current_pos: &mut current_pos,
            observed_seek_serial,
            streaming: streaming_active,
        },
    );

    scratch
        .output
        .finish(data, channels, output_path, final_noise_shaper, shared);

    let spectrum_rate = if resampler.is_some() {
        shared
            .output_runtime
            .active_stream_output_sample_rate
            .load(Ordering::Acquire)
    } else {
        shared.sample_rate.load(Ordering::Acquire)
    };
    scratch.spectrum.publish(
        data,
        spectrum_tx,
        channels,
        samples_written,
        shared,
        spectrum_rate.max(1) as u32,
    );
}

#[cfg(test)]
mod stretch_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod toolbox_perf_tests;
