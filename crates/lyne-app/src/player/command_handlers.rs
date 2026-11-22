//! Shared audio command semantics.
//!
//! Backend modules own how a command touches their output primitive. This
//! module owns the state, DSP, loudness, and generation semantics that must not
//! drift between CPAL and WASAPI.

use std::cell::Cell;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use cpal::traits::StreamTrait;

use super::callback::LockfreeDspContext;
use super::output_stream::{BuiltOutputStream, DspParamRefs};
use super::state::{
    playback_phase_time_ms, AudioCommand, LoadResult, PlayerState, SharedState,
    EVENT_LOAD_COMPLETE, EVENT_LOAD_ERROR, EVENT_PLAYBACK_STARTED, EVENT_TRACK_CHANGED,
    PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS, PLAYBACK_PROGRESS_REPLAY_GRACE_MS,
};
use super::track_loudness::{apply_loaded_track_loudness, refresh_loaded_loudness};
use crate::processor::AtomicLoudnessState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaybackProgressWatchdogDecision {
    Ignore,
    WaitingForStreamPlay,
    WaitingForCallbackAfterPlay,
    Recover,
}

pub(super) enum AudioCommandFlow {
    Continue,
    StartPlayback,
    StopPlayback,
    ShutdownThread,
}

pub(super) trait AudioCommandBackend {
    fn play(&mut self, shared_state: &SharedState) -> AudioCommandFlow;
    fn pause(&mut self, shared_state: &SharedState);
    fn seek(&mut self, frame: u64);
    fn stop(&mut self, shared_state: &SharedState);
    fn stop_for_load(&mut self, shared_state: &SharedState);
    fn replay_playback_progress(&mut self, shared_state: &SharedState) -> AudioCommandFlow;
    fn recover_playback(&mut self, shared_state: &SharedState) -> AudioCommandFlow;
    fn shutdown(&mut self, shared_state: &SharedState);
    fn output_label(&self) -> &'static str;
}

pub(super) struct SharedAudioCommandContext<'a> {
    pub workers: &'a super::workers::Workers,
    pub shared_state: &'a Arc<SharedState>,
    pub dsp_ctx: &'a Arc<LockfreeDspContext>,
    pub loudness_state: &'a Arc<AtomicLoudnessState>,
    pub dsp_params: DspParamRefs<'a>,
    pub target_lufs: &'a Cell<f64>,
    pub replaygain_reference_lufs: f64,
}

pub(super) struct CpalCommandBackend<'a> {
    stream: &'a mut Option<BuiltOutputStream>,
    parked_streams: &'a mut Vec<BuiltOutputStream>,
}

impl<'a> CpalCommandBackend<'a> {
    pub fn new(
        stream: &'a mut Option<BuiltOutputStream>,
        parked_streams: &'a mut Vec<BuiltOutputStream>,
    ) -> Self {
        Self {
            stream,
            parked_streams,
        }
    }
}

impl AudioCommandBackend for CpalCommandBackend<'_> {
    fn play(&mut self, shared_state: &SharedState) -> AudioCommandFlow {
        if self.stream.is_some() {
            if shared_state.active_output_stream_matches_current()
                && !shared_state.settings_runtime.requires_output_rebuild()
            {
                if !shared_state.active_stream_running.load(Ordering::Acquire) {
                    let play_result = self.stream.as_ref().map(StreamTrait::play);
                    if let Some(Err(e)) = play_result {
                        log::warn!("Warm output stream play failed, rebuilding stream: {}", e);
                        release_output_stream(self.stream, shared_state);
                        return AudioCommandFlow::StartPlayback;
                    }
                    shared_state.mark_active_output_stream_running();
                }
                shared_state.mark_stream_play_returned();
                mark_playback_started(shared_state);
                return AudioCommandFlow::Continue;
            }

            release_output_stream(self.stream, shared_state);
        }

        AudioCommandFlow::StartPlayback
    }

    fn pause(&mut self, shared_state: &SharedState) {
        if !shared_state.exclusive_mode.load(Ordering::Relaxed) {
            return;
        }
        if let Some(stream) = self.stream {
            let _ = stream.pause();
        }
        shared_state.mark_active_output_stream_paused();
    }

    fn seek(&mut self, _frame: u64) {}

    fn stop(&mut self, shared_state: &SharedState) {
        if should_keep_shared_mode_stream_warm(shared_state) {
            keep_output_stream_running(self.stream, shared_state, "stop");
        } else {
            release_output_stream(self.stream, shared_state);
        }
    }

    fn stop_for_load(&mut self, shared_state: &SharedState) {
        if !should_keep_shared_mode_stream_warm(shared_state) {
            release_output_stream(self.stream, shared_state);
            return;
        }

        keep_output_stream_running(self.stream, shared_state, "track load");
    }

    fn replay_playback_progress(&mut self, shared_state: &SharedState) -> AudioCommandFlow {
        if let Some(stream) = self.stream.as_ref() {
            if shared_state.active_output_stream_matches_current()
                && !shared_state.settings_runtime.requires_output_rebuild()
            {
                if let Err(e) = stream.play() {
                    log::warn!("Warm output stream replay failed, rebuilding stream: {}", e);
                    return self.recover_playback(shared_state);
                }
                shared_state.mark_active_output_stream_running();
                shared_state.mark_stream_play_returned();
                mark_playback_started(shared_state);
                return AudioCommandFlow::Continue;
            }
        }

        self.recover_playback(shared_state)
    }

    fn recover_playback(&mut self, shared_state: &SharedState) -> AudioCommandFlow {
        park_output_stream_for_recovery(self.stream, self.parked_streams, shared_state);
        AudioCommandFlow::StartPlayback
    }

    fn shutdown(&mut self, shared_state: &SharedState) {
        release_output_stream(self.stream, shared_state);
    }

    fn output_label(&self) -> &'static str {
        "lock-free path"
    }
}

fn should_keep_shared_mode_stream_warm(shared_state: &SharedState) -> bool {
    !shared_state.exclusive_mode.load(Ordering::Relaxed)
        && shared_state.active_output_stream_matches_current()
        && !shared_state.settings_runtime.requires_output_rebuild()
}

fn keep_output_stream_running(
    stream_slot: &mut Option<BuiltOutputStream>,
    shared_state: &SharedState,
    operation: &str,
) {
    if shared_state.active_stream_running.load(Ordering::Acquire) {
        return;
    }
    let play_result = stream_slot.as_ref().map(StreamTrait::play);
    if let Some(Err(e)) = play_result {
        log::warn!(
            "Warm output stream could not be kept running during {}: {}",
            operation,
            e
        );
        release_output_stream(stream_slot, shared_state);
        return;
    }
    shared_state.mark_active_output_stream_running();
}

fn release_output_stream(stream_slot: &mut Option<BuiltOutputStream>, shared_state: &SharedState) {
    if let Some(stream) = stream_slot.as_ref() {
        let _ = stream.pause();
    }
    drop(stream_slot.take());
    shared_state.clear_active_output_stream();
}

fn park_output_stream_for_recovery(
    stream_slot: &mut Option<BuiltOutputStream>,
    parked_streams: &mut Vec<BuiltOutputStream>,
    shared_state: &SharedState,
) {
    if let Some(stream) = stream_slot.as_ref() {
        let _ = stream.pause();
    }
    if let Some(stream) = stream_slot.take() {
        parked_streams.push(stream);
        shared_state.set_parked_output_stream_count(parked_streams.len());
    }
    shared_state.clear_active_output_stream();
}

fn playback_progress_watchdog_decision(
    shared_state: &SharedState,
    generation: u64,
    replay_attempted: bool,
) -> PlaybackProgressWatchdogDecision {
    let current_generation = shared_state.load_generation.load(Ordering::Acquire);
    let has_progress = shared_state
        .playback_progress_generation
        .load(Ordering::Acquire)
        == generation
        || shared_state
            .first_callback_after_play_ms
            .load(Ordering::Acquire)
            != 0
        || shared_state
            .first_position_advanced_ms
            .load(Ordering::Acquire)
            != 0;

    if current_generation != generation || shared_state.state.load() != PlayerState::Playing {
        return PlaybackProgressWatchdogDecision::Ignore;
    }

    if has_progress {
        return PlaybackProgressWatchdogDecision::Ignore;
    }

    if shared_state.output_callback_observed_after_current_play() {
        return PlaybackProgressWatchdogDecision::Ignore;
    }

    let stream_play_generation = shared_state.stream_play_generation.load(Ordering::Acquire);
    let stream_play_returned_ms = shared_state.stream_play_returned_ms.load(Ordering::Acquire);
    if stream_play_returned_ms == 0 || stream_play_generation != generation {
        return PlaybackProgressWatchdogDecision::WaitingForStreamPlay;
    }

    let play_elapsed_ms = playback_phase_time_ms().saturating_sub(stream_play_returned_ms);
    let required_grace_ms = if replay_attempted {
        PLAYBACK_PROGRESS_REPLAY_GRACE_MS
    } else {
        PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS
    };
    if play_elapsed_ms < required_grace_ms {
        return PlaybackProgressWatchdogDecision::WaitingForCallbackAfterPlay;
    }

    PlaybackProgressWatchdogDecision::Recover
}

pub(super) fn handle_audio_command<B: AudioCommandBackend>(
    command: AudioCommand,
    backend: &mut B,
    context: &SharedAudioCommandContext<'_>,
) -> AudioCommandFlow {
    match command {
        AudioCommand::InstallStreamingV2Session { .. }
        | AudioCommand::InstallPendingStreamingV2Session { .. }
        | AudioCommand::CancelPendingStreamingV2Session
        | AudioCommand::SetAbLoopRegion(_) => {
            log::error!("streaming v2 session install bypassed the audio runtime owner");
            AudioCommandFlow::Continue
        }
        AudioCommand::Play => backend.play(context.shared_state),
        AudioCommand::Pause => {
            context.shared_state.state.store(PlayerState::Paused);
            backend.pause(context.shared_state);
            AudioCommandFlow::Continue
        }
        AudioCommand::Seek(time) => {
            let frame = seek_frame_for_time(context.shared_state, time);
            // M1 fix: route the position change through the seek slot instead
            // of a bare `position_frames` store the audio callback could
            // overwrite with a stale callback-derived position.
            context.shared_state.request_seek_to_frame(frame);
            backend.seek(frame);
            AudioCommandFlow::Continue
        }
        AudioCommand::EnsurePlaybackProgress {
            generation,
            replay_attempted,
        } => {
            context
                .shared_state
                .mark_audio_command_ensure_progress_received();
            match playback_progress_watchdog_decision(
                context.shared_state,
                generation,
                replay_attempted,
            ) {
                PlaybackProgressWatchdogDecision::Ignore => {
                    context
                        .shared_state
                        .mark_audio_command_ensure_progress_completed();
                    return AudioCommandFlow::Continue;
                }
                PlaybackProgressWatchdogDecision::WaitingForStreamPlay => {
                    log::debug!(
                        "Playback progress watchdog waiting for stream play to return for generation {}",
                        generation
                    );
                    context
                        .shared_state
                        .mark_audio_command_ensure_progress_completed();
                    return AudioCommandFlow::Continue;
                }
                PlaybackProgressWatchdogDecision::WaitingForCallbackAfterPlay => {
                    log::debug!(
                        "Playback progress watchdog waiting for first callback after stream play returned for generation {}",
                        generation
                    );
                    context
                        .shared_state
                        .mark_audio_command_ensure_progress_completed();
                    return AudioCommandFlow::Continue;
                }
                PlaybackProgressWatchdogDecision::Recover => {}
            }

            if !replay_attempted {
                if context
                    .shared_state
                    .active_stream_running
                    .load(Ordering::Acquire)
                {
                    log::warn!(
                        "No playback callback observed on already-running stream for generation {}; rebuilding output stream",
                        generation
                    );
                    context.shared_state.mark_playback_recovery_requested();
                    context
                        .shared_state
                        .mark_audio_command_ensure_progress_completed();
                    return backend.recover_playback(context.shared_state);
                }

                log::debug!(
                    "Playback progress watchdog replaying warm output stream for generation {}",
                    generation
                );
                let flow = backend.replay_playback_progress(context.shared_state);
                context
                    .shared_state
                    .mark_audio_command_ensure_progress_completed();
                if matches!(flow, AudioCommandFlow::StartPlayback) {
                    context.shared_state.mark_playback_recovery_requested();
                }
                return flow;
            }

            log::warn!(
                "No playback callback observed after replaying stream for generation {}; rebuilding output stream",
                generation
            );
            context.shared_state.mark_playback_recovery_requested();
            context
                .shared_state
                .mark_audio_command_ensure_progress_completed();
            backend.recover_playback(context.shared_state)
        }
        AudioCommand::Stop => {
            context.shared_state.mark_audio_command_stop_received();
            // Slot-published reset: also invalidates any unconsumed seek request.
            context.shared_state.request_seek_to_frame(0);
            context.shared_state.state.store(PlayerState::Stopped);
            backend.stop(context.shared_state);
            context.shared_state.mark_audio_command_stop_completed();
            AudioCommandFlow::StopPlayback
        }
        AudioCommand::StopForLoad => {
            context
                .shared_state
                .mark_audio_command_stop_for_load_received();
            // The load owner already reset the clock and published the new
            // transport intent under load_publication. This queued command only
            // retires output; replaying Stopped here can erase autoplay or a
            // pause accepted after the load began.
            backend.stop_for_load(context.shared_state);
            context
                .shared_state
                .mark_audio_command_stop_for_load_completed();
            AudioCommandFlow::StopPlayback
        }
        AudioCommand::SetExternalIrConvolver { ir_data, channels } => {
            handle_set_external_ir_convolver_command(context.dsp_ctx, ir_data, channels);
            AudioCommandFlow::Continue
        }
        AudioCommand::ClearExternalIrConvolver => {
            context.dsp_ctx.clear_external_ir_convolver();
            AudioCommandFlow::Continue
        }
        AudioCommand::SetFirConvolver { ir_data, channels } => {
            handle_set_fir_convolver_command(context.dsp_ctx, ir_data, channels);
            AudioCommandFlow::Continue
        }
        AudioCommand::ApplyEqualizer {
            request_id,
            ir_data,
            channels,
            gains,
            iir_enabled,
            preamp_gain,
        } => {
            let runtime = &context.shared_state.settings_runtime;
            if runtime.eq_requested.load(Ordering::Acquire) == request_id {
                context.dsp_ctx.begin_eq_transition(
                    request_id,
                    ir_data,
                    channels,
                    gains,
                    iir_enabled,
                    preamp_gain,
                    runtime,
                );
            }
            AudioCommandFlow::Continue
        }
        AudioCommand::ClearFirConvolver => {
            context.dsp_ctx.clear_fir_convolver();
            AudioCommandFlow::Continue
        }
        AudioCommand::SetNoiseShaperCurve { curve } => {
            *context.shared_state.noise_shaper_curve.write() = curve;
            log::info!(
                "Noise shaper curve set to {:?} ({})",
                curve,
                backend.output_label()
            );
            AudioCommandFlow::Continue
        }
        AudioCommand::SetTargetLufs(target_lufs) => {
            context.target_lufs.set(target_lufs);
            log::info!(
                "Loudness target set to {:.2} LUFS ({})",
                target_lufs,
                backend.output_label()
            );
            AudioCommandFlow::Continue
        }
        AudioCommand::RefreshLoadedLoudness => {
            refresh_loaded_loudness(
                context.workers,
                context.shared_state,
                context.loudness_state,
                context.target_lufs.get(),
                context.replaygain_reference_lufs,
            );
            AudioCommandFlow::Continue
        }
        AudioCommand::LoadComplete {
            generation,
            settings_revision,
            result,
        } => {
            handle_load_complete_command(context, generation, settings_revision, result);
            AudioCommandFlow::Continue
        }
        AudioCommand::LoadError {
            generation,
            message,
        } => {
            handle_load_error_command(context.shared_state, generation, message);
            AudioCommandFlow::Continue
        }
        AudioCommand::Shutdown => {
            backend.shutdown(context.shared_state);
            AudioCommandFlow::ShutdownThread
        }
    }
}

pub(super) fn mark_playback_started(shared_state: &SharedState) {
    shared_state.state.store(PlayerState::Playing);
    shared_state
        .event_flags
        .fetch_or(EVENT_PLAYBACK_STARTED, Ordering::Release);
}

fn seek_frame_for_time(shared_state: &SharedState, time: f64) -> u64 {
    let sample_rate = shared_state.sample_rate.load(Ordering::Relaxed) as f64;
    let total_frames = shared_state.total_frames.load(Ordering::Relaxed);
    ((time * sample_rate) as u64).min(total_frames)
}

fn handle_set_external_ir_convolver_command(
    dsp_ctx: &Arc<LockfreeDspContext>,
    ir_data: Vec<f64>,
    channels: usize,
) {
    if let Err(e) = dsp_ctx.set_external_ir_convolver(&ir_data, channels) {
        log::error!("Failed to set external IR convolver: {}", e);
    }
}

fn handle_set_fir_convolver_command(
    dsp_ctx: &Arc<LockfreeDspContext>,
    ir_data: Vec<f64>,
    channels: usize,
) {
    if let Err(e) = dsp_ctx.set_fir_convolver(&ir_data, channels) {
        log::error!("Failed to set FIR convolver: {}", e);
    }
}

fn handle_load_complete_command(
    context: &SharedAudioCommandContext<'_>,
    generation: u64,
    settings_revision: u64,
    result: LoadResult,
) {
    let shared_state = context.shared_state;
    let Some(_commit) = shared_state.lock_load_publication(generation) else {
        log::info!(
            "Ignoring stale async load complete for '{}' (generation {})",
            result.file_path,
            generation
        );
        return;
    };
    log::info!(
        "Async load complete: {} frames @ {} Hz",
        result.total_frames,
        result.sample_rate
    );
    apply_loaded_track_result(context, result);
    shared_state
        .settings_runtime
        .next_track_applied
        .fetch_max(settings_revision, Ordering::AcqRel);
}

/// The only place a failed load is recorded and counted.
fn handle_load_error_command(shared_state: &Arc<SharedState>, generation: u64, message: String) {
    let Some(_commit) = shared_state.lock_load_publication(generation) else {
        log::info!(
            "Ignoring stale async load error for generation {}: {}",
            generation,
            message
        );
        return;
    };
    log::error!("Async load failed: {}", message);
    shared_state.is_loading.store(false, Ordering::Release);
    shared_state.load_progress.store(0, Ordering::Relaxed);
    shared_state
        .load_error_count
        .fetch_add(1, Ordering::Relaxed);
    *shared_state.load_error.write() = Some(message);
    shared_state.state.store(PlayerState::Stopped);
    shared_state
        .event_flags
        .fetch_or(EVENT_LOAD_ERROR, Ordering::Release);
}

fn rebuild_pending_dsp_chain(
    shared_state: &SharedState,
    dsp_ctx: &Arc<LockfreeDspContext>,
    dsp_params: DspParamRefs<'_>,
    channels: usize,
    sample_rate: u32,
) {
    while shared_state.pending_dsp_chain.pop().is_some() {}
    let (rebuilt_chain, convolver_control) =
        match LockfreeDspContext::build_dsp_chain_with_eq_preamp(
            channels,
            sample_rate,
            Arc::clone(dsp_params.eq_params),
            Arc::clone(dsp_params.saturation_params),
            Arc::clone(dsp_params.crossfeed_params),
            Arc::clone(dsp_params.limiter_params),
            Arc::clone(dsp_params.volume_params),
            Arc::clone(dsp_params.noise_shaper_params),
            Arc::clone(dsp_params.dynamic_loudness_params),
            Arc::clone(dsp_params.dynamic_loudness_telemetry),
            dsp_ctx.convolver_is_enabled(),
            Arc::clone(&dsp_ctx.eq_preamp_params),
        ) {
            Ok(built) => built,
            Err(error) => {
                // Keep the audio thread on its current chain rather than stalling the
                // rebuild request with a half-built one.
                log::error!("Failed to rebuild DSP chain: {error}");
                return;
            }
        };
    dsp_ctx.register_convolver_control(convolver_control, sample_rate);
    let _ = shared_state.pending_dsp_chain.push(rebuilt_chain);
}

fn apply_loaded_track_result(context: &SharedAudioCommandContext<'_>, result: LoadResult) {
    let shared_state = context.shared_state;
    let workers = context.workers;
    let dsp_ctx = context.dsp_ctx;
    let loudness_state = context.loudness_state;
    let dsp_params = context.dsp_params;
    let target_lufs = context.target_lufs.get();
    let replaygain_reference_lufs = context.replaygain_reference_lufs;
    let LoadResult {
        samples,
        sample_rate,
        channels,
        total_frames,
        file_path,
        cached_loudness,
        metadata,
        reservation,
    } = result;
    let samples_arc = Arc::new(samples);
    rebuild_pending_dsp_chain(shared_state, dsp_ctx, dsp_params, channels, sample_rate);
    shared_state
        .sample_rate
        .store(sample_rate as u64, Ordering::Relaxed);
    shared_state
        .channels
        .store(channels as u64, Ordering::Relaxed);
    shared_state
        .total_frames
        .store(total_frames, Ordering::Relaxed);
    // Slot-published reset: supersedes any unconsumed seek request from the
    // previous track (M1 protocol; see `SharedState::request_seek_to_frame`).
    shared_state.request_seek_to_frame(0);

    match shared_state.state.load() {
        PlayerState::Playing | PlayerState::Paused => {}
        _ => shared_state.state.store(PlayerState::Stopped),
    }

    shared_state.publish_audio_buffer_with_reservation(Arc::clone(&samples_arc), reservation);
    *shared_state.file_path.write() = Some(file_path.to_string());
    *shared_state.track_metadata.write() = metadata.clone();
    *shared_state.current_track_path.write() = Some(file_path.to_string());
    shared_state
        .dsp_needs_rebuild
        .store(true, Ordering::Release);
    *shared_state.current_cached_loudness.write() = cached_loudness.clone();
    apply_loaded_track_loudness(
        workers,
        shared_state,
        loudness_state,
        crate::player::track_loudness::LoadedTrackLoudness {
            metadata: &metadata,
            cached_loudness: cached_loudness.as_ref(),
            samples: &samples_arc,
            channels,
            sample_rate,
            target_lufs,
            replaygain_reference_lufs,
        },
    );
    shared_state.mark_load_complete_applied();
    shared_state.is_loading.store(false, Ordering::Release);
    shared_state.load_progress.store(100, Ordering::Relaxed);

    shared_state
        .event_flags
        .fetch_or(EVENT_LOAD_COMPLETE | EVENT_TRACK_CHANGED, Ordering::Release);
    log::debug!("DSP context updated for {} Hz sample rate", sample_rate);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoder::TrackMetadata;
    use crate::processor::{
        AtomicCrossfeedParams, AtomicDynamicLoudnessParams, AtomicDynamicLoudnessTelemetry,
        AtomicIirEqParams, AtomicNoiseShaperParams, AtomicPeakLimiterParams,
        AtomicSaturationParams, AtomicVolumeParams,
    };

    /// Advance the process-start monotonic playback clock past `floor_ms` so
    /// tests can synthesize "play returned `grace` ago" timestamps and rely on
    /// non-zero `mark_*_ms()` markers even in a fresh test process.
    fn advance_playback_clock_past(floor_ms: u64) {
        while playback_phase_time_ms() <= floor_ms {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    struct CommandFixture {
        workers: super::super::workers::Workers,
        shared_state: Arc<SharedState>,
        dsp_ctx: Arc<LockfreeDspContext>,
        loudness_state: Arc<AtomicLoudnessState>,
        eq_params: Arc<AtomicIirEqParams>,
        saturation_params: Arc<AtomicSaturationParams>,
        crossfeed_params: Arc<AtomicCrossfeedParams>,
        limiter_params: Arc<AtomicPeakLimiterParams>,
        volume_params: Arc<AtomicVolumeParams>,
        noise_shaper_params: Arc<AtomicNoiseShaperParams>,
        dynamic_loudness_params: Arc<AtomicDynamicLoudnessParams>,
        dynamic_loudness_telemetry: Arc<AtomicDynamicLoudnessTelemetry>,
        target_lufs: Cell<f64>,
    }

    impl CommandFixture {
        fn new() -> Self {
            // The playback phase clock is now a process-start monotonic source,
            // so a fresh test process can read values smaller than the grace
            // windows these tests synthesize. Advance it past the largest grace
            // so `mark_*_ms()` timestamps are non-zero and
            // `playback_phase_time_ms().saturating_sub(grace)` stays ordered.
            advance_playback_clock_past(PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS + 1);

            let eq_params = Arc::new(AtomicIirEqParams::new());
            let saturation_params = Arc::new(AtomicSaturationParams::new());
            let crossfeed_params = Arc::new(AtomicCrossfeedParams::new());
            let limiter_params = Arc::new(AtomicPeakLimiterParams::new());
            let volume_params = Arc::new(AtomicVolumeParams::new());
            let noise_shaper_params = Arc::new(AtomicNoiseShaperParams::new());
            let dynamic_loudness_params = Arc::new(AtomicDynamicLoudnessParams::new());
            let dynamic_loudness_telemetry = Arc::new(AtomicDynamicLoudnessTelemetry::new());
            let (dsp_ctx, _chain) = LockfreeDspContext::new(
                2,
                44_100,
                Arc::clone(&eq_params),
                Arc::clone(&saturation_params),
                Arc::clone(&crossfeed_params),
                Arc::clone(&limiter_params),
                Arc::clone(&volume_params),
                Arc::clone(&noise_shaper_params),
                Arc::clone(&dynamic_loudness_params),
                Arc::clone(&dynamic_loudness_telemetry),
            )
            .expect("dsp context");

            Self {
                workers: super::super::workers::Workers::default(),
                shared_state: Arc::new(SharedState::new()),
                dsp_ctx: Arc::new(dsp_ctx),
                loudness_state: Arc::new(AtomicLoudnessState::default()),
                eq_params,
                saturation_params,
                crossfeed_params,
                limiter_params,
                volume_params,
                noise_shaper_params,
                dynamic_loudness_params,
                dynamic_loudness_telemetry,
                target_lufs: Cell::new(-14.0),
            }
        }

        fn context(&self) -> SharedAudioCommandContext<'_> {
            SharedAudioCommandContext {
                workers: &self.workers,
                shared_state: &self.shared_state,
                dsp_ctx: &self.dsp_ctx,
                loudness_state: &self.loudness_state,
                dsp_params: DspParamRefs {
                    eq_params: &self.eq_params,
                    saturation_params: &self.saturation_params,
                    crossfeed_params: &self.crossfeed_params,
                    limiter_params: &self.limiter_params,
                    volume_params: &self.volume_params,
                    noise_shaper_params: &self.noise_shaper_params,
                    dynamic_loudness_params: &self.dynamic_loudness_params,
                    dynamic_loudness_telemetry: &self.dynamic_loudness_telemetry,
                },
                target_lufs: &self.target_lufs,
                replaygain_reference_lufs: -18.0,
            }
        }
    }

    struct TestBackend;

    impl AudioCommandBackend for TestBackend {
        fn play(&mut self, _shared_state: &SharedState) -> AudioCommandFlow {
            AudioCommandFlow::Continue
        }

        fn pause(&mut self, _shared_state: &SharedState) {}

        fn seek(&mut self, _frame: u64) {}

        fn stop(&mut self, _shared_state: &SharedState) {}

        fn stop_for_load(&mut self, _shared_state: &SharedState) {}

        fn replay_playback_progress(&mut self, _shared_state: &SharedState) -> AudioCommandFlow {
            AudioCommandFlow::Continue
        }

        fn recover_playback(&mut self, _shared_state: &SharedState) -> AudioCommandFlow {
            AudioCommandFlow::StartPlayback
        }

        fn shutdown(&mut self, _shared_state: &SharedState) {}

        fn output_label(&self) -> &'static str {
            "test"
        }
    }

    struct RecoveryRecordingBackend {
        replay_calls: usize,
        recover_calls: usize,
        replay_flow: AudioCommandFlow,
    }

    impl RecoveryRecordingBackend {
        fn new(replay_flow: AudioCommandFlow) -> Self {
            Self {
                replay_calls: 0,
                recover_calls: 0,
                replay_flow,
            }
        }
    }

    impl AudioCommandBackend for RecoveryRecordingBackend {
        fn play(&mut self, _shared_state: &SharedState) -> AudioCommandFlow {
            AudioCommandFlow::Continue
        }

        fn pause(&mut self, _shared_state: &SharedState) {}

        fn seek(&mut self, _frame: u64) {}

        fn stop(&mut self, _shared_state: &SharedState) {}

        fn stop_for_load(&mut self, _shared_state: &SharedState) {}

        fn replay_playback_progress(&mut self, _shared_state: &SharedState) -> AudioCommandFlow {
            self.replay_calls += 1;
            match self.replay_flow {
                AudioCommandFlow::Continue => AudioCommandFlow::Continue,
                AudioCommandFlow::StartPlayback => AudioCommandFlow::StartPlayback,
                AudioCommandFlow::StopPlayback => AudioCommandFlow::StopPlayback,
                AudioCommandFlow::ShutdownThread => AudioCommandFlow::ShutdownThread,
            }
        }

        fn recover_playback(&mut self, _shared_state: &SharedState) -> AudioCommandFlow {
            self.recover_calls += 1;
            AudioCommandFlow::StartPlayback
        }

        fn shutdown(&mut self, _shared_state: &SharedState) {}

        fn output_label(&self) -> &'static str {
            "recovery-recording"
        }
    }

    fn test_load_result(file_path: &str) -> LoadResult {
        LoadResult {
            samples: vec![0.1, -0.1, 0.2, -0.2],
            reservation: None,
            sample_rate: 44_100,
            channels: 2,
            total_frames: 2,
            file_path: file_path.to_string(),
            cached_loudness: None,
            metadata: TrackMetadata::default(),
        }
    }

    #[test]
    fn shared_mode_matching_stream_can_stay_warm_across_stop() {
        let shared = SharedState::new();
        shared.sample_rate.store(96_000, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.device_id.store(-1, Ordering::Relaxed);
        shared.exclusive_mode.store(false, Ordering::Relaxed);
        shared
            .prefer_default_output_config
            .store(false, Ordering::Relaxed);
        shared.mark_active_output_stream(96_000, 96_000, 2, 2);

        assert!(should_keep_shared_mode_stream_warm(&shared));
    }

    #[test]
    fn output_snapshot_survives_warm_commands_but_clears_on_recovery_and_release() {
        let shared = SharedState::new();
        shared.sample_rate.store(96_000, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.mark_active_output_stream(96_000, 48_000, 2, 2);
        let output = super::super::state::OutputInfo {
            device_name: "Warm endpoint".to_string(),
            sample_rate: 48_000,
            channels: 2,
            sample_format: "32 位浮点".to_string(),
            bits_per_sample: 32,
            exclusive_mode: false,
        };
        shared.publish_output(Some(output.clone()));
        shared.event_flags.swap(0, Ordering::AcqRel);
        // Exercise the production lifecycle decisions without opening hardware.
        let mut stream = None;
        let mut parked = Vec::new();
        let mut backend = CpalCommandBackend::new(&mut stream, &mut parked);
        backend.pause(&shared);
        backend.stop_for_load(&shared);
        backend.stop(&shared);
        assert_eq!(*shared.output.read(), Some(output.clone()));
        assert_eq!(shared.event_flags.swap(0, Ordering::AcqRel), 0);

        backend.recover_playback(&shared);
        assert!(shared.output.read().is_none());
        assert_eq!(
            shared.event_flags.swap(0, Ordering::AcqRel),
            super::super::state::EVENT_OUTPUT_CHANGED
        );
        shared.publish_output(Some(output.clone()));
        shared.exclusive_mode.store(true, Ordering::Relaxed);
        backend.stop(&shared);
        assert!(shared.output.read().is_none());
        shared.publish_output(Some(output));
        backend.shutdown(&shared);
        assert!(shared.output.read().is_none());
    }

    #[test]
    fn exclusive_or_mismatched_stream_must_not_stay_warm() {
        let shared = SharedState::new();
        shared.sample_rate.store(96_000, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.mark_active_output_stream(96_000, 96_000, 2, 2);

        shared.exclusive_mode.store(true, Ordering::Relaxed);
        assert!(!should_keep_shared_mode_stream_warm(&shared));

        shared.exclusive_mode.store(false, Ordering::Relaxed);
        shared.sample_rate.store(44_100, Ordering::Relaxed);
        assert!(!should_keep_shared_mode_stream_warm(&shared));
    }

    #[test]
    fn delayed_stop_for_load_preserves_the_new_transport_intent() {
        for intent in [PlayerState::Playing, PlayerState::Paused] {
            let fixture = CommandFixture::new();
            fixture.shared_state.state.store(intent);
            fixture.shared_state.request_seek_to_frame(42);
            let revision = fixture.shared_state.seek_revision.load(Ordering::Acquire);
            handle_audio_command(
                AudioCommand::StopForLoad,
                &mut TestBackend,
                &fixture.context(),
            );
            assert_eq!(fixture.shared_state.state.load(), intent);
            assert_eq!(
                fixture.shared_state.seek_revision.load(Ordering::Acquire),
                revision
            );
        }
    }

    #[test]
    fn load_complete_clears_loading_after_apply() {
        let fixture = CommandFixture::new();
        fixture
            .shared_state
            .load_generation
            .store(6, Ordering::Release);
        fixture
            .shared_state
            .is_loading
            .store(true, Ordering::Release);
        fixture
            .shared_state
            .load_progress
            .store(37, Ordering::Relaxed);

        let mut backend = TestBackend;
        handle_audio_command(
            AudioCommand::LoadComplete {
                generation: 6,
                settings_revision: 3,
                result: test_load_result("loaded.flac"),
            },
            &mut backend,
            &fixture.context(),
        );

        assert!(!fixture.shared_state.is_loading.load(Ordering::Acquire));
        assert_eq!(
            fixture
                .shared_state
                .settings_runtime
                .next_track_applied
                .load(Ordering::Acquire),
            3
        );
        assert_eq!(
            fixture.shared_state.load_progress.load(Ordering::Relaxed),
            100
        );
        assert_eq!(
            fixture.shared_state.audio_buffer.load().as_slice(),
            &[0.1, -0.1, 0.2, -0.2]
        );
        assert_eq!(
            fixture.shared_state.file_path.read().as_deref(),
            Some("loaded.flac")
        );
        assert!(
            fixture
                .shared_state
                .load_complete_applied_ms
                .load(Ordering::Relaxed)
                > 0
        );
    }

    #[test]
    fn stale_load_completion_cannot_acknowledge_settings() {
        let fixture = CommandFixture::new();
        fixture
            .shared_state
            .load_generation
            .store(7, Ordering::Release);
        let mut backend = TestBackend;
        handle_audio_command(
            AudioCommand::LoadComplete {
                generation: 6,
                settings_revision: 3,
                result: test_load_result("stale.flac"),
            },
            &mut backend,
            &fixture.context(),
        );
        assert_eq!(
            fixture
                .shared_state
                .settings_runtime
                .next_track_applied
                .load(Ordering::Acquire),
            0
        );
    }

    #[test]
    fn load_error_clears_loading_and_records_error_after_generation_match() {
        let fixture = CommandFixture::new();
        fixture
            .shared_state
            .load_generation
            .store(8, Ordering::Release);
        fixture
            .shared_state
            .is_loading
            .store(true, Ordering::Release);
        fixture
            .shared_state
            .load_progress
            .store(61, Ordering::Relaxed);
        fixture.shared_state.state.store(PlayerState::Playing);

        let mut backend = TestBackend;
        handle_audio_command(
            AudioCommand::LoadError {
                generation: 8,
                message: "decode failed".to_string(),
            },
            &mut backend,
            &fixture.context(),
        );

        assert!(!fixture.shared_state.is_loading.load(Ordering::Acquire));
        assert_eq!(
            fixture.shared_state.load_progress.load(Ordering::Relaxed),
            0
        );
        assert_eq!(
            fixture.shared_state.load_error.read().as_deref(),
            Some("decode failed")
        );
        assert_eq!(
            fixture
                .shared_state
                .load_error_count
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(fixture.shared_state.state.load(), PlayerState::Stopped);
        assert_ne!(
            fixture.shared_state.event_flags.load(Ordering::Relaxed) & EVENT_LOAD_ERROR,
            0
        );
    }

    #[test]
    fn playback_progress_watchdog_waits_until_stream_play_returns() {
        let shared = SharedState::new();
        shared.load_generation.store(12, Ordering::Release);
        shared.state.store(PlayerState::Playing);

        assert_eq!(
            playback_progress_watchdog_decision(&shared, 12, false),
            PlaybackProgressWatchdogDecision::WaitingForStreamPlay
        );
    }

    #[test]
    fn playback_progress_watchdog_waits_for_current_generation_play_marker() {
        let shared = SharedState::new();
        shared.load_generation.store(12, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        shared.stream_play_returned_ms.store(
            playback_phase_time_ms().saturating_sub(PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS + 1),
            Ordering::Release,
        );
        shared.stream_play_generation.store(11, Ordering::Release);

        assert_eq!(
            playback_progress_watchdog_decision(&shared, 12, false),
            PlaybackProgressWatchdogDecision::WaitingForStreamPlay
        );
        assert_eq!(shared.playback_recovery_count.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn playback_progress_watchdog_waits_during_callback_grace_after_play() {
        let shared = SharedState::new();
        shared.load_generation.store(12, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        shared.mark_stream_play_returned();

        assert_eq!(
            playback_progress_watchdog_decision(&shared, 12, false),
            PlaybackProgressWatchdogDecision::WaitingForCallbackAfterPlay
        );
    }

    #[test]
    fn playback_progress_watchdog_recovers_after_play_grace_without_progress() {
        let shared = SharedState::new();
        advance_playback_clock_past(PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS + 1);
        shared.load_generation.store(12, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        shared.stream_play_returned_ms.store(
            playback_phase_time_ms().saturating_sub(PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS + 1),
            Ordering::Release,
        );
        shared.stream_play_generation.store(12, Ordering::Release);

        assert_eq!(
            playback_progress_watchdog_decision(&shared, 12, false),
            PlaybackProgressWatchdogDecision::Recover
        );
    }

    #[test]
    fn playback_progress_watchdog_uses_short_grace_after_replay() {
        let shared = SharedState::new();
        advance_playback_clock_past(PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS + 1);
        shared.load_generation.store(12, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        shared.stream_play_returned_ms.store(
            playback_phase_time_ms().saturating_sub(PLAYBACK_PROGRESS_REPLAY_GRACE_MS - 1),
            Ordering::Release,
        );
        shared.stream_play_generation.store(12, Ordering::Release);

        assert_eq!(
            playback_progress_watchdog_decision(&shared, 12, true),
            PlaybackProgressWatchdogDecision::WaitingForCallbackAfterPlay
        );

        shared.stream_play_returned_ms.store(
            playback_phase_time_ms().saturating_sub(PLAYBACK_PROGRESS_REPLAY_GRACE_MS + 1),
            Ordering::Release,
        );
        assert_eq!(
            playback_progress_watchdog_decision(&shared, 12, true),
            PlaybackProgressWatchdogDecision::Recover
        );
    }

    #[test]
    fn playback_progress_watchdog_ignores_completed_or_stale_playback() {
        let shared = SharedState::new();
        shared.load_generation.store(12, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        shared.mark_stream_play_returned();
        shared.mark_first_callback_after_play();

        assert_eq!(
            playback_progress_watchdog_decision(&shared, 12, false),
            PlaybackProgressWatchdogDecision::Ignore
        );
        assert_eq!(
            playback_progress_watchdog_decision(&shared, 11, false),
            PlaybackProgressWatchdogDecision::Ignore
        );

        shared.state.store(PlayerState::Paused);
        assert_eq!(
            playback_progress_watchdog_decision(&shared, 12, false),
            PlaybackProgressWatchdogDecision::Ignore
        );
    }

    #[test]
    fn playback_progress_watchdog_ignores_position_progress_after_play() {
        let shared = SharedState::new();
        shared.load_generation.store(12, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        shared.mark_stream_play_returned();
        shared.mark_first_position_advanced_after_play();

        assert_eq!(
            playback_progress_watchdog_decision(&shared, 12, false),
            PlaybackProgressWatchdogDecision::Ignore
        );
    }

    #[test]
    fn playback_progress_watchdog_ignores_generation_progress_after_later_play_reset() {
        let shared = SharedState::new();
        shared.load_generation.store(12, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        shared.mark_stream_play_returned();
        shared.mark_first_position_advanced_after_play();
        shared.mark_stream_play_returned();
        shared.stream_play_returned_ms.store(
            playback_phase_time_ms().saturating_sub(PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS + 1),
            Ordering::Release,
        );

        assert_eq!(shared.first_position_advanced_ms.load(Ordering::Relaxed), 0);
        assert_eq!(
            shared.playback_progress_generation.load(Ordering::Acquire),
            12
        );
        assert_eq!(
            playback_progress_watchdog_decision(&shared, 12, false),
            PlaybackProgressWatchdogDecision::Ignore
        );
    }

    #[test]
    fn playback_progress_watchdog_ignores_live_callback_without_position_progress() {
        let shared = SharedState::new();
        advance_playback_clock_past(PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS + 1);
        shared.load_generation.store(12, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        shared.mark_stream_play_returned();
        shared.mark_output_callback_activity();
        shared.stream_play_returned_ms.store(
            playback_phase_time_ms().saturating_sub(PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS + 1),
            Ordering::Release,
        );

        assert_eq!(
            shared.first_callback_after_play_ms.load(Ordering::Relaxed),
            0
        );
        assert_eq!(shared.first_position_advanced_ms.load(Ordering::Relaxed), 0);
        assert_eq!(
            shared.playback_progress_generation.load(Ordering::Acquire),
            0
        );
        assert_eq!(
            playback_progress_watchdog_decision(&shared, 12, false),
            PlaybackProgressWatchdogDecision::Ignore
        );
    }

    #[test]
    fn ensure_playback_progress_waits_when_stream_play_has_not_returned() {
        let fixture = CommandFixture::new();
        fixture
            .shared_state
            .load_generation
            .store(12, Ordering::Release);
        fixture.shared_state.state.store(PlayerState::Playing);

        let mut backend = TestBackend;
        let flow = handle_audio_command(
            AudioCommand::EnsurePlaybackProgress {
                generation: 12,
                replay_attempted: false,
            },
            &mut backend,
            &fixture.context(),
        );

        assert!(matches!(flow, AudioCommandFlow::Continue));
        assert_eq!(
            fixture
                .shared_state
                .playback_recovery_count
                .load(Ordering::Relaxed),
            0
        );
        assert!(
            fixture
                .shared_state
                .audio_command_ensure_progress_received_ms
                .load(Ordering::Relaxed)
                > 0
        );
        assert!(
            fixture
                .shared_state
                .audio_command_ensure_progress_completed_ms
                .load(Ordering::Relaxed)
                > 0
        );
    }

    #[test]
    fn ensure_playback_progress_waits_for_current_generation_play_marker() {
        let fixture = CommandFixture::new();
        fixture
            .shared_state
            .load_generation
            .store(12, Ordering::Release);
        fixture.shared_state.state.store(PlayerState::Playing);
        fixture.shared_state.stream_play_returned_ms.store(
            playback_phase_time_ms().saturating_sub(PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS + 1),
            Ordering::Release,
        );
        fixture
            .shared_state
            .stream_play_generation
            .store(11, Ordering::Release);

        let mut backend = TestBackend;
        let flow = handle_audio_command(
            AudioCommand::EnsurePlaybackProgress {
                generation: 12,
                replay_attempted: true,
            },
            &mut backend,
            &fixture.context(),
        );

        assert!(matches!(flow, AudioCommandFlow::Continue));
        assert_eq!(
            fixture
                .shared_state
                .playback_recovery_count
                .load(Ordering::Relaxed),
            0
        );
    }

    #[test]
    fn ensure_playback_progress_ignores_live_callback_without_position_progress() {
        let fixture = CommandFixture::new();
        fixture
            .shared_state
            .load_generation
            .store(12, Ordering::Release);
        fixture.shared_state.state.store(PlayerState::Playing);
        fixture.shared_state.mark_stream_play_returned();
        fixture.shared_state.mark_output_callback_activity();
        fixture.shared_state.stream_play_returned_ms.store(
            playback_phase_time_ms().saturating_sub(PLAYBACK_PROGRESS_REPLAY_GRACE_MS + 1),
            Ordering::Release,
        );

        let mut backend = TestBackend;
        let flow = handle_audio_command(
            AudioCommand::EnsurePlaybackProgress {
                generation: 12,
                replay_attempted: true,
            },
            &mut backend,
            &fixture.context(),
        );

        assert!(matches!(flow, AudioCommandFlow::Continue));
        assert_eq!(
            fixture
                .shared_state
                .playback_recovery_count
                .load(Ordering::Relaxed),
            0
        );
    }

    #[test]
    fn ensure_playback_progress_replays_first_after_play_returns_without_callback() {
        let fixture = CommandFixture::new();
        fixture
            .shared_state
            .load_generation
            .store(12, Ordering::Release);
        fixture.shared_state.state.store(PlayerState::Playing);
        fixture.shared_state.stream_play_returned_ms.store(
            playback_phase_time_ms().saturating_sub(PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS + 1),
            Ordering::Release,
        );
        fixture
            .shared_state
            .stream_play_generation
            .store(12, Ordering::Release);

        let mut backend = TestBackend;
        let flow = handle_audio_command(
            AudioCommand::EnsurePlaybackProgress {
                generation: 12,
                replay_attempted: false,
            },
            &mut backend,
            &fixture.context(),
        );

        assert!(matches!(flow, AudioCommandFlow::Continue));
        assert_eq!(
            fixture
                .shared_state
                .playback_recovery_count
                .load(Ordering::Relaxed),
            0
        );
        assert!(
            fixture
                .shared_state
                .audio_command_ensure_progress_received_ms
                .load(Ordering::Relaxed)
                > 0
        );
        assert!(
            fixture
                .shared_state
                .audio_command_ensure_progress_completed_ms
                .load(Ordering::Relaxed)
                > 0
        );
    }

    #[test]
    fn ensure_playback_progress_rebuilds_running_stream_without_replay() {
        let fixture = CommandFixture::new();
        fixture
            .shared_state
            .load_generation
            .store(12, Ordering::Release);
        fixture.shared_state.state.store(PlayerState::Playing);
        fixture.shared_state.stream_play_returned_ms.store(
            playback_phase_time_ms().saturating_sub(PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS + 1),
            Ordering::Release,
        );
        fixture
            .shared_state
            .stream_play_generation
            .store(12, Ordering::Release);
        fixture
            .shared_state
            .active_stream_running
            .store(true, Ordering::Release);

        let mut backend = RecoveryRecordingBackend::new(AudioCommandFlow::Continue);
        let flow = handle_audio_command(
            AudioCommand::EnsurePlaybackProgress {
                generation: 12,
                replay_attempted: false,
            },
            &mut backend,
            &fixture.context(),
        );

        assert!(matches!(flow, AudioCommandFlow::StartPlayback));
        assert_eq!(backend.replay_calls, 0);
        assert_eq!(backend.recover_calls, 1);
        assert_eq!(
            fixture
                .shared_state
                .playback_recovery_count
                .load(Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn ensure_playback_progress_replays_non_running_stream_before_rebuild() {
        let fixture = CommandFixture::new();
        fixture
            .shared_state
            .load_generation
            .store(12, Ordering::Release);
        fixture.shared_state.state.store(PlayerState::Playing);
        fixture.shared_state.stream_play_returned_ms.store(
            playback_phase_time_ms().saturating_sub(PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS + 1),
            Ordering::Release,
        );
        fixture
            .shared_state
            .stream_play_generation
            .store(12, Ordering::Release);
        fixture
            .shared_state
            .active_stream_running
            .store(false, Ordering::Release);

        let mut backend = RecoveryRecordingBackend::new(AudioCommandFlow::Continue);
        let flow = handle_audio_command(
            AudioCommand::EnsurePlaybackProgress {
                generation: 12,
                replay_attempted: false,
            },
            &mut backend,
            &fixture.context(),
        );

        assert!(matches!(flow, AudioCommandFlow::Continue));
        assert_eq!(backend.replay_calls, 1);
        assert_eq!(backend.recover_calls, 0);
        assert_eq!(
            fixture
                .shared_state
                .playback_recovery_count
                .load(Ordering::Relaxed),
            0
        );
    }

    #[test]
    fn ensure_playback_progress_recovers_after_replay_grace_without_callback() {
        let fixture = CommandFixture::new();
        fixture
            .shared_state
            .load_generation
            .store(12, Ordering::Release);
        fixture.shared_state.state.store(PlayerState::Playing);
        fixture.shared_state.stream_play_returned_ms.store(
            playback_phase_time_ms().saturating_sub(PLAYBACK_PROGRESS_REPLAY_GRACE_MS + 1),
            Ordering::Release,
        );
        fixture
            .shared_state
            .stream_play_generation
            .store(12, Ordering::Release);

        let mut backend = TestBackend;
        let flow = handle_audio_command(
            AudioCommand::EnsurePlaybackProgress {
                generation: 12,
                replay_attempted: true,
            },
            &mut backend,
            &fixture.context(),
        );

        assert!(matches!(flow, AudioCommandFlow::StartPlayback));
        assert_eq!(
            fixture
                .shared_state
                .playback_recovery_count
                .load(Ordering::Relaxed),
            1
        );
    }
}
