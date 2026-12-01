//! Coordinates output and streaming-session owners on the audio control thread.
//!
//! Endpoints and producer sessions have separate lifecycles. Shutdown first
//! joins output callbacks, then unpublishes sessions and retires their producers.

use std::cell::Cell;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

mod output;
mod output_watchdog;
pub(super) mod sessions;

use crossbeam::channel::{Receiver, RecvTimeoutError, Sender};
use output::OutputController;
use sessions::{SessionCommand, StreamingSessions};

use super::command_handlers::{AudioCommandFlow, SharedAudioCommandContext};
use super::dsp::{DspContextParameters, LockfreeDspContext};
use super::spectrum::SpectrumBatch;
use super::state::{AudioCommand, SharedState};
use super::streaming::producer::ProducerReaper;
use crate::config::PhaseResponse;
use crate::processor::{
    AtomicCrossfeedParams, AtomicDynamicLoudnessParams, AtomicDynamicLoudnessTelemetry,
    AtomicIirEqParams, AtomicLoudnessState, AtomicNoiseShaperParams, AtomicPeakLimiterParams,
    AtomicSaturationParams, AtomicVolumeParams,
};

const PARKED_STREAM_IDLE_RELEASE_INTERVAL: Duration = Duration::from_millis(500);
const STREAMING_SESSION_STATE_POLL_INTERVAL: Duration = Duration::from_millis(10);

pub(super) struct AudioThreadStartup {
    pub streaming_reaper: ProducerReaper,
    pub workers: Arc<super::workers::Workers>,
    pub cmd_rx: Receiver<AudioCommand>,
    pub shared_state: Arc<SharedState>,
    pub eq_params: Arc<AtomicIirEqParams>,
    pub eq_preamp_params: Arc<crate::eq_preamp::AtomicEqPreampParams>,
    pub saturation_params: Arc<AtomicSaturationParams>,
    pub crossfeed_params: Arc<AtomicCrossfeedParams>,
    pub limiter_params: Arc<AtomicPeakLimiterParams>,
    pub volume_params: Arc<AtomicVolumeParams>,
    pub noise_shaper_params: Arc<AtomicNoiseShaperParams>,
    pub dynamic_loudness_params: Arc<AtomicDynamicLoudnessParams>,
    pub dynamic_loudness_telemetry: Arc<AtomicDynamicLoudnessTelemetry>,
    pub loudness_state: Arc<AtomicLoudnessState>,
    pub spectrum_tx: Sender<SpectrumBatch>,
    pub phase_response: PhaseResponse,
    pub target_lufs: f64,
    pub replaygain_reference_lufs: f64,
}

enum ThreadControl {
    Continue,
    Shutdown,
}

struct AudioThreadRuntime {
    workers: Arc<super::workers::Workers>,
    cmd_rx: Receiver<AudioCommand>,
    output: OutputController,
    sessions: StreamingSessions,
    shared_state: Arc<SharedState>,
    dsp_ctx: Arc<LockfreeDspContext>,
    loudness_state: Arc<AtomicLoudnessState>,
    target_lufs: f64,
    replaygain_reference_lufs: f64,
    eq_transition_pending: bool,
}

impl AudioThreadRuntime {
    fn run(&mut self) {
        loop {
            self.sessions.retry_publications(self.target_lufs);
            let timeout = if self.eq_transition_pending || self.sessions.needs_polling() {
                STREAMING_SESSION_STATE_POLL_INTERVAL
            } else {
                PARKED_STREAM_IDLE_RELEASE_INTERVAL
            };
            match self.cmd_rx.recv_timeout(timeout) {
                Ok(command) => {
                    self.sessions.reconcile_callback();
                    let control = self.handle_audio_command(command);
                    self.shared_state.publish_gapless_owner_receipt();
                    if matches!(control, ThreadControl::Shutdown) {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.sessions.reconcile_callback();
                    self.output.release_idle_streams();
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.eq_transition_pending = self
                .dsp_ctx
                .maintain_eq_transition(&self.shared_state.settings_runtime);
            self.output.maintain_health();
            // Callback-retired buffers and DSP chains are freed off-RT.
            self.shared_state.drain_retired_audio_resources();
            self.shared_state.stretch.reap(false);
            if self.sessions.maintain(|frame| {
                let _ = self.output.seek(frame);
            }) {
                self.output.start();
            }
        }

        self.output.quiesce();
        self.shared_state
            .drain_retired_audio_resources_after_quiescence();
        self.shared_state.clear_active_output_stream();
        self.sessions
            .shutdown_after_output_stopped(self.target_lufs);
        self.shared_state
            .drain_retired_audio_resources_after_quiescence();
        self.shared_state.stretch.reap(true);
    }

    fn handle_audio_command(&mut self, command: AudioCommand) -> ThreadControl {
        self.output.refresh();
        #[cfg(test)]
        let command = match command {
            AudioCommand::Fence(reply) => {
                let _ = reply.send(());
                return ThreadControl::Continue;
            }
            command => command,
        };
        let command = match self.sessions.handle_command(command, self.target_lufs) {
            SessionCommand::Handled => return ThreadControl::Continue,
            SessionCommand::SeekOutput(frame) => {
                if let Err(error) = self.output.seek(frame) {
                    log::warn!(
                        "WASAPI seek dispatch failed after source seek; restarting output: {error}"
                    );
                    self.output.start();
                }
                return ThreadControl::Continue;
            }
            SessionCommand::Unhandled(command) => command,
        };
        if matches!(command, AudioCommand::Play) {
            log::info!("Received Play command");
        }
        let replacing_track = matches!(command, AudioCommand::StopForLoad);
        let target_lufs = Cell::new(self.target_lufs);
        let context = SharedAudioCommandContext {
            workers: &self.workers,
            shared_state: &self.shared_state,
            dsp_ctx: &self.dsp_ctx,
            loudness_state: &self.loudness_state,
            target_lufs: &target_lufs,
            replaygain_reference_lufs: self.replaygain_reference_lufs,
        };
        let flow = self.output.handle_command(command, &context);
        self.target_lufs = target_lufs.get();
        if replacing_track {
            self.sessions.retire_for_new_load();
        }
        match flow {
            AudioCommandFlow::Continue | AudioCommandFlow::StopPlayback => ThreadControl::Continue,
            AudioCommandFlow::StartPlayback => {
                self.output.start();
                ThreadControl::Continue
            }
            AudioCommandFlow::ShutdownThread => ThreadControl::Shutdown,
        }
    }
}

/// Main audio thread entry point
///
/// Handles:
/// - Command processing (Play/Pause/Stop/Seek/Shutdown)
/// - Device enumeration and selection
/// - Stream creation and management
/// - WASAPI exclusive mode (Windows only)
pub fn audio_thread_main(startup: AudioThreadStartup) {
    let AudioThreadStartup {
        workers,
        streaming_reaper,
        cmd_rx,
        shared_state,
        eq_params,
        eq_preamp_params,
        saturation_params,
        crossfeed_params,
        limiter_params,
        volume_params,
        noise_shaper_params,
        dynamic_loudness_params,
        dynamic_loudness_telemetry,
        loudness_state,
        spectrum_tx,
        phase_response,
        target_lufs,
        replaygain_reference_lufs,
    } = startup;

    log::info!("Audio thread started, initializing cpal host...");
    let dsp_params = DspContextParameters {
        eq_params,
        saturation_params,
        crossfeed_params,
        limiter_params,
        volume_params,
        noise_shaper_params,
        dynamic_loudness_params,
        dynamic_loudness_telemetry,
    };

    // Keep a default output bit-depth hint for downstream components.
    let initial_output_bits = shared_state
        .output_runtime
        .output_bits
        .load(Ordering::Relaxed)
        .max(16);
    shared_state
        .output_runtime
        .output_bits
        .store(initial_output_bits, Ordering::Relaxed);
    dsp_params.noise_shaper_params.set_bits(initial_output_bits);

    let mut dsp_ctx = LockfreeDspContext::from_params(dsp_params);

    dsp_ctx.eq_preamp_params = eq_preamp_params;

    let dsp_ctx = Arc::new(dsp_ctx);
    let output = OutputController::new(
        Arc::clone(&shared_state),
        Arc::clone(&dsp_ctx),
        Arc::clone(&loudness_state),
        spectrum_tx,
        phase_response,
    );
    let sessions = StreamingSessions::new(
        Arc::clone(&shared_state),
        Arc::clone(&workers),
        Arc::clone(&loudness_state),
        replaygain_reference_lufs,
        streaming_reaper,
    );
    let mut runtime = AudioThreadRuntime {
        workers,
        cmd_rx,
        output,
        sessions,
        shared_state,
        dsp_ctx,
        loudness_state,
        target_lufs,
        replaygain_reference_lufs,
        eq_transition_pending: false,
    };
    runtime.run();
}
