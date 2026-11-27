//! Windows WASAPI exclusive command loop.
//!
//! CPAL stream setup stays in `output_stream`; this module owns the Windows-only
//! exclusive backend lifecycle and delegates shared command semantics to
//! `command_handlers`.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use crossbeam::channel::Sender;

use super::callback::{audio_callback_lockfree, CallbackScratch, LockfreeDspContext};
use super::command_handlers::{mark_playback_started, AudioCommandBackend, AudioCommandFlow};
use super::settings_runtime::OutputSettingsRequest;
use super::spectrum::SpectrumBatch;
use super::state::{PlayerState, SharedState};
use crate::config::{PhaseResponse, ResampleQuality};
use crate::processor::{AtomicDynamicLoudnessTelemetry, AtomicLoudnessState};
use crate::wasapi_output::{WasapiExclusivePlayer, WasapiState};

const WASAPI_STARTUP_POLL: Duration = Duration::from_millis(10);
const MAX_WASAPI_STARTUP_POLLS: usize = 300;

pub(super) enum WasapiPlaybackOutcome {
    Started(WasapiExclusivePlayer),
    Failed,
    Fallback,
}

pub(super) struct WasapiCommandBackend<'a> {
    pub player: &'a mut Option<WasapiExclusivePlayer>,
}

impl AudioCommandBackend for WasapiCommandBackend<'_> {
    fn play(&mut self, shared: &SharedState) -> AudioCommandFlow {
        if shared.settings_runtime.requires_output_rebuild()
            || !shared.active_output_stream_matches_current()
        {
            return self.recover_playback(shared);
        }
        if self
            .player
            .as_ref()
            .is_some_and(|player| player.play().is_ok())
        {
            shared.mark_stream_play_returned();
            shared.mark_active_output_stream_running();
            mark_playback_started(shared);
            AudioCommandFlow::Continue
        } else {
            self.recover_playback(shared)
        }
    }
    fn pause(&mut self, shared: &SharedState) {
        if let Some(player) = self.player.as_ref() {
            let _ = player.pause();
        }
        shared.mark_active_output_stream_paused();
    }
    fn seek(&mut self, frame: u64) {
        if let Some(player) = self.player.as_ref() {
            let _ = player.seek(frame);
        }
    }
    fn stop(&mut self, shared: &SharedState) {
        drop(self.player.take());
        shared.clear_active_output_stream();
    }
    fn stop_for_load(&mut self, shared: &SharedState) {
        self.stop(shared);
    }
    fn replay_playback_progress(&mut self, shared: &SharedState) -> AudioCommandFlow {
        self.play(shared)
    }
    fn recover_playback(&mut self, shared: &SharedState) -> AudioCommandFlow {
        self.stop(shared);
        AudioCommandFlow::StartPlayback
    }
    fn shutdown(&mut self, shared: &SharedState) {
        self.stop(shared);
    }
    fn output_label(&self) -> &'static str {
        "WASAPI path"
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_wasapi_exclusive(
    shared_state: &Arc<SharedState>,
    dsp_ctx: &Arc<LockfreeDspContext>,
    loudness_state: &Arc<AtomicLoudnessState>,
    spectrum_tx: &Sender<SpectrumBatch>,
    resample_quality: ResampleQuality,
    phase_response: PhaseResponse,
    output_request: OutputSettingsRequest,
) -> WasapiPlaybackOutcome {
    log::info!("Starting TRUE WASAPI exclusive mode playback...");

    let sample_rate = shared_state.sample_rate.load(Ordering::Relaxed) as u32;
    let channels = shared_state.channels.load(Ordering::Relaxed) as usize;

    if channels == 0 {
        shared_state.settings_runtime.acknowledge_output(
            output_request,
            Err("Invalid output channel count".to_string()),
        );
        log::error!("Invalid channels");
        shared_state.state.store(PlayerState::Stopped);
        return WasapiPlaybackOutcome::Failed;
    }

    let dsp_callback = match build_wasapi_callback(
        shared_state,
        dsp_ctx,
        loudness_state,
        spectrum_tx,
        sample_rate,
        channels,
    ) {
        Ok(callback) => callback,
        Err(error) => {
            shared_state
                .settings_runtime
                .acknowledge_output(output_request, Err(error.clone()));
            log::error!("Failed to build WASAPI DSP callback: {error}");
            *shared_state.load_error.write() = Some(error);
            shared_state.state.store(PlayerState::Stopped);
            return WasapiPlaybackOutcome::Failed;
        }
    };
    let wasapi_device_id = output_request.device_id;

    shared_state.mark_stream_build_started();
    match WasapiExclusivePlayer::new(
        wasapi_device_id,
        sample_rate,
        channels,
        resample_quality,
        phase_response,
        Arc::clone(&dsp_ctx.noise_shaper_params),
        dsp_callback,
    ) {
        Ok(wasapi_player) => {
            shared_state.mark_stream_build_finished();
            if let Err(error) = wasapi_player.play() {
                log::error!("WASAPI start failed: {error}");
                return WasapiPlaybackOutcome::Fallback;
            }
            shared_state.mark_stream_play_returned();
            let paused = shared_state.state.load() == PlayerState::Paused;
            if paused {
                let _ = wasapi_player.pause();
            } else {
                mark_playback_started(shared_state);
            }
            if !wait_for_wasapi_start(&wasapi_player) {
                log::warn!("WASAPI did not start; falling back to shared output");
                return WasapiPlaybackOutcome::Fallback;
            }
            let wasapi_shared = wasapi_player.shared_state();
            let Some(output) = wasapi_shared.started_output.write().take() else {
                return WasapiPlaybackOutcome::Fallback;
            };
            if !wasapi_shared.is_active.load(Ordering::Acquire) {
                return WasapiPlaybackOutcome::Fallback;
            }
            shared_state.mark_active_output_stream_with_settings(
                sample_rate,
                output.sample_rate,
                channels,
                usize::from(output.channels),
                output_request,
            );
            shared_state.publish_output(Some(output));
            if paused {
                shared_state.mark_active_output_stream_paused();
            }
            shared_state
                .settings_runtime
                .acknowledge_output(output_request, Ok(()));
            WasapiPlaybackOutcome::Started(wasapi_player)
        }
        Err(e) => {
            shared_state.mark_stream_build_finished();
            log::error!(
                "Failed to create WASAPI player: {}. Falling back to cpal.",
                e
            );
            WasapiPlaybackOutcome::Fallback
        }
    }
}

fn build_wasapi_callback(
    shared_state: &Arc<SharedState>,
    dsp_ctx: &Arc<LockfreeDspContext>,
    loudness_state: &Arc<AtomicLoudnessState>,
    spectrum_tx: &Sender<SpectrumBatch>,
    sample_rate: u32,
    channels: usize,
) -> Result<crate::wasapi_output::DspCallback, String> {
    let cb_shared = Arc::clone(shared_state);
    let cb_loudness_state = Arc::clone(loudness_state);
    let cb_spectrum_tx = spectrum_tx.clone();

    let mut callback_scratch = CallbackScratch::new(channels);
    callback_scratch.attach_stretch(shared_state, sample_rate, channels)?;

    let (mut wasapi_dsp_chain, convolver_control) =
        LockfreeDspContext::build_dsp_chain_with_eq_preamp(
            channels,
            sample_rate,
            Arc::clone(&dsp_ctx.eq_params),
            Arc::clone(&dsp_ctx.saturation_params),
            Arc::clone(&dsp_ctx.crossfeed_params),
            Arc::clone(&dsp_ctx.limiter_params),
            Arc::clone(&dsp_ctx.volume_params),
            Arc::clone(&dsp_ctx.noise_shaper_params),
            Arc::clone(&dsp_ctx.dynamic_loudness_params),
            Arc::new(AtomicDynamicLoudnessTelemetry::new()),
            dsp_ctx.convolver_is_enabled(),
            Arc::clone(&dsp_ctx.eq_preamp_params),
        )?;
    dsp_ctx.register_convolver_control(convolver_control, sample_rate);

    let mut unused_resampler = None;

    Ok(Box::new(
        move |data: &mut [f32], cb_channels: usize| -> bool {
            audio_callback_lockfree(
                data,
                &cb_shared,
                &mut wasapi_dsp_chain,
                None,
                &cb_loudness_state,
                &cb_spectrum_tx,
                cb_channels,
                &mut unused_resampler,
                &mut callback_scratch,
            );

            cb_shared.state.load() == PlayerState::Stopped
        },
    ))
}

fn wait_for_wasapi_start(wasapi_player: &WasapiExclusivePlayer) -> bool {
    let mut wait_count = 0;
    while wasapi_player.get_state() == WasapiState::Stopped && wait_count < MAX_WASAPI_STARTUP_POLLS
    {
        std::thread::sleep(WASAPI_STARTUP_POLL);
        wait_count += 1;
    }

    wasapi_player.get_state() != WasapiState::Stopped
}
