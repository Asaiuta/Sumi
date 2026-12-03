//! Realtime adoption and reset of already-built DSP stages.
use super::output::{FinalNoiseShaper, OutputState};
use crate::player::state::SharedState;
use crate::processor::{DspChain, StreamingProcessor, StreamingResampler};
use std::sync::atomic::Ordering;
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
