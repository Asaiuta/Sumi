//! Owns output endpoints, negotiation, idle release, and recovery.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use cpal::traits::StreamTrait;

use super::output_watchdog::OutputWatchdog;
use crate::config::PhaseResponse;
use crate::player::command_handlers::{
    AudioCommandFlow, CpalCommandBackend, SharedAudioCommandContext, handle_audio_command,
    park_output_stream_for_recovery,
};
use crate::player::dsp::LockfreeDspContext;
use crate::player::output_stream::{
    BuiltOutputStream, OutputNegotiationCache, OutputStreamContext, ResamplerConfig,
    activate_started_stream, build_fallback_output_stream, build_requested_output_stream,
    detect_output_bits, prepare_playback_output, refresh_cpal_output,
};
use crate::player::state::{AudioCommand, EVENT_PLAYBACK_PAUSED, PlayerState, SharedState};
#[cfg(windows)]
use crate::player::wasapi_loop::{
    WasapiCommandBackend, WasapiPlaybackOutcome, handle_wasapi_exclusive,
};
use crate::processor::AtomicLoudnessState;

pub(super) struct OutputController {
    stream: Option<BuiltOutputStream>,
    #[cfg(windows)]
    exclusive_player: Option<crate::wasapi_output::WasapiExclusivePlayer>,
    watchdog: OutputWatchdog,
    negotiation: OutputNegotiationCache,
    parked_streams: Vec<BuiltOutputStream>,
    shared_state: Arc<SharedState>,
    dsp_ctx: Arc<LockfreeDspContext>,
    loudness_state: Arc<AtomicLoudnessState>,
    phase_response: PhaseResponse,
}

impl OutputController {
    pub(super) fn new(
        shared_state: Arc<SharedState>,
        dsp_ctx: Arc<LockfreeDspContext>,
        loudness_state: Arc<AtomicLoudnessState>,
        phase_response: PhaseResponse,
    ) -> Self {
        Self {
            stream: None,
            #[cfg(windows)]
            exclusive_player: None,
            watchdog: OutputWatchdog::new(),
            negotiation: OutputNegotiationCache::default(),
            parked_streams: Vec::new(),
            shared_state,
            dsp_ctx,
            loudness_state,
            phase_response,
        }
    }

    pub(super) fn refresh(&mut self) {
        refresh_cpal_output(&mut self.stream, &self.shared_state);
        #[cfg(windows)]
        self.reap_finished_exclusive_output();
    }

    pub(super) fn handle_command(
        &mut self,
        command: AudioCommand,
        context: &SharedAudioCommandContext<'_>,
    ) -> AudioCommandFlow {
        #[cfg(windows)]
        if self.exclusive_player.is_some() {
            let mut backend = WasapiCommandBackend {
                player: &mut self.exclusive_player,
            };
            return handle_audio_command(command, &mut backend, context);
        }
        let mut backend = CpalCommandBackend::new(&mut self.stream, &mut self.parked_streams);
        handle_audio_command(command, &mut backend, context)
    }

    pub(super) fn seek(&self, frame: u64) -> Result<(), String> {
        #[cfg(windows)]
        if let Some(player) = self.exclusive_player.as_ref() {
            return player.seek(frame);
        }
        #[cfg(not(windows))]
        let _ = frame;
        Ok(())
    }

    /// Join output callbacks before the runtime drains callback-owned resources
    /// and asks the session owner to unpublish and retire its producers.
    pub(super) fn quiesce(&mut self) {
        #[cfg(windows)]
        drop(self.exclusive_player.take());
        drop(self.stream.take());
        self.release_parked_streams();
    }

    /// Reopen a changed system-default endpoint without changing the user's
    /// pause intent. Application policy is applied before submitting this command.
    pub(super) fn reinitialize(&mut self) {
        if let Some(stream) = self.stream.take() {
            pause_output_before_drop(&stream, "reinitializing the output endpoint");
            drop(stream);
        }
        #[cfg(windows)]
        drop(self.exclusive_player.take());
        self.release_parked_streams();
        self.shared_state.clear_active_output_stream();
        if matches!(
            self.shared_state.state.load(),
            PlayerState::Playing | PlayerState::Paused
        ) {
            self.start();
        }
    }

    fn pause_before_recovery(&self) {
        let shared = &self.shared_state;
        if !shared
            .output_runtime
            .pause_on_device_switch
            .load(Ordering::Acquire)
            || shared.state.load() != PlayerState::Playing
        {
            return;
        }
        if let Some(stream) = self.stream.as_ref() {
            pause_output_before_drop(stream, "pausing before output recovery");
        }
        #[cfg(windows)]
        if let Some(player) = self.exclusive_player.as_ref()
            && let Err(error) = player.pause()
        {
            log::warn!("Failed to pause WASAPI output before recovery: {error}");
        }
        shared.state.store(PlayerState::Paused);
        shared
            .events
            .event_flags
            .fetch_or(EVENT_PLAYBACK_PAUSED, Ordering::Release);
    }

    pub(super) fn start(&mut self) {
        self.watchdog.started(Instant::now());
        #[cfg(windows)]
        if let Some(player) = self.exclusive_player.take() {
            drop(player);
            self.shared_state.clear_active_output_stream();
        }
        let output_request = *self.shared_state.settings_runtime.output_requested.read();

        #[cfg(windows)]
        if output_request.exclusive_mode {
            if let Some(stream) = self.stream.take() {
                pause_output_before_drop(&stream, "switching output modes");
                drop(stream);
            }
            self.release_parked_streams();
            self.shared_state.clear_active_output_stream();
            match handle_wasapi_exclusive(
                &self.shared_state,
                &self.dsp_ctx,
                &self.loudness_state,
                self.shared_state.resample_quality(),
                self.phase_response,
                output_request,
            ) {
                WasapiPlaybackOutcome::Started(player) => {
                    self.exclusive_player = Some(player);
                    return;
                }
                WasapiPlaybackOutcome::Failed => return,
                WasapiPlaybackOutcome::Fallback => {}
            }
        }

        self.shared_state.mark_output_prepare_started();
        let output_plan = match prepare_playback_output(
            &self.shared_state,
            output_request,
            &mut self.negotiation,
        ) {
            Some(output_plan) => {
                self.shared_state.mark_output_prepare_finished();
                output_plan
            }
            None => {
                self.shared_state.mark_output_prepare_finished();
                self.shared_state.settings_runtime.acknowledge_output(
                    output_request,
                    Err("Output device or channel configuration is unavailable".to_string()),
                );
                return;
            }
        };

        let stream_context = OutputStreamContext {
            shared_state: &self.shared_state,
            dsp_ctx: &self.dsp_ctx,
            loudness_state: &self.loudness_state,
        };
        let actual_output = crate::player::settings_runtime::OutputSettingsRequest {
            device_id: if output_plan.requested_device_selected {
                output_request.device_id
            } else {
                None
            },
            exclusive_mode: false,
            ..output_request
        };
        let output_result = if output_request.exclusive_mode {
            Err("Exclusive output was unavailable; using shared output".to_string())
        } else if !output_plan.requested_device_selected {
            Err("Requested output device was unavailable; using the default device".to_string())
        } else {
            Ok(())
        };

        self.shared_state.mark_stream_build_started();
        let requested = build_requested_output_stream(
            &output_plan,
            &stream_context,
            ResamplerConfig {
                phase_response: self.phase_response,
                quality: self.shared_state.resample_quality(),
            },
        )
        .and_then(|s| {
            self.shared_state.mark_stream_build_finished();
            activate_started_stream(&mut self.stream, s, &self.shared_state, actual_output)
        });

        let used_fallback = match requested {
            Ok(()) => false,
            Err(error) => {
                log::error!(
                    "Failed to start stream: {}. Trying device default config...",
                    error
                );

                let fallback = build_fallback_output_stream(
                    &output_plan,
                    &stream_context,
                    ResamplerConfig {
                        phase_response: self.phase_response,
                        quality: self.shared_state.resample_quality(),
                    },
                )
                .and_then(|s| {
                    self.shared_state.mark_stream_build_finished();
                    activate_started_stream(&mut self.stream, s, &self.shared_state, actual_output)
                });

                if let Err(error) = fallback {
                    self.shared_state.settings_runtime.acknowledge_output(
                        output_request,
                        Err(format!("Output start failed: {error}")),
                    );
                    log::error!("Failed to start stream even with device default: {}", error);
                    self.shared_state.mark_stream_build_finished();
                    self.shared_state.state.store(PlayerState::Stopped);
                    return;
                }
                true
            }
        };

        self.shared_state
            .accept_active_output_request(output_request);
        self.shared_state
            .settings_runtime
            .acknowledge_output(output_request, output_result);
        let output_bits = self
            .shared_state
            .output_runtime
            .output_bits
            .load(Ordering::Relaxed);
        let detected_bits = detect_output_bits(&output_plan.device, output_bits);
        self.shared_state
            .output_runtime
            .output_bits
            .store(detected_bits, Ordering::Relaxed);

        if used_fallback {
            log::info!(
                "Stream play requested with device default config, {}-bit quantization",
                detected_bits
            );
        } else {
            log::info!(
                "Stream play requested at {} Hz, {}-bit quantization",
                output_plan.actual_sample_rate,
                detected_bits
            );
        }
    }

    #[cfg(windows)]
    fn reap_finished_exclusive_output(&mut self) {
        if self
            .exclusive_player
            .as_ref()
            .is_some_and(|player| !player.shared_state().is_active.load(Ordering::Acquire))
        {
            drop(self.exclusive_player.take());
            self.shared_state.clear_active_output_stream();
        }
    }

    pub(super) fn maintain_health(&mut self) {
        self.refresh();
        let shared = &self.shared_state;
        let active = shared.state.load() == PlayerState::Playing
            && !shared.loading.is_loading.load(Ordering::Acquire);
        let heartbeat = shared
            .realtime_metrics
            .output_callback_activity_count
            .load(Ordering::Acquire);
        if !self.watchdog.stalled(active, heartbeat, Instant::now()) {
            return;
        }
        if self.watchdog.retries() > 3 {
            publish_output_stalled(shared);
        } else {
            log::warn!(
                "Audio output stalled; rebuilding endpoint (attempt {})",
                self.watchdog.retries()
            );
            self.pause_before_recovery();
            park_output_stream_for_recovery(&mut self.stream, &mut self.parked_streams, shared);
            #[cfg(windows)]
            drop(self.exclusive_player.take());
            self.shared_state.clear_active_output_stream();
            self.start();
        }
    }

    pub(super) fn release_idle_streams(&mut self) {
        if self.parked_streams.is_empty() {
            return;
        }

        if self.shared_state.state.load() != PlayerState::Playing
            && !self.shared_state.loading.is_loading.load(Ordering::Acquire)
        {
            self.release_parked_streams();
        }
    }

    fn release_parked_streams(&mut self) {
        let count = self.parked_streams.len();
        if count == 0 {
            return;
        }

        let parked_streams = std::mem::take(&mut self.parked_streams);
        for stream in &parked_streams {
            pause_output_before_drop(stream, "releasing a parked endpoint");
        }
        drop(parked_streams);
        self.shared_state.mark_parked_output_streams_released(count);
        log::debug!("Released {} parked output stream(s)", count);
    }
}

fn pause_output_before_drop(stream: &BuiltOutputStream, reason: &'static str) {
    if let Err(error) = stream.pause() {
        log::warn!(
            "Failed to pause output stream before {reason}; it will be dropped anyway: {error}"
        );
    }
}

fn publish_output_stalled(shared: &SharedState) {
    let error = "Audio output stopped responding".to_string();
    *shared.loading.load_error.write() = Some(error.clone());
    shared
        .settings_runtime
        .acknowledge_output(*shared.settings_runtime.output_requested.read(), Err(error));
    shared
        .events
        .event_flags
        .fetch_or(crate::player::state::EVENT_LOAD_ERROR, Ordering::Release);
    shared.state.store(PlayerState::Stopped);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_output_stall_replaces_success_with_failure_acknowledgement() {
        let shared = SharedState::new();
        let request = *shared.settings_runtime.output_requested.read();
        shared.settings_runtime.acknowledge_output(request, Ok(()));

        publish_output_stalled(&shared);

        let acknowledgement = shared
            .settings_runtime
            .take_output_acknowledgement()
            .unwrap();
        assert_eq!(acknowledgement.revision, request.revision);
        assert_eq!(
            acknowledgement.result,
            Err("Audio output stopped responding".to_string())
        );
        assert_eq!(shared.state.load(), PlayerState::Stopped);
    }
}
