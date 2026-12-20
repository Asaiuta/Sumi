//! Shared audio command semantics.
//!
//! Backend modules own how a command touches their output primitive. This
//! module owns the state, DSP, loudness, and generation semantics that must not
//! drift between CPAL and WASAPI.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use cpal::traits::StreamTrait;

use super::dsp::LockfreeDspContext;
use super::output_stream::BuiltOutputStream;
use super::state::{
    AudioCommand, EVENT_LOAD_ERROR, EVENT_PLAYBACK_STARTED, PlayerState, SharedState,
};
use super::track_loudness::refresh_loaded_loudness;
use crate::processor::AtomicLoudnessState;

pub(super) enum AudioCommandFlow {
    Continue,
    StartPlayback,
    StopPlayback,
    ShutdownThread,
}

pub(super) trait AudioCommandBackend {
    fn play(&mut self, shared_state: &SharedState) -> AudioCommandFlow;
    fn pause(&mut self, shared_state: &SharedState);
    fn seek(&mut self, frame: u64) -> Result<(), String>;
    fn stop(&mut self, shared_state: &SharedState);
    fn stop_for_load(&mut self, shared_state: &SharedState);
    fn recover_playback(&mut self, shared_state: &SharedState) -> AudioCommandFlow;
    fn shutdown(&mut self, shared_state: &SharedState);
    fn output_label(&self) -> &'static str;
}

pub(super) struct SharedAudioCommandContext<'a> {
    pub shared_state: &'a Arc<SharedState>,
    pub dsp_ctx: &'a Arc<LockfreeDspContext>,
    pub loudness_state: &'a Arc<AtomicLoudnessState>,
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
                if !shared_state
                    .output_runtime
                    .active_stream_running
                    .load(Ordering::Acquire)
                {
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

    fn seek(&mut self, _frame: u64) -> Result<(), String> {
        Ok(())
    }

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
    if shared_state
        .output_runtime
        .active_stream_running
        .load(Ordering::Acquire)
    {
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

pub(super) fn park_output_stream_for_recovery(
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

pub(super) fn handle_audio_command<B: AudioCommandBackend>(
    command: AudioCommand,
    backend: &mut B,
    context: &SharedAudioCommandContext<'_>,
) -> AudioCommandFlow {
    match command {
        #[cfg(test)]
        AudioCommand::Fence(_) => panic!("fence must be handled by the audio runtime owner"),
        AudioCommand::InstallWindowedSession { .. }
        | AudioCommand::InstallPendingWindowedSession { .. }
        | AudioCommand::CancelPendingWindowedSession
        | AudioCommand::SetAbLoopRegion(_) => {
            log::error!("streaming windowed session install bypassed the audio runtime owner");
            AudioCommandFlow::Continue
        }
        AudioCommand::ReinitializeOutput => {
            log::error!("output reinitialization bypassed its audio-thread owner");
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
            if let Err(error) = backend.seek(frame) {
                log::warn!(
                    "{} seek command was not admitted; recovering output: {error}",
                    backend.output_label()
                );
                return backend.recover_playback(context.shared_state);
            }
            AudioCommandFlow::Continue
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
                    super::dsp::EqTransitionRequest {
                        request_id,
                        ir_data,
                        channels,
                        gains,
                        iir_enabled,
                        preamp_gain,
                    },
                    runtime,
                );
            }
            AudioCommandFlow::Continue
        }
        AudioCommand::SetNoiseShaperCurve { curve } => {
            *context.shared_state.dsp.noise_shaper_curve.write() = curve;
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
                context.shared_state,
                context.loudness_state,
                context.target_lufs.get(),
                context.replaygain_reference_lufs,
            );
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
    if shared_state.state.load() == PlayerState::Paused {
        shared_state.fade.request_resume();
    }
    shared_state.state.store(PlayerState::Playing);
    shared_state
        .events
        .event_flags
        .fetch_or(EVENT_PLAYBACK_STARTED, Ordering::Release);
}

fn seek_frame_for_time(shared_state: &SharedState, time: f64) -> u64 {
    let sample_rate = shared_state.sample_rate.load(Ordering::Relaxed) as f64;
    let total_frames = shared_state.total_frames.load(Ordering::Relaxed);
    ((time * sample_rate) as u64).min(total_frames)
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
    shared_state.record_source_failure(generation);
    shared_state
        .loading
        .is_loading
        .store(false, Ordering::Release);
    shared_state
        .loading
        .load_progress
        .store(0, Ordering::Relaxed);
    shared_state
        .diagnostics
        .load_error_count
        .fetch_add(1, Ordering::Relaxed);
    *shared_state.loading.load_error.write() = Some(message);
    shared_state
        .events
        .event_flags
        .fetch_or(EVENT_LOAD_ERROR, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::processor::{
        AtomicCrossfeedParams, AtomicDynamicLoudnessParams, AtomicDynamicLoudnessTelemetry,
        AtomicIirEqParams, AtomicNoiseShaperParams, AtomicPeakLimiterParams,
        AtomicSaturationParams, AtomicVolumeParams,
    };

    struct CommandFixture {
        shared_state: Arc<SharedState>,
        dsp_ctx: Arc<LockfreeDspContext>,
        loudness_state: Arc<AtomicLoudnessState>,
        target_lufs: Cell<f64>,
    }

    impl CommandFixture {
        fn new() -> Self {
            let eq_params = Arc::new(AtomicIirEqParams::new());
            let saturation_params = Arc::new(AtomicSaturationParams::new());
            let crossfeed_params = Arc::new(AtomicCrossfeedParams::new());
            let limiter_params = Arc::new(AtomicPeakLimiterParams::new());
            let volume_params = Arc::new(AtomicVolumeParams::new());
            let noise_shaper_params = Arc::new(AtomicNoiseShaperParams::new());
            let dynamic_loudness_params = Arc::new(AtomicDynamicLoudnessParams::new());
            let dynamic_loudness_telemetry = Arc::new(AtomicDynamicLoudnessTelemetry::new());
            let (dsp_ctx, _chain) = LockfreeDspContext::new(
                crate::player::DspContextParameters {
                    eq_params,
                    saturation_params,
                    crossfeed_params,
                    limiter_params,
                    volume_params,
                    noise_shaper_params,
                    dynamic_loudness_params,
                    dynamic_loudness_telemetry,
                },
                2,
                44_100,
            )
            .expect("dsp context");

            Self {
                shared_state: Arc::new(SharedState::new()),
                dsp_ctx: Arc::new(dsp_ctx),
                loudness_state: Arc::new(AtomicLoudnessState::default()),
                target_lufs: Cell::new(-14.0),
            }
        }

        fn context(&self) -> SharedAudioCommandContext<'_> {
            SharedAudioCommandContext {
                shared_state: &self.shared_state,
                dsp_ctx: &self.dsp_ctx,
                loudness_state: &self.loudness_state,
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

        fn seek(&mut self, _frame: u64) -> Result<(), String> {
            Ok(())
        }

        fn stop(&mut self, _shared_state: &SharedState) {}

        fn stop_for_load(&mut self, _shared_state: &SharedState) {}

        fn recover_playback(&mut self, _shared_state: &SharedState) -> AudioCommandFlow {
            AudioCommandFlow::StartPlayback
        }

        fn shutdown(&mut self, _shared_state: &SharedState) {}

        fn output_label(&self) -> &'static str {
            "test"
        }
    }

    struct RecoveryRecordingBackend {
        recover_calls: usize,
        seek_calls: usize,
        seek_error: Option<String>,
    }

    impl RecoveryRecordingBackend {
        fn new() -> Self {
            Self {
                recover_calls: 0,
                seek_calls: 0,
                seek_error: None,
            }
        }
    }

    impl AudioCommandBackend for RecoveryRecordingBackend {
        fn play(&mut self, _shared_state: &SharedState) -> AudioCommandFlow {
            AudioCommandFlow::Continue
        }

        fn pause(&mut self, _shared_state: &SharedState) {}

        fn seek(&mut self, _frame: u64) -> Result<(), String> {
            self.seek_calls += 1;
            self.seek_error.clone().map_or(Ok(()), Err)
        }

        fn stop(&mut self, _shared_state: &SharedState) {}

        fn stop_for_load(&mut self, _shared_state: &SharedState) {}

        fn recover_playback(&mut self, _shared_state: &SharedState) -> AudioCommandFlow {
            self.recover_calls += 1;
            AudioCommandFlow::StartPlayback
        }

        fn shutdown(&mut self, _shared_state: &SharedState) {}

        fn output_label(&self) -> &'static str {
            "recovery-recording"
        }
    }

    #[test]
    fn failed_seek_delivery_recovers_output_after_publishing_the_target() {
        let fixture = CommandFixture::new();
        fixture
            .shared_state
            .sample_rate
            .store(10, Ordering::Relaxed);
        fixture
            .shared_state
            .total_frames
            .store(100, Ordering::Relaxed);
        let mut backend = RecoveryRecordingBackend::new();
        backend.seek_error = Some("WASAPI command channel closed".into());

        let flow = handle_audio_command(AudioCommand::Seek(2.0), &mut backend, &fixture.context());

        assert!(matches!(flow, AudioCommandFlow::StartPlayback));
        assert_eq!(fixture.shared_state.position_frames(), 0);
        let (_, consumed) = fixture.shared_state.playback_clock.consume_pending_seek();
        assert!(consumed, "recovery must retain the published seek request");
        assert_eq!(fixture.shared_state.position_frames(), 20);
        assert_eq!(backend.seek_calls, 1);
        assert_eq!(backend.recover_calls, 1);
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
        shared.events.event_flags.swap(0, Ordering::AcqRel);
        // Exercise the production lifecycle decisions without opening hardware.
        let mut stream = None;
        let mut parked = Vec::new();
        let mut backend = CpalCommandBackend::new(&mut stream, &mut parked);
        backend.pause(&shared);
        backend.stop_for_load(&shared);
        backend.stop(&shared);
        assert_eq!(*shared.output.read(), Some(output.clone()));
        assert_eq!(shared.events.event_flags.swap(0, Ordering::AcqRel), 0);

        backend.recover_playback(&shared);
        assert!(shared.output.read().is_none());
        assert_eq!(
            shared.events.event_flags.swap(0, Ordering::AcqRel),
            super::super::state::EVENT_TRANSPORT_INVALIDATED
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
            let revision = fixture
                .shared_state
                .diagnostics
                .seek_revision
                .load(Ordering::Acquire);
            handle_audio_command(
                AudioCommand::StopForLoad,
                &mut TestBackend,
                &fixture.context(),
            );
            assert_eq!(fixture.shared_state.state.load(), intent);
            assert_eq!(
                fixture
                    .shared_state
                    .diagnostics
                    .seek_revision
                    .load(Ordering::Acquire),
                revision
            );
        }
    }

    #[test]
    fn load_error_clears_loading_and_records_error_after_generation_match() {
        let fixture = CommandFixture::new();
        fixture
            .shared_state
            .loading
            .load_generation
            .store(8, Ordering::Release);
        fixture
            .shared_state
            .loading
            .is_loading
            .store(true, Ordering::Release);
        fixture
            .shared_state
            .loading
            .load_progress
            .store(61, Ordering::Relaxed);
        fixture.shared_state.state.store(PlayerState::Playing);
        fixture.shared_state.begin_source_open(42.5);

        let mut backend = TestBackend;
        handle_audio_command(
            AudioCommand::LoadError {
                generation: 8,
                message: "decode failed".to_string(),
            },
            &mut backend,
            &fixture.context(),
        );

        assert!(
            !fixture
                .shared_state
                .loading
                .is_loading
                .load(Ordering::Acquire)
        );
        assert_eq!(
            fixture
                .shared_state
                .loading
                .load_progress
                .load(Ordering::Relaxed),
            0
        );
        assert_eq!(
            fixture.shared_state.loading.load_error.read().as_deref(),
            Some("decode failed")
        );
        assert_eq!(
            fixture
                .shared_state
                .diagnostics
                .load_error_count
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(fixture.shared_state.state.load(), PlayerState::Stopped);
        assert_eq!(
            fixture.shared_state.failed_source(),
            Some((PlayerState::Playing, 42.5))
        );
        fixture.shared_state.next_load_generation();
        assert!(fixture.shared_state.failed_source().is_none());
        assert_ne!(
            fixture
                .shared_state
                .events
                .event_flags
                .load(Ordering::Relaxed)
                & EVENT_LOAD_ERROR,
            0
        );
    }
}
