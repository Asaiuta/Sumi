//! Realtime adoption and reset of already-built DSP stages.
use super::output::{output_sample_rate, FinalNoiseShaper, OutputState};
use crate::player::state::{RetiredAudioResource, SharedState};
use crate::processor::{DspChain, StreamingProcessor, StreamingResampler};
use std::sync::atomic::Ordering;
pub(super) fn rebuild_dsp_chain_if_requested(
    shared: &SharedState,
    dsp_chain: &mut DspChain,
    final_noise_shaper: Option<&mut FinalNoiseShaper>,
    resampler: &Option<StreamingResampler>,
) {
    if !shared.dsp.dsp_needs_rebuild.load(Ordering::Acquire) {
        return;
    }
    let Some(credit) = shared.try_reserve_audio_resource() else {
        return;
    };
    if shared
        .dsp
        .dsp_needs_rebuild
        .compare_exchange(true, false, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        drop(credit);
        return;
    }

    if let Some(new_chain) = shared.dsp.pending_dsp_chain.pop() {
        // Swap the old chain out and offload its drop: freeing a DspChain (and its
        // processors' buffers) on the audio thread would hit the allocator.
        let retired_chain = std::mem::replace(dsp_chain, new_chain);
        shared.retire_audio_resource(
            credit,
            RetiredAudioResource::Chain {
                _chain: retired_chain,
            },
        );
    } else {
        drop(credit);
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
        if noise_shaper.set_sample_rate(output_rate).is_err() || noise_shaper.reset().is_err() {
            shared.mark_dsp_stage_error();
        }
    }
}

pub(super) fn reset_dsp_state_if_requested(
    shared: &SharedState,
    dsp_chain: &mut DspChain,
    final_noise_shaper: Option<&mut FinalNoiseShaper>,
    resampler: &mut Option<StreamingResampler>,
    output: &mut OutputState,
) {
    if shared
        .preload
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
        if noise_shaper.reset().is_err() {
            shared.mark_dsp_stage_error();
        }
    }
    if let Some(ref mut rs) = resampler {
        if rs.reset().is_err() {
            shared.mark_dsp_stage_error();
        }
    }
    output.reset();
}
