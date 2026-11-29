//! Audio thread implementation
//!
//! Contains the main audio thread that handles commands and manages playback.

use std::cell::Cell;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod output_watchdog;
use output_watchdog::OutputWatchdog;

use cpal::traits::StreamTrait;
use crossbeam::channel::{Receiver, RecvTimeoutError, Sender};

use super::command_handlers::{
    handle_audio_command as handle_shared_audio_command, AudioCommandFlow, CpalCommandBackend,
    SharedAudioCommandContext,
};
use super::dsp::{DspContextParameters, LockfreeDspContext};
use super::output_stream::{
    activate_started_stream, build_fallback_output_stream, build_requested_output_stream,
    detect_output_bits, prepare_playback_output, refresh_cpal_output, BuiltOutputStream,
    OutputStreamContext, ResamplerConfig,
};
use super::spectrum::SpectrumBatch;
use super::state::{AudioCommand, PlayerState, SharedState, OUTCOME_ABANDONED, OUTCOME_ACTIVATED};
use super::streaming::producer::{PersistentProducerHandle, ProducerReaper};
use super::streaming::session::PersistentStreamingSession;
#[cfg(windows)]
use super::wasapi_loop::{handle_wasapi_exclusive, WasapiCommandBackend, WasapiPlaybackOutcome};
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

struct DeferredStreamingInstall {
    generation: u64,
    settings_revision: u64,
    autoplay: bool,
    cached_loudness: Option<super::state::CachedLoudness>,
    session: PersistentStreamingSession,
}

struct DeferredPendingStreamingInstall {
    generation: u64,
    preload_generation: u64,
    metadata: crate::decoder::TrackMetadata,
    session: PersistentStreamingSession,
}

struct AudioThreadRuntime {
    workers: Arc<super::workers::Workers>,
    cmd_rx: Receiver<AudioCommand>,
    stream: Option<BuiltOutputStream>,
    #[cfg(windows)]
    exclusive_player: Option<crate::wasapi_output::WasapiExclusivePlayer>,
    output_watchdog: OutputWatchdog,
    output_negotiation: super::output_stream::OutputNegotiationCache,
    parked_streams: Vec<BuiltOutputStream>,
    shared_state: Arc<SharedState>,
    dsp_ctx: Arc<LockfreeDspContext>,
    loudness_state: Arc<AtomicLoudnessState>,
    spectrum_tx: Sender<SpectrumBatch>,
    phase_response: PhaseResponse,
    target_lufs: f64,
    replaygain_reference_lufs: f64,
    streaming_session: Option<PersistentStreamingSession>,
    pending_streaming_session: Option<PersistentStreamingSession>,
    deferred_streaming_install: Option<DeferredStreamingInstall>,
    deferred_pending_streaming_install: Option<DeferredPendingStreamingInstall>,
    retry_active_streaming_clear: bool,
    retry_pending_streaming_clear: Option<bool>,
    streaming_reaper: ProducerReaper,
    pending_streaming_retire: Vec<PersistentProducerHandle>,
    streaming_autoplay_pending: bool,
    streaming_ready_generation: u64,
    streaming_settings_revision: u64,
    eq_transition_pending: bool,
}

impl AudioThreadRuntime {
    fn run(&mut self) {
        loop {
            self.retry_deferred_publications();
            let timeout = if self.eq_transition_pending
                || self.deferred_streaming_install.is_some()
                || self.deferred_pending_streaming_install.is_some()
                || self.retry_active_streaming_clear
                || self.retry_pending_streaming_clear.is_some()
                || (self.streaming_session.is_some()
                    && (self.shared_state.state.load() == PlayerState::Playing
                        || self.shared_state.loading.is_loading.load(Ordering::Acquire)
                        || self.streaming_autoplay_pending))
            {
                STREAMING_SESSION_STATE_POLL_INTERVAL
            } else {
                PARKED_STREAM_IDLE_RELEASE_INTERVAL
            };
            match self.cmd_rx.recv_timeout(timeout) {
                Ok(command) => {
                    self.sync_pending_swap();
                    self.publish_manual_promote_receipt();
                    self.drain_abandoned_pending_streaming();
                    let control = self.handle_audio_command(command);
                    self.publish_manual_promote_receipt();
                    if matches!(control, ThreadControl::Shutdown) {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.sync_pending_swap();
                    self.publish_manual_promote_receipt();
                    self.drain_abandoned_pending_streaming();
                    self.maintain_parked_streams();
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.eq_transition_pending = self
                .dsp_ctx
                .maintain_eq_transition(&self.shared_state.settings_runtime);
            self.maintain_output_health();
            // Free resources the audio callback retired (old buffers, replaced DSP
            // chains, consumed streaming chunks) here on the non-realtime audio thread.
            self.shared_state.drain_retired_audio_resources();
            self.shared_state.stretch.reap(false);
            self.retry_streaming_retire();
            if self.maintain_streaming_session()
                && matches!(self.start_playback(), ThreadControl::Shutdown)
            {
                break;
            }
        }

        #[cfg(windows)]
        drop(self.exclusive_player.take());
        drop(self.stream.take());
        self.release_parked_streams();
        self.shared_state
            .drain_retired_audio_resources_after_quiescence();
        self.shared_state.clear_active_output_stream();
        self.clear_streaming_sessions(false);
        while self.retry_active_streaming_clear || self.retry_pending_streaming_clear.is_some() {
            self.shared_state
                .drain_retired_audio_resources_after_quiescence();
            self.retry_deferred_publications();
        }
        self.publish_manual_promote_receipt();
        self.retry_streaming_retire();
        self.shared_state
            .drain_retired_audio_resources_after_quiescence();
        self.shared_state.stretch.reap(true);
    }

    fn handle_audio_command(&mut self, command: AudioCommand) -> ThreadControl {
        refresh_cpal_output(&mut self.stream, &self.shared_state);
        #[cfg(windows)]
        self.reap_finished_exclusive_output();
        let command = match command {
            #[cfg(test)]
            AudioCommand::Fence(reply) => {
                let _ = reply.send(());
                return ThreadControl::Continue;
            }
            AudioCommand::InstallWindowedSession {
                generation,
                settings_revision,
                autoplay,
                cached_loudness,
                session,
            } => {
                // A fresh active session supersedes any gapless preload target.
                self.discard_deferred_streaming_install();
                self.discard_deferred_pending_install();
                if !self.clear_pending_streaming(true) {
                    self.defer_streaming_install(
                        generation,
                        settings_revision,
                        autoplay,
                        cached_loudness,
                        *session,
                    );
                    return ThreadControl::Continue;
                }
                self.install_streaming_session(
                    generation,
                    settings_revision,
                    autoplay,
                    cached_loudness,
                    *session,
                );
                return ThreadControl::Continue;
            }
            AudioCommand::InstallPendingWindowedSession {
                generation,
                preload_generation,
                metadata,
                session,
            } => {
                self.discard_deferred_pending_install();
                self.install_pending_streaming_session(
                    generation,
                    preload_generation,
                    metadata,
                    *session,
                );
                self.drain_abandoned_pending_streaming();
                return ThreadControl::Continue;
            }
            AudioCommand::CancelPendingWindowedSession => {
                self.discard_deferred_pending_install();
                self.clear_pending_streaming(true);
                return ThreadControl::Continue;
            }
            AudioCommand::SetAbLoopRegion(command) => {
                self.sync_pending_swap();
                let shared = Arc::clone(&self.shared_state);
                if let Some(_publication) = shared.lock_load_publication(command.load_generation) {
                    if let Some(session) = self.streaming_session.as_ref() {
                        let active = shared.streaming.windowed_session_rt.load_full();
                        if Arc::ptr_eq(&session.rt, &command.rt)
                            && active
                                .as_ref()
                                .is_some_and(|rt| Arc::ptr_eq(rt, &command.rt))
                        {
                            apply_ab_retention_command(session, *command);
                        }
                    }
                }
                return ThreadControl::Continue;
            }
            AudioCommand::Seek(time) => {
                log::info!(
                    "windowed src-seek: Seek cmd time={time} windowed_session={}",
                    self.streaming_session.is_some()
                );
                if let Some(session) = self.streaming_session.as_ref() {
                    // Bind the seek phase to this session's generation so the
                    // callback's ready/first-position stamps are accepted for
                    // the generation the seek actually belongs to.
                    self.shared_state
                        .mark_seek_generation_applied(session.producer.generation());
                    if request_resident_window_seek(&self.shared_state, session, time).is_none() {
                        request_persistent_source_seek(session, time);
                    }
                    #[cfg(windows)]
                    if let Some(error) = self.exclusive_player.as_ref().and_then(|player| {
                        let frame = (time.max(0.0) * f64::from(session.output_sample_rate)) as u64;
                        player.seek(frame).err()
                    }) {
                        log::warn!(
                            "WASAPI seek dispatch failed after source seek; restarting output: {error}"
                        );
                        return self.start_playback();
                    }
                    return ThreadControl::Continue;
                }
                AudioCommand::Seek(time)
            }
            command => command,
        };
        if matches!(command, AudioCommand::Play) {
            log::info!("Received Play command");
        }
        let replacing_track = matches!(command, AudioCommand::StopForLoad);

        let target_lufs = Cell::new(self.target_lufs);
        let flow = {
            let context = SharedAudioCommandContext {
                workers: &self.workers,
                shared_state: &self.shared_state,
                dsp_ctx: &self.dsp_ctx,
                loudness_state: &self.loudness_state,
                target_lufs: &target_lufs,
                replaygain_reference_lufs: self.replaygain_reference_lufs,
            };

            #[cfg(windows)]
            if self.exclusive_player.is_some() {
                let mut backend = WasapiCommandBackend {
                    player: &mut self.exclusive_player,
                };
                handle_shared_audio_command(command, &mut backend, &context)
            } else {
                let mut backend =
                    CpalCommandBackend::new(&mut self.stream, &mut self.parked_streams);
                handle_shared_audio_command(command, &mut backend, &context)
            }
            #[cfg(not(windows))]
            {
                let mut backend =
                    CpalCommandBackend::new(&mut self.stream, &mut self.parked_streams);
                handle_shared_audio_command(command, &mut backend, &context)
            }
        };
        self.target_lufs = target_lufs.get();
        if replacing_track {
            // Stop keeps the loaded track seekable. A new load must retire its
            // session before publishing a different buffer/rate, including a
            // full-buffer load that will never install another Windowed session.
            self.clear_streaming_sessions(true);
        }

        match flow {
            AudioCommandFlow::Continue | AudioCommandFlow::StopPlayback => ThreadControl::Continue,
            AudioCommandFlow::StartPlayback => self.start_playback(),
            AudioCommandFlow::ShutdownThread => ThreadControl::Shutdown,
        }
    }

    fn install_streaming_session(
        &mut self,
        generation: u64,
        settings_revision: u64,
        autoplay: bool,
        cached_loudness: Option<super::state::CachedLoudness>,
        session: PersistentStreamingSession,
    ) {
        let shared = Arc::clone(&self.shared_state);
        let mut incoming = Some(session);
        let Some(_commit) = shared.lock_load_publication(generation) else {
            self.retire_streaming_session(incoming.take().expect("incoming session"));
            return;
        };
        let target_rt = Arc::clone(&incoming.as_ref().expect("incoming session").rt);
        let mut previous = None;
        let published = shared.publish_windowed_session_rt_with(Some(target_rt), || {
            #[cfg(test)]
            shared.before_publish(super::state::PublishPoint::StreamingInstall);
            previous = self
                .streaming_session
                .replace(incoming.take().expect("incoming session"));
            let active = self
                .streaming_session
                .as_ref()
                .expect("session was just installed");
            self.shared_state
                .sample_rate
                .store(u64::from(active.output_sample_rate), Ordering::Release);
            self.shared_state
                .channels
                .store(active.channels as u64, Ordering::Release);
            self.shared_state
                .total_frames
                .store(active.total_frames, Ordering::Release);
            *self.shared_state.track_metadata.write() = active.metadata.clone();
            // Keep this snapshot for later loudness refreshes as well as load-time apply.
            *self.shared_state.current_cached_loudness.write() = cached_loudness.clone();
            super::track_loudness::apply_loaded_track_loudness(
                &self.workers,
                &self.shared_state,
                &self.loudness_state,
                super::track_loudness::LoadedTrackLoudness {
                    metadata: &active.metadata,
                    cached_loudness: cached_loudness.as_ref(),
                    samples: None,
                    channels: active.channels,
                    sample_rate: active.output_sample_rate,
                    target_lufs: self.target_lufs,
                    replaygain_reference_lufs: self.replaygain_reference_lufs,
                },
            );
            self.streaming_autoplay_pending = autoplay;
            self.streaming_ready_generation = 0;
            self.streaming_settings_revision = settings_revision;
            self.shared_state
                .streaming
                .windowed_streaming_enabled
                .store(true, Ordering::Release);
            self.shared_state
                .streaming
                .streaming_active
                .store(true, Ordering::Release);
        });
        if !published {
            self.defer_streaming_install(
                generation,
                settings_revision,
                autoplay,
                cached_loudness,
                incoming.take().expect("unpublished session remains owned"),
            );
            return;
        }
        self.retry_active_streaming_clear = false;
        if let Some(previous) = previous {
            self.retire_streaming_session(previous);
        }
    }

    /// Install a gapless-preloaded session only after its pending RT slot has
    /// admitted retirement of any displaced view. Pressure leaves the prior
    /// owner and slot intact and retains this session for a later retry.
    fn install_pending_streaming_session(
        &mut self,
        generation: u64,
        preload_generation: u64,
        metadata: crate::decoder::TrackMetadata,
        session: PersistentStreamingSession,
    ) {
        let shared = Arc::clone(&self.shared_state);
        let mut incoming = Some(session);
        let mut incoming_metadata = Some(metadata);
        let Some(_publication) = shared.lock_preload_publication(preload_generation) else {
            self.retire_streaming_session(incoming.take().expect("pending session"));
            return;
        };
        if self
            .shared_state
            .loading
            .load_generation
            .load(Ordering::Acquire)
            != generation
        {
            log::debug!(
                "windowed gapless: pending install stale (gen {} vs load {}), retiring",
                generation,
                self.shared_state
                    .loading
                    .load_generation
                    .load(Ordering::Acquire)
            );
            self.retire_streaming_session(incoming.take().expect("pending session"));
            return;
        }

        let pending_rt = Arc::clone(&incoming.as_ref().expect("pending session").rt);
        let was_ready = shared
            .preload
            .streaming_pending_ready
            .swap(false, Ordering::AcqRel);
        let mut previous = None;
        let published =
            shared.publish_pending_windowed_session_rt_with(Some(Arc::clone(&pending_rt)), || {
                pending_rt.publish_pending_preload_identity(
                    super::streaming::rt_view::PendingPreloadIdentity {
                        load_generation: generation,
                        preload_generation,
                        queue_entry_id: shared.pending_queue_entry_id(),
                    },
                );
                previous = self
                    .pending_streaming_session
                    .replace(incoming.take().expect("pending session"));
                *shared.pending_metadata.write() = incoming_metadata.take();
                let pending = self
                    .pending_streaming_session
                    .as_ref()
                    .expect("pending session was just installed");
                shared
                    .preload
                    .streaming_pending_total_frames
                    .store(pending.total_frames, Ordering::Release);
                shared
                    .preload
                    .streaming_pending_generation
                    .store(generation, Ordering::Release);
                shared
                    .preload
                    .streaming_pending_channels
                    .store(pending.channels as u64, Ordering::Release);
                shared
                    .preload
                    .streaming_pending_ready
                    .store(true, Ordering::Release);
            });
        if !published {
            if shared.preload.windowed_pending_rt.load().is_some() {
                shared
                    .preload
                    .streaming_pending_ready
                    .store(was_ready, Ordering::Release);
            }
            self.defer_pending_streaming_install(
                generation,
                preload_generation,
                incoming_metadata
                    .take()
                    .expect("unpublished metadata remains owned"),
                incoming.take().expect("unpublished session remains owned"),
            );
            return;
        }
        self.retry_pending_streaming_clear = None;
        if let Some(previous) = previous {
            self.retire_streaming_session(previous);
        }
        log::debug!(
            "windowed gapless: pending session installed (gen {})",
            generation
        );
    }

    /// Clear the pending preload only after the shared slot has admitted a
    /// retirement credit. If the callback wins the slot race or capacity is full,
    /// retain the owner and retry after the next bounded drain.
    fn clear_pending_streaming(&mut self, retire_if_unswapped: bool) -> bool {
        if self
            .shared_state
            .preload
            .streaming_swap_requested
            .load(Ordering::Acquire)
        {
            self.sync_pending_swap();
            if self.pending_streaming_session.is_none() {
                self.retry_pending_streaming_clear = None;
                return true;
            }
        }

        let shared = Arc::clone(&self.shared_state);
        if shared.preload.windowed_pending_rt.load().is_none() {
            shared
                .preload
                .streaming_pending_ready
                .store(false, Ordering::Release);
            if retire_if_unswapped && self.pending_streaming_session.is_some() {
                // The callback may have detached the slot but not yet published
                // its swap receipt. Keep the sole producer owner until sync wins.
                self.sync_pending_swap();
                if self.pending_streaming_session.is_some() {
                    self.retry_pending_streaming_clear = Some(true);
                    return false;
                }
            } else if let Some(session) = self.pending_streaming_session.take() {
                self.retire_streaming_session(session);
            }
            self.retry_pending_streaming_clear = None;
            return true;
        }

        let mut removed_session = None;
        let cleared = shared.publish_pending_windowed_session_rt_with(None, || {
            shared
                .preload
                .streaming_pending_ready
                .store(false, Ordering::Release);
            removed_session = self.pending_streaming_session.take();
        });
        if !cleared {
            self.retry_pending_streaming_clear = Some(retire_if_unswapped);
            return false;
        }
        self.retry_pending_streaming_clear = None;
        if let Some(session) = removed_session {
            self.retire_streaming_session(session);
        }
        true
    }

    /// Consume a callback-requested pending→active swap (one shot per swap).
    /// The callback already republished the RT; here we only swap the
    /// expensive owning session so seek/maintain/retire keep working, and
    /// retire the displaced one.
    /// Consume the callback's end-of-queue abandon signal and retire any
    /// staged windowed preload session (ledger hygiene: no dead pending window).
    fn drain_abandoned_pending_streaming(&mut self) {
        let generation = self
            .shared_state
            .preload
            .streaming_pending_abandon_generation
            .load(Ordering::Acquire);
        if generation == 0 {
            return;
        }
        let Some((identity, failed)) =
            self.pending_streaming_session.as_ref().and_then(|session| {
                session.rt.pending_preload_identity().map(|identity| {
                    (
                        identity,
                        session.rt.producer().decode_state
                            == super::streaming::rt_view::StreamingDecodeState::Failed,
                    )
                })
            })
        else {
            return;
        };
        let shared = Arc::clone(&self.shared_state);
        match pending_abandon_disposition(
            identity,
            generation,
            shared.loading.load_generation.load(Ordering::Acquire),
        ) {
            PendingAbandonDisposition::WaitForSession => return,
            PendingAbandonDisposition::RetireStaleSession => {
                if let Some(session) = self.pending_streaming_session.take() {
                    self.retire_streaming_session(session);
                }
                let _ = shared
                    .preload
                    .streaming_pending_abandon_generation
                    .compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire);
                return;
            }
            PendingAbandonDisposition::ClearStaleRequest => {
                let _ = shared
                    .preload
                    .streaming_pending_abandon_generation
                    .compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire);
                return;
            }
            PendingAbandonDisposition::RetireSession => {}
        }
        if identity.queue_entry_id != shared.pending_queue_entry_id() {
            let _ = shared
                .preload
                .streaming_pending_abandon_generation
                .compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire);
            return;
        }
        let Some(_publication) = shared.lock_preload_publication(generation) else {
            let _ = shared
                .preload
                .streaming_pending_abandon_generation
                .compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire);
            return;
        };
        if !shared.withdraw_staged_preload() {
            self.sync_pending_swap();
            let _ = shared
                .preload
                .streaming_pending_abandon_generation
                .compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire);
            return;
        }
        if failed {
            shared.report_preload_failure_locked(
                identity.load_generation,
                identity.preload_generation,
                identity.queue_entry_id,
            );
        }
        self.clear_pending_streaming(false);
        let _ = shared
            .preload
            .streaming_pending_abandon_generation
            .compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire);
    }

    fn publish_manual_promote_receipt(&self) {
        publish_manual_promote_receipt_for_state(&self.shared_state);
    }

    fn sync_pending_swap(&mut self) {
        if !self
            .shared_state
            .preload
            .streaming_swap_requested
            .swap(false, Ordering::AcqRel)
        {
            return;
        }
        let Some(pending) = self.pending_streaming_session.take() else {
            let (generation, phase) = self.shared_state.preload_claim_snapshot();
            if matches!(
                phase,
                crate::player::PreloadClaimPhase::SwappedNatural
                    | crate::player::PreloadClaimPhase::SwappedManual
            ) {
                self.shared_state.abandon_claimed_preload(generation);
            }
            return;
        };
        self.shared_state
            .preload
            .streaming_pending_ready
            .store(false, Ordering::Release);
        let active = self.shared_state.streaming.windowed_session_rt.load_full();
        if self
            .shared_state
            .loading
            .load_generation
            .load(Ordering::Acquire)
            != pending.producer.generation()
            || active
                .as_ref()
                .is_none_or(|rt| !Arc::ptr_eq(rt, &pending.rt))
        {
            if let Some(identity) = pending.rt.pending_preload_identity() {
                self.shared_state
                    .abandon_claimed_preload(identity.preload_generation);
            }
            self.retire_streaming_session(pending);
            return;
        }
        if let Some(previous) = self.streaming_session.replace(pending) {
            self.retire_streaming_session(previous);
        }
        // The promoted window is now the live one: charge its bytes under the
        // active owner so ledger balances mirror what is playing.
        if let Some(session) = self.streaming_session.as_ref() {
            session
                .reown_window(crate::player::streaming::memory::DecodedMemoryOwner::ActiveWindow);
            if let Some(identity) = session.rt.pending_preload_identity() {
                let _ = self
                    .shared_state
                    .mark_preload_installed(identity.preload_generation);
            }
        }
    }

    fn maintain_streaming_session(&mut self) -> bool {
        let Some(session) = self.streaming_session.as_ref() else {
            return false;
        };
        let generation = session.producer.generation();
        let Some(_commit) = self.shared_state.lock_load_publication(generation) else {
            return false;
        };
        #[cfg(windows)]
        if self.shared_state.state.load() == PlayerState::Paused && session.rt.identity().active {
            if let (Some(player), Some(request)) =
                (self.exclusive_player.as_ref(), session.rt.seek_request())
            {
                if session
                    .rt
                    .applied_seek()
                    .is_none_or(|applied| applied.serial != request.serial)
                {
                    let _ = player.seek(request.target_frame);
                }
            }
        }
        let start_playback = apply_streaming_session_state(
            &self.shared_state,
            session,
            &mut self.streaming_ready_generation,
            &mut self.streaming_autoplay_pending,
        );
        if self.streaming_ready_generation == generation {
            self.shared_state
                .settings_runtime
                .next_track_applied
                .fetch_max(self.streaming_settings_revision, Ordering::AcqRel);
        }
        start_playback
    }

    fn clear_active_streaming_session(&mut self) -> bool {
        let mut previous = None;
        let shared = Arc::clone(&self.shared_state);
        let cleared = shared.publish_windowed_session_rt_with(None, || {
            previous = self.streaming_session.take();
        });
        if !cleared {
            return false;
        }
        self.retry_active_streaming_clear = false;
        if let Some(session) = previous {
            self.retire_streaming_session(session);
        }
        true
    }

    fn clear_streaming_sessions(&mut self, retire_pending_if_unswapped: bool) {
        self.sync_pending_swap();
        self.drain_abandoned_pending_streaming();
        self.discard_deferred_streaming_install();
        self.discard_deferred_pending_install();
        self.shared_state
            .streaming
            .windowed_streaming_enabled
            .store(false, Ordering::Release);
        // A request admitted for the retiring generation must not survive it; the
        // callback would otherwise swap a pending session that no longer matches.
        self.shared_state
            .preload
            .streaming_promote_requested
            .store(false, Ordering::Release);
        self.shared_state
            .preload
            .streaming_promote_outcome
            .store(OUTCOME_ABANDONED, Ordering::Release);
        if !self.clear_active_streaming_session() {
            self.retry_active_streaming_clear = true;
        }
        if !self.clear_pending_streaming(retire_pending_if_unswapped) {
            self.retry_pending_streaming_clear = Some(retire_pending_if_unswapped);
        }
        self.streaming_autoplay_pending = false;
        self.streaming_ready_generation = 0;
    }

    fn defer_streaming_install(
        &mut self,
        generation: u64,
        settings_revision: u64,
        autoplay: bool,
        cached_loudness: Option<super::state::CachedLoudness>,
        session: PersistentStreamingSession,
    ) {
        if let Some(previous) = self
            .deferred_streaming_install
            .replace(DeferredStreamingInstall {
                generation,
                settings_revision,
                autoplay,
                cached_loudness,
                session,
            })
        {
            self.retire_streaming_session(previous.session);
        }
    }

    fn defer_pending_streaming_install(
        &mut self,
        generation: u64,
        preload_generation: u64,
        metadata: crate::decoder::TrackMetadata,
        session: PersistentStreamingSession,
    ) {
        if let Some(previous) =
            self.deferred_pending_streaming_install
                .replace(DeferredPendingStreamingInstall {
                    generation,
                    preload_generation,
                    metadata,
                    session,
                })
        {
            self.retire_streaming_session(previous.session);
        }
    }

    fn discard_deferred_streaming_install(&mut self) {
        if let Some(deferred) = self.deferred_streaming_install.take() {
            self.retire_streaming_session(deferred.session);
        }
    }

    fn discard_deferred_pending_install(&mut self) {
        if let Some(deferred) = self.deferred_pending_streaming_install.take() {
            self.retire_streaming_session(deferred.session);
        }
    }
    /// Retry owner-slot admissions after the bounded retirement drain. A
    /// failed admission returns to the command loop without waiting or retaining
    /// a publication lock.
    fn retry_deferred_publications(&mut self) {
        self.sync_pending_swap();
        self.drain_abandoned_pending_streaming();

        if let Some(retire_if_unswapped) = self.retry_pending_streaming_clear {
            let _ = self.clear_pending_streaming(retire_if_unswapped);
        }
        if self.retry_active_streaming_clear {
            let _ = self.clear_active_streaming_session();
        }

        if let Some(deferred) = self.deferred_pending_streaming_install.take() {
            self.install_pending_streaming_session(
                deferred.generation,
                deferred.preload_generation,
                deferred.metadata,
                deferred.session,
            );
        }

        if let Some(deferred) = self.deferred_streaming_install.take() {
            if self.retry_pending_streaming_clear.is_some() {
                self.defer_streaming_install(
                    deferred.generation,
                    deferred.settings_revision,
                    deferred.autoplay,
                    deferred.cached_loudness,
                    deferred.session,
                );
                return;
            }
            if self
                .shared_state
                .loading
                .load_generation
                .load(Ordering::Acquire)
                != deferred.generation
            {
                self.retire_streaming_session(deferred.session);
                return;
            }
            self.install_streaming_session(
                deferred.generation,
                deferred.settings_revision,
                deferred.autoplay,
                deferred.cached_loudness,
                deferred.session,
            );
        }
    }

    fn retire_streaming_session(&mut self, session: PersistentStreamingSession) {
        let PersistentStreamingSession { producer, .. } = session;
        let handle = self
            .streaming_reaper
            .handle()
            .expect("streaming reaper handle remains available");
        if let Err(producer) = producer.retire(&handle) {
            self.pending_streaming_retire.push(producer);
        }
    }

    fn retry_streaming_retire(&mut self) {
        let Some(handle) = self.streaming_reaper.handle() else {
            return;
        };
        let index = 0;
        while index < self.pending_streaming_retire.len() {
            let producer = self.pending_streaming_retire.swap_remove(index);
            if let Err(producer) = producer.retire(&handle) {
                self.pending_streaming_retire.push(producer);
                break;
            }
        }
    }

    fn start_playback(&mut self) -> ThreadControl {
        self.output_watchdog.started(Instant::now());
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
                &self.spectrum_tx,
                self.shared_state.resample_quality(),
                self.phase_response,
                output_request,
            ) {
                WasapiPlaybackOutcome::Started(player) => {
                    self.exclusive_player = Some(player);
                    return ThreadControl::Continue;
                }
                WasapiPlaybackOutcome::Failed => return ThreadControl::Continue,
                WasapiPlaybackOutcome::Fallback => {}
            }
        }

        self.shared_state.mark_output_prepare_started();
        let output_plan = match prepare_playback_output(
            &self.shared_state,
            output_request,
            &mut self.output_negotiation,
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
                return ThreadControl::Continue;
            }
        };

        let stream_context = OutputStreamContext {
            shared_state: &self.shared_state,
            dsp_ctx: &self.dsp_ctx,
            loudness_state: &self.loudness_state,
            spectrum_tx: &self.spectrum_tx,
        };
        let actual_output = super::settings_runtime::OutputSettingsRequest {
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

        match requested {
            Ok(()) => {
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
                log::info!(
                    "Stream play requested at {} Hz, {}-bit quantization",
                    output_plan.actual_sample_rate,
                    detected_bits
                );
            }
            Err(e) => {
                log::error!(
                    "Failed to start stream: {}. Trying device default config...",
                    e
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

                match fallback {
                    Ok(()) => {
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

                        log::info!(
                            "Stream play requested with device default config, {}-bit quantization",
                            detected_bits
                        );
                    }
                    Err(e2) => {
                        self.shared_state.settings_runtime.acknowledge_output(
                            output_request,
                            Err(format!("Output start failed: {e2}")),
                        );
                        log::error!("Failed to start stream even with device default: {}", e2);
                        self.shared_state.mark_stream_build_finished();
                        self.shared_state.state.store(PlayerState::Stopped);
                    }
                }
            }
        }

        ThreadControl::Continue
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

    fn maintain_output_health(&mut self) {
        refresh_cpal_output(&mut self.stream, &self.shared_state);
        #[cfg(windows)]
        self.reap_finished_exclusive_output();
        let shared = &self.shared_state;
        let active = shared.state.load() == PlayerState::Playing
            && !shared.loading.is_loading.load(Ordering::Acquire);
        let heartbeat = shared
            .realtime_metrics
            .output_callback_activity_count
            .load(Ordering::Acquire);
        if !self
            .output_watchdog
            .stalled(active, heartbeat, Instant::now())
        {
            return;
        }
        if self.output_watchdog.retries() > 3 {
            publish_output_stalled(shared);
        } else {
            log::warn!(
                "Audio output stalled; rebuilding endpoint (attempt {})",
                self.output_watchdog.retries()
            );
            if let Some(stream) = self.stream.take() {
                pause_output_before_drop(&stream, "rebuilding a stalled endpoint");
                drop(stream);
            }
            #[cfg(windows)]
            drop(self.exclusive_player.take());
            self.shared_state.clear_active_output_stream();
            self.start_playback();
        }
    }

    fn maintain_parked_streams(&mut self) {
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
        .fetch_or(super::state::EVENT_LOAD_ERROR, Ordering::Release);
    shared.state.store(PlayerState::Stopped);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PendingAbandonDisposition {
    WaitForSession,
    ClearStaleRequest,
    RetireStaleSession,
    RetireSession,
}

fn pending_abandon_disposition(
    identity: super::streaming::rt_view::PendingPreloadIdentity,
    requested_generation: u64,
    current_load_generation: u64,
) -> PendingAbandonDisposition {
    if identity.preload_generation > requested_generation {
        PendingAbandonDisposition::ClearStaleRequest
    } else if identity.load_generation != current_load_generation {
        PendingAbandonDisposition::RetireStaleSession
    } else if identity.preload_generation < requested_generation {
        PendingAbandonDisposition::WaitForSession
    } else {
        PendingAbandonDisposition::RetireSession
    }
}

pub(crate) fn apply_streaming_session_state(
    shared_state: &SharedState,
    session: &PersistentStreamingSession,
    ready_generation: &mut u64,
    autoplay_pending: &mut bool,
) -> bool {
    let generation = session.producer.generation();
    let producer = session.rt.producer();
    if producer.decode_state == super::streaming::rt_view::StreamingDecodeState::Failed {
        shared_state
            .loading
            .is_loading
            .store(false, Ordering::Release);
        shared_state.state.store(PlayerState::Stopped);
        *autoplay_pending = false;
        if shared_state.loading.load_error.read().is_none() {
            *shared_state.loading.load_error.write() =
                Some("Audio decoding failed; see the application log".into());
            shared_state
                .events
                .event_flags
                .fetch_or(super::state::EVENT_LOAD_ERROR, Ordering::Release);
        }
        return false;
    }
    let ready = matches!(
        producer.decode_state,
        super::streaming::rt_view::StreamingDecodeState::Ready
            | super::streaming::rt_view::StreamingDecodeState::EndOfStream
    );
    let finished =
        producer.decode_state == super::streaming::rt_view::StreamingDecodeState::EndOfStream;
    let was_finished = shared_state
        .streaming
        .streaming_decode_finished
        .load(Ordering::Acquire);
    shared_state
        .streaming
        .streaming_decode_finished
        .store(finished, Ordering::Release);
    if finished && !was_finished {
        // The producer consumed the source to EOF for this generation: stamp the
        // end of streaming decode.
        shared_state.mark_streaming_finished();
    }
    if !ready || *ready_generation == generation {
        return false;
    }
    *ready_generation = generation;
    // The streaming session has produced enough retained PCM to be usable for
    // this generation: this is the `streaming_ready` endpoint of both the
    // request-returned and seek-returned ready deltas.
    shared_state.mark_streaming_ready();
    shared_state.mark_load_complete_applied();
    shared_state
        .loading
        .load_progress
        .store(100, Ordering::Relaxed);
    // The ready notification is dispatched to the application via the event
    // flags immediately below.
    shared_state.mark_streaming_ready_sent();
    shared_state.events.event_flags.fetch_or(
        super::state::EVENT_LOAD_COMPLETE | super::state::EVENT_TRACK_CHANGED,
        Ordering::Release,
    );
    shared_state
        .loading
        .is_loading
        .store(false, Ordering::Release);
    std::mem::take(autoplay_pending)
}

pub(crate) fn apply_ab_retention_command(
    session: &PersistentStreamingSession,
    command: super::ab_loop::AbLoopRegionCommand,
) {
    let _commit = session.producer.lock_seek_publication();
    session.rt.set_retention_floor(command.floor);
    // Refill once at A even if the old slot looks resident: the producer
    // could have read the previous reclaim floor just before admission.
    if let Some(parts) = command.replacement {
        session.producer.replace_window_on_seek(parts);
    }
    // Disable also supersedes an in-flight preparation, including a region
    // small enough to have used the ordinary window without resizing.
    let identity = session.rt.identity();
    session
        .rt
        .publish_identity(super::streaming::rt_view::WindowIdentitySnapshot {
            active: false,
            ..identity
        });
    session.rt.record_source_seek_request();
    session.producer.request_source_seek(command.target);
}

pub(crate) fn request_resident_window_seek(
    shared_state: &SharedState,
    session: &PersistentStreamingSession,
    time_secs: f64,
) -> Option<u64> {
    let _commit = session.producer.lock_seek_publication();
    let identity = session.rt.identity();
    if !identity.active || identity.generation != session.producer.generation() {
        return None;
    }
    let target_frame = (time_secs.max(0.0) * f64::from(session.output_sample_rate)) as u64;
    let producer = session.rt.producer();
    if target_frame < producer.retained_start_frame || target_frame >= producer.produced_end_frame {
        return None;
    }
    let current_frame = shared_state
        .playback_clock
        .callback
        .position_frames
        .load(Ordering::Acquire);
    let kind = if target_frame < current_frame {
        super::streaming::rt_view::WindowSeekKind::Backward
    } else {
        super::streaming::rt_view::WindowSeekKind::Forward
    };
    Some(
        session
            .rt
            .request_seek(target_frame, identity.generation, identity.epoch, kind),
    )
}

pub(crate) fn request_persistent_source_seek(
    session: &PersistentStreamingSession,
    time_secs: f64,
) -> u64 {
    log::debug!("windowed src-seek: persistent path time={time_secs}");
    // Deactivation and the command are one commit: the worker either activated
    // its applied seek before this, or finds this command and does not.
    let _commit = session.producer.lock_seek_publication();
    let identity = session.rt.identity();
    let target_frame = (time_secs.max(0.0) * f64::from(session.output_sample_rate)) as u64;
    session
        .rt
        .publish_identity(super::streaming::rt_view::WindowIdentitySnapshot {
            active: false,
            ..identity
        });
    session.rt.record_source_seek_request();
    session.producer.request_source_seek(target_frame)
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

    let mut runtime = AudioThreadRuntime {
        workers,
        cmd_rx,
        stream: None,
        #[cfg(windows)]
        exclusive_player: None,
        output_watchdog: OutputWatchdog::new(),
        output_negotiation: super::output_stream::OutputNegotiationCache::default(),
        parked_streams: Vec::new(),
        shared_state,
        pending_streaming_session: None,
        deferred_streaming_install: None,
        deferred_pending_streaming_install: None,
        retry_active_streaming_clear: false,
        retry_pending_streaming_clear: None,
        dsp_ctx: Arc::new(dsp_ctx),
        loudness_state,
        spectrum_tx,
        phase_response,
        target_lufs,
        replaygain_reference_lufs,
        streaming_session: None,
        streaming_reaper,
        pending_streaming_retire: Vec::new(),
        streaming_autoplay_pending: false,
        streaming_ready_generation: 0,
        streaming_settings_revision: 0,
        eq_transition_pending: false,
    };
    runtime.run();
}

fn publish_manual_promote_receipt_for_state(shared: &SharedState) {
    let (generation, phase) = shared.preload_claim_snapshot();
    let promote_generation = shared
        .preload
        .streaming_promote_generation
        .load(Ordering::Acquire);
    let outcome = if matches!(
        phase,
        crate::player::PreloadClaimPhase::InstalledManual
            | crate::player::PreloadClaimPhase::InstalledNatural
    ) {
        OUTCOME_ACTIVATED
    } else if phase == crate::player::PreloadClaimPhase::Cancelled
        && promote_generation == generation
        && shared
            .preload
            .streaming_promote_outcome
            .load(Ordering::Acquire)
            == OUTCOME_ABANDONED
    {
        OUTCOME_ABANDONED
    } else {
        return;
    };
    shared
        .preload
        .streaming_promote_outcome
        .store(outcome, Ordering::Release);
    if *shared.preload.manual_promote_receipt.borrow() != (generation, outcome) {
        shared
            .preload
            .manual_promote_receipt
            .send_replace((generation, outcome));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activated_receipt_waits_for_owner_install() {
        let shared = SharedState::new();
        shared.state.store(PlayerState::Playing);
        let token = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        let receipt = shared.preload.manual_promote_receipt.subscribe();
        assert!(shared.arm_manual_promote(token));
        assert_eq!(shared.claim_preload_for_activation(token), Some(true));
        shared
            .preload
            .gapless_swap_pending
            .store(true, Ordering::Release);
        assert!(shared.mark_preload_swapped(token, true));

        publish_manual_promote_receipt_for_state(&shared);
        assert_eq!(*receipt.borrow(), (0, super::super::state::OUTCOME_IDLE));

        assert_eq!(shared.mark_preload_installed(token), Some(true));
        publish_manual_promote_receipt_for_state(&shared);
        assert_eq!(*receipt.borrow(), (token, OUTCOME_ACTIVATED));
    }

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

    #[test]
    fn future_abandon_token_waits_for_its_session_instead_of_being_lost() {
        let identity = super::super::streaming::rt_view::PendingPreloadIdentity {
            load_generation: 4,
            preload_generation: 8,
            queue_entry_id: Some(17),
        };
        assert_eq!(
            pending_abandon_disposition(identity, 9, 4),
            PendingAbandonDisposition::WaitForSession
        );
        assert_eq!(
            pending_abandon_disposition(identity, 7, 4),
            PendingAbandonDisposition::ClearStaleRequest
        );
        assert_eq!(
            pending_abandon_disposition(identity, 8, 4),
            PendingAbandonDisposition::RetireSession
        );
        assert_eq!(
            pending_abandon_disposition(identity, 8, 5),
            PendingAbandonDisposition::RetireStaleSession
        );
    }
}
