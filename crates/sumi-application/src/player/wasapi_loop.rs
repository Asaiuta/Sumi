//! Windows WASAPI exclusive command loop.
//!
//! CPAL stream setup stays in `output_stream`; this module owns the Windows-only
//! exclusive backend lifecycle and delegates shared command semantics to
//! `command_handlers`.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::callback::CallbackScratch;
use super::command_handlers::{AudioCommandBackend, AudioCommandFlow, mark_playback_started};
use super::dsp::LockfreeDspContext;
use super::settings_runtime::OutputSettingsRequest;
use super::state::{PlayerState, SharedState};
use crate::config::{PhaseResponse, ResampleQuality};
use crate::processor::AtomicLoudnessState;
use crate::wasapi_output::{DspCallbackEvent, WasapiExclusivePlayer};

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
    fn seek(&mut self, frame: u64) -> Result<(), String> {
        let player = self
            .player
            .as_ref()
            .ok_or_else(|| "WASAPI output is not active".to_string())?;
        player.seek(frame)
    }
    fn stop(&mut self, shared: &SharedState) {
        drop(self.player.take());
        shared.clear_active_output_stream();
    }
    fn stop_for_load(&mut self, shared: &SharedState) {
        self.stop(shared);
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

pub(super) fn handle_wasapi_exclusive(
    shared_state: &Arc<SharedState>,
    dsp_ctx: &Arc<LockfreeDspContext>,
    loudness_state: &Arc<AtomicLoudnessState>,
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

    let dsp_callback =
        match build_wasapi_callback(shared_state, dsp_ctx, loudness_state, sample_rate, channels) {
            Ok(callback) => callback,
            Err(error) => {
                shared_state
                    .settings_runtime
                    .acknowledge_output(output_request, Err(error.clone()));
                log::error!("Failed to build WASAPI DSP callback: {error}");
                *shared_state.loading.load_error.write() = Some(error);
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
    sample_rate: u32,
    channels: usize,
) -> Result<crate::wasapi_output::DspCallback, String> {
    let cb_shared = Arc::clone(shared_state);
    let cb_loudness_state = Arc::clone(loudness_state);

    let mut callback_scratch = CallbackScratch::new(channels);
    callback_scratch.attach_stretch(shared_state, sample_rate, channels)?;

    let (mut wasapi_dsp_chain, convolver_control) =
        dsp_ctx.build_dsp_chain(channels, sample_rate)?;
    dsp_ctx.register_convolver_control(convolver_control, sample_rate);

    let mut unused_resampler = None;

    Ok(Box::new(move |event| match event {
        DspCallbackEvent::Render(data, cb_channels) => {
            super::callback::audio_callback_lockfree_deferred(
                data,
                crate::player::CallbackContext {
                    shared: &cb_shared,
                    dsp_chain: &mut wasapi_dsp_chain,
                    final_noise_shaper: None,
                    loudness_state: &cb_loudness_state,
                    channels: cb_channels,
                    resampler: &mut unused_resampler,
                    scratch: &mut callback_scratch,
                },
            );
            cb_shared.state.load() == PlayerState::Stopped
        }
        DspCallbackEvent::Finalize(data, channels, sample_rate, silence) => {
            *silence = callback_scratch.transition.fade.apply_output(
                &cb_shared.fade,
                data,
                channels,
                sample_rate,
            );
            false
        }
        DspCallbackEvent::Commit => {
            callback_scratch
                .transition
                .fade
                .publish_acknowledgement(&cb_shared.fade);
            false
        }
    }))
}
