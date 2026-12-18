//! Owns streaming sessions, publication retries, and producer retirement.
//!
//! The callback sees only RT views. Owning sessions stay here until their
//! publication has been replaced or cleared; producer joins go to the reaper.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::player::state::{AudioCommand, CachedLoudness, PlayerState, SharedState};
use crate::player::streaming::producer::ProducerReaper;
use crate::player::streaming::session::PersistentStreamingSession;
use crate::processor::AtomicLoudnessState;

#[expect(
    clippy::large_enum_variant,
    reason = "Forwarding an existing command on the audio thread must not allocate"
)]
pub(super) enum SessionCommand {
    Handled,
    SeekOutput(u64),
    Unhandled(AudioCommand),
}

struct ActiveSessionInstall {
    generation: u64,
    settings_revision: u64,
    autoplay: bool,
    start_position: f64,
    cached_loudness: Option<CachedLoudness>,
    session: PersistentStreamingSession,
}

struct PendingSessionInstall {
    generation: u64,
    preload_generation: u64,
    metadata: crate::decoder::TrackMetadata,
    cached_loudness: Option<CachedLoudness>,
    session: PersistentStreamingSession,
}

pub(super) struct StreamingSessions {
    shared_state: Arc<SharedState>,
    loudness_state: Arc<AtomicLoudnessState>,
    replaygain_reference_lufs: f64,
    active: Option<PersistentStreamingSession>,
    pending: Option<PersistentStreamingSession>,
    deferred_active: Option<ActiveSessionInstall>,
    deferred_pending: Option<PendingSessionInstall>,
    retry_active_clear: bool,
    retry_pending_clear: Option<bool>,
    reaper: ProducerReaper,
    autoplay_pending: bool,
    ready_generation: u64,
    settings_revision: u64,
    applied_loudness_revision: u64,
}

impl StreamingSessions {
    pub(super) fn new(
        shared_state: Arc<SharedState>,
        loudness_state: Arc<AtomicLoudnessState>,
        replaygain_reference_lufs: f64,
        reaper: ProducerReaper,
    ) -> Self {
        Self {
            shared_state,
            loudness_state,
            replaygain_reference_lufs,
            active: None,
            pending: None,
            deferred_active: None,
            deferred_pending: None,
            retry_active_clear: false,
            retry_pending_clear: None,
            reaper,
            autoplay_pending: false,
            ready_generation: 0,
            settings_revision: 0,
            applied_loudness_revision: 0,
        }
    }

    pub(super) fn needs_polling(&self) -> bool {
        let active_loudness_pending = self.active.as_ref().is_some_and(|session| {
            let revision = session.rt.measured_loudness_revision();
            revision != self.applied_loudness_revision
                || (self.applied_loudness_revision == 0
                    && matches!(
                        session.rt.producer().decode_state,
                        crate::player::streaming::rt_view::StreamingDecodeState::Loading
                            | crate::player::streaming::rt_view::StreamingDecodeState::Ready
                    ))
        });
        self.deferred_active.is_some()
            || self.deferred_pending.is_some()
            || self.has_pending_clear()
            || active_loudness_pending
            || (self.active.is_some()
                && (self.shared_state.state.load() == PlayerState::Playing
                    || self.shared_state.loading.is_loading.load(Ordering::Acquire)
                    || self.autoplay_pending))
    }

    pub(super) fn reconcile_callback(&mut self, target_lufs: f64) {
        self.sync_pending_swap(target_lufs);
        self.shared_state.publish_gapless_owner_receipt();
        self.drain_abandoned_pending_streaming(target_lufs);
    }

    pub(super) fn handle_command(
        &mut self,
        command: AudioCommand,
        target_lufs: f64,
    ) -> SessionCommand {
        match command {
            AudioCommand::InstallWindowedSession {
                generation,
                settings_revision,
                autoplay,
                start_position,
                cached_loudness,
                session,
            } => {
                // A fresh active session supersedes any gapless preload target.
                self.discard_deferred_streaming_install();
                self.discard_deferred_pending_install();
                let install = ActiveSessionInstall {
                    generation,
                    settings_revision,
                    autoplay,
                    start_position,
                    cached_loudness,
                    session: *session,
                };
                if self.clear_pending_streaming(true, target_lufs) {
                    self.install_streaming_session(install, target_lufs);
                } else {
                    self.defer_streaming_install(install);
                }
                SessionCommand::Handled
            }
            AudioCommand::InstallPendingWindowedSession {
                generation,
                preload_generation,
                metadata,
                cached_loudness,
                session,
            } => {
                self.discard_deferred_pending_install();
                self.install_pending_streaming_session(
                    PendingSessionInstall {
                        generation,
                        preload_generation,
                        metadata,
                        cached_loudness,
                        session: *session,
                    },
                    target_lufs,
                );
                self.drain_abandoned_pending_streaming(target_lufs);
                SessionCommand::Handled
            }
            AudioCommand::CancelPendingWindowedSession => {
                self.discard_deferred_pending_install();
                self.clear_pending_streaming(true, target_lufs);
                SessionCommand::Handled
            }
            AudioCommand::SetAbLoopRegion(command) => {
                self.sync_pending_swap(target_lufs);
                let shared = Arc::clone(&self.shared_state);
                if let Some(_publication) = shared.lock_load_publication(command.load_generation)
                    && let Some(session) = self.active.as_ref()
                {
                    let active = shared.streaming.windowed_session_rt.load_full();
                    if Arc::ptr_eq(&session.rt, &command.rt)
                        && active
                            .as_ref()
                            .is_some_and(|rt| Arc::ptr_eq(rt, &command.rt))
                    {
                        apply_ab_retention_command(session, *command);
                    }
                }
                SessionCommand::Handled
            }
            AudioCommand::Seek(time) => {
                log::info!(
                    "windowed src-seek: Seek cmd time={time} windowed_session={}",
                    self.active.is_some()
                );
                let Some(session) = self.active.as_ref() else {
                    return SessionCommand::Unhandled(AudioCommand::Seek(time));
                };
                // The callback's ready/position receipts belong to this session's generation.
                self.shared_state
                    .mark_seek_generation_applied(session.producer.generation());
                if request_resident_window_seek(&self.shared_state, session, time).is_none() {
                    request_persistent_source_seek(session, time);
                }
                SessionCommand::SeekOutput(
                    (time.max(0.0) * f64::from(session.output_sample_rate)) as u64,
                )
            }
            command => SessionCommand::Unhandled(command),
        }
    }

    pub(super) fn retire_for_new_load(&mut self, target_lufs: f64) {
        // Stop keeps the loaded track seekable; StopForLoad must retire it even
        // when the replacement uses a full buffer and never installs a session.
        self.clear_streaming_sessions(true, target_lufs);
    }

    pub(super) fn shutdown_after_output_stopped(&mut self, target_lufs: f64) {
        self.clear_streaming_sessions(false, target_lufs);
        while self.has_pending_clear() {
            self.shared_state
                .drain_retired_audio_resources_after_quiescence();
            self.retry_publications(target_lufs);
        }
        self.shared_state.publish_gapless_owner_receipt();
    }

    fn has_pending_clear(&self) -> bool {
        self.retry_active_clear || self.retry_pending_clear.is_some()
    }

    fn install_streaming_session(&mut self, install: ActiveSessionInstall, target_lufs: f64) {
        let ActiveSessionInstall {
            generation,
            settings_revision,
            autoplay,
            start_position,
            cached_loudness,
            session,
        } = install;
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
            shared.before_publish(crate::player::state::PublishPoint::StreamingInstall);
            previous = self
                .active
                .replace(incoming.take().expect("incoming session"));
            let active = self.active.as_ref().expect("session was just installed");
            self.shared_state
                .sample_rate
                .store(u64::from(active.output_sample_rate), Ordering::Release);
            self.shared_state
                .channels
                .store(active.channels as u64, Ordering::Release);
            self.shared_state
                .total_frames
                .store(active.total_frames, Ordering::Release);
            let frame = (start_position * f64::from(active.output_sample_rate)) as u64;
            if frame > 0 && frame < active.total_frames {
                request_persistent_source_seek(active, start_position);
                shared.request_seek_to_frame(frame);
            }
            {
                let mut identity = self.shared_state.identity.write();
                identity.metadata = active.metadata.clone();
                identity.cached_loudness = cached_loudness.clone();
            }
            let live_loudness = active.rt.measured_loudness();
            self.applied_loudness_revision = live_loudness.map_or(0, |measured| measured.revision);
            crate::player::track_loudness::apply_loaded_track_loudness(
                &self.shared_state,
                &self.loudness_state,
                crate::player::track_loudness::LoadedTrackLoudness {
                    metadata: &active.metadata,
                    cached_loudness: cached_loudness.as_ref(),
                    live_loudness,
                    sample_rate: active.output_sample_rate,
                    target_lufs,
                    replaygain_reference_lufs: self.replaygain_reference_lufs,
                },
            );
            self.autoplay_pending = autoplay;
            self.ready_generation = 0;
            self.settings_revision = settings_revision;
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
            self.defer_streaming_install(ActiveSessionInstall {
                generation,
                settings_revision,
                autoplay,
                start_position,
                cached_loudness,
                session: incoming.take().expect("unpublished session remains owned"),
            });
            return;
        }
        self.retry_active_clear = false;
        if let Some(previous) = previous {
            self.retire_streaming_session(previous);
        }
    }

    fn install_pending_streaming_session(
        &mut self,
        install: PendingSessionInstall,
        target_lufs: f64,
    ) {
        let PendingSessionInstall {
            generation,
            preload_generation,
            metadata,
            cached_loudness,
            session,
        } = install;
        let shared = Arc::clone(&self.shared_state);
        let mut incoming = Some(session);
        let mut incoming_metadata = Some(metadata);
        let mut incoming_cached_loudness = Some(cached_loudness);
        let Some(_publication) = shared.lock_preload_owner_install(preload_generation) else {
            self.retire_streaming_session(incoming.take().expect("pending session"));
            return;
        };
        if shared.loading.load_generation.load(Ordering::Acquire) != generation {
            log::debug!(
                "windowed gapless: pending install stale (gen {} vs load {}), retiring",
                generation,
                shared.loading.load_generation.load(Ordering::Acquire)
            );
            self.retire_streaming_session(incoming.take().expect("pending session"));
            return;
        }

        let pending_rt = Arc::clone(&incoming.as_ref().expect("pending session").rt);
        let mut previous = None;
        let published =
            shared.publish_pending_windowed_session_rt_with(Some(Arc::clone(&pending_rt)), || {
                pending_rt.publish_pending_preload_identity(
                    crate::player::streaming::rt_view::PendingPreloadIdentity {
                        load_generation: generation,
                        preload_generation,
                        queue_entry_id: shared.pending_queue_entry_id(),
                    },
                );
                previous = self
                    .pending
                    .replace(incoming.take().expect("pending session"));
                *shared.pending_metadata.write() = incoming_metadata.take();
                *shared.pending_cached_loudness.write() = incoming_cached_loudness.take().flatten();
                let pending = self
                    .pending
                    .as_ref()
                    .expect("pending session was just installed");
                shared.set_pending_streaming_format(pending.total_frames, pending.channels as u64);
            });
        if !published {
            self.defer_pending_streaming_install(PendingSessionInstall {
                generation,
                preload_generation,
                metadata: incoming_metadata
                    .take()
                    .expect("unpublished metadata remains owned"),
                cached_loudness: incoming_cached_loudness
                    .take()
                    .expect("unpublished cached loudness remains owned"),
                session: incoming.take().expect("unpublished session remains owned"),
            });
            return;
        }
        if !shared.publish_pending_preload_owner(preload_generation) {
            log::error!(
                "windowed gapless: owner install could not publish preload token {}",
                preload_generation
            );
            self.clear_pending_streaming(false, target_lufs);
            return;
        }
        self.retry_pending_clear = None;
        if let Some(previous) = previous {
            self.retire_streaming_session(previous);
        }
        log::debug!(
            "windowed gapless: pending session installed (gen {})",
            generation
        );
    }

    fn clear_pending_streaming(&mut self, retire_if_unswapped: bool, target_lufs: f64) -> bool {
        if self.shared_state.pending_streaming_swap_requested() {
            self.sync_pending_swap(target_lufs);
            if self.pending.is_none() {
                self.retry_pending_clear = None;
                return true;
            }
        }

        let shared = Arc::clone(&self.shared_state);
        if shared.preload.windowed_pending_rt.load().is_none() {
            if retire_if_unswapped && self.pending.is_some() {
                self.sync_pending_swap(target_lufs);
                if self.pending.is_some() {
                    self.retry_pending_clear = Some(true);
                    return false;
                }
            } else if let Some(session) = self.pending.take() {
                self.retire_streaming_session(session);
            }
            self.retry_pending_clear = None;
            return true;
        }

        let mut removed_session = None;
        let cleared = shared.publish_pending_windowed_session_rt_with(None, || {
            removed_session = self.pending.take();
        });
        if !cleared {
            self.retry_pending_clear = Some(retire_if_unswapped);
            return false;
        }
        self.retry_pending_clear = None;
        if let Some(session) = removed_session {
            self.retire_streaming_session(session);
        }
        true
    }

    /// Consume the callback's end-of-queue abandon signal and retire any
    /// staged windowed preload session (ledger hygiene: no dead pending window).
    fn drain_abandoned_pending_streaming(&mut self, target_lufs: f64) {
        let generation = self.shared_state.pending_preload_abandon_generation();
        if generation == 0 {
            return;
        }
        let Some((identity, failed)) = self.pending.as_ref().and_then(|session| {
            session.rt.pending_preload_identity().map(|identity| {
                (
                    identity,
                    session.rt.producer().decode_state
                        == crate::player::streaming::rt_view::StreamingDecodeState::Failed,
                )
            })
        }) else {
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
                if let Some(session) = self.pending.take() {
                    self.retire_streaming_session(session);
                }
                shared.clear_pending_preload_abandon(generation);
                return;
            }
            PendingAbandonDisposition::ClearStaleRequest => {
                shared.clear_pending_preload_abandon(generation);
                return;
            }
            PendingAbandonDisposition::RetireSession => {}
        }
        if identity.queue_entry_id != shared.pending_queue_entry_id() {
            shared.clear_pending_preload_abandon(generation);
            return;
        }
        let Some(_publication) = shared.lock_preload_publication(generation) else {
            shared.clear_pending_preload_abandon(generation);
            return;
        };
        if !shared.withdraw_staged_preload() {
            self.sync_pending_swap(target_lufs);
            shared.clear_pending_preload_abandon(generation);
            return;
        }
        if failed {
            shared.report_preload_failure_locked(
                identity.load_generation,
                identity.preload_generation,
                identity.queue_entry_id,
            );
        }
        self.clear_pending_streaming(false, target_lufs);
        shared.clear_pending_preload_abandon(generation);
    }

    /// Adopt the callback's active RT before seeking, maintaining, or retiring
    /// the owning session. The displaced producer is always retired off-RT.
    fn sync_pending_swap(&mut self, target_lufs: f64) {
        if !self.shared_state.take_pending_streaming_swap_request() {
            return;
        }
        let Some(pending) = self.pending.take() else {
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
        if let Some(previous) = self.active.replace(pending) {
            self.retire_streaming_session(previous);
        }
        // The promoted window is now the live one: charge its bytes under the
        // active owner so ledger balances mirror what is playing.
        if let Some(session) = self.active.as_ref() {
            session
                .reown_window(crate::player::streaming::memory::DecodedMemoryOwner::ActiveWindow);
            let pending_metadata = self
                .shared_state
                .pending_metadata
                .read()
                .clone()
                .unwrap_or_else(|| session.metadata.clone());
            let pending_cached_loudness = self.shared_state.pending_cached_loudness.read().clone();
            let live_loudness = session.rt.measured_loudness();
            self.applied_loudness_revision = live_loudness.map_or(0, |measured| measured.revision);
            crate::player::track_loudness::apply_loaded_track_loudness(
                &self.shared_state,
                &self.loudness_state,
                crate::player::track_loudness::LoadedTrackLoudness {
                    metadata: &pending_metadata,
                    cached_loudness: pending_cached_loudness.as_ref(),
                    live_loudness,
                    sample_rate: session.output_sample_rate,
                    target_lufs,
                    replaygain_reference_lufs: self.replaygain_reference_lufs,
                },
            );
            if let Some(identity) = session.rt.pending_preload_identity() {
                let _ = self
                    .shared_state
                    .mark_preload_installed(identity.preload_generation);
            }
        }
    }

    pub(super) fn maintain(
        &mut self,
        target_lufs: f64,
        dispatch_paused_seek: impl FnOnce(u64),
    ) -> bool {
        #[cfg(not(windows))]
        let _ = dispatch_paused_seek;
        let Some(session) = self.active.as_ref() else {
            return false;
        };
        let generation = session.producer.generation();
        let Some(_commit) = self.shared_state.lock_load_publication(generation) else {
            return false;
        };
        #[cfg(windows)]
        if self.shared_state.state.load() == PlayerState::Paused
            && session.rt.identity().active
            && let Some(request) = session.rt.seek_request()
            && session
                .rt
                .applied_seek()
                .is_none_or(|applied| applied.serial != request.serial)
        {
            // Keep dispatch inside the load publication guard: a new
            // load must not invalidate this session between the check
            // and the paused output's cursor application.
            dispatch_paused_seek(request.target_frame);
        }
        let failed = session.rt.producer().decode_state
            == crate::player::streaming::rt_view::StreamingDecodeState::Failed;
        let start_playback = apply_streaming_session_state(
            &self.shared_state,
            session,
            &mut self.ready_generation,
            &mut self.autoplay_pending,
        );
        if failed {
            drop(_commit);
            self.shared_state
                .streaming
                .windowed_streaming_enabled
                .store(false, Ordering::Release);
            if !self.clear_active_streaming_session() {
                self.retry_active_clear = true;
            }
            return false;
        }
        if self.ready_generation == generation {
            self.shared_state
                .settings_runtime
                .next_track_applied
                .fetch_max(self.settings_revision, Ordering::AcqRel);
        }
        if session.rt.measured_loudness_revision() != self.applied_loudness_revision
            && let Some(live_loudness) = session.rt.measured_loudness()
            && live_loudness.revision != self.applied_loudness_revision
        {
            self.applied_loudness_revision = live_loudness.revision;
            let (metadata, cached_loudness) =
                crate::player::track_loudness::current_track_loudness_inputs(
                    &self.shared_state,
                    Some(&session.metadata),
                );
            crate::player::track_loudness::apply_loaded_track_loudness(
                &self.shared_state,
                &self.loudness_state,
                crate::player::track_loudness::LoadedTrackLoudness {
                    metadata: &metadata,
                    cached_loudness: cached_loudness.as_ref(),
                    live_loudness: Some(live_loudness),
                    sample_rate: session.output_sample_rate,
                    target_lufs,
                    replaygain_reference_lufs: self.replaygain_reference_lufs,
                },
            );
        }
        start_playback
    }

    fn clear_active_streaming_session(&mut self) -> bool {
        let mut previous = None;
        let shared = Arc::clone(&self.shared_state);
        let cleared = shared.publish_windowed_session_rt_with(None, || {
            previous = self.active.take();
        });
        if !cleared {
            return false;
        }
        self.retry_active_clear = false;
        self.applied_loudness_revision = 0;
        if let Some(session) = previous {
            self.retire_streaming_session(session);
        }
        true
    }

    fn clear_streaming_sessions(&mut self, retire_pending_if_unswapped: bool, target_lufs: f64) {
        self.sync_pending_swap(target_lufs);
        self.drain_abandoned_pending_streaming(target_lufs);
        self.discard_deferred_streaming_install();
        self.discard_deferred_pending_install();
        self.shared_state
            .streaming
            .windowed_streaming_enabled
            .store(false, Ordering::Release);
        self.shared_state.disarm_manual_promote();
        if !self.clear_active_streaming_session() {
            self.retry_active_clear = true;
        }
        if !self.clear_pending_streaming(retire_pending_if_unswapped, target_lufs) {
            self.retry_pending_clear = Some(retire_pending_if_unswapped);
        }
        self.autoplay_pending = false;
        self.ready_generation = 0;
        self.applied_loudness_revision = 0;
    }

    fn defer_streaming_install(&mut self, install: ActiveSessionInstall) {
        if let Some(previous) = self.deferred_active.replace(install) {
            self.retire_streaming_session(previous.session);
        }
    }

    fn defer_pending_streaming_install(&mut self, install: PendingSessionInstall) {
        if let Some(previous) = self.deferred_pending.replace(install) {
            self.retire_streaming_session(previous.session);
        }
    }

    fn discard_deferred_streaming_install(&mut self) {
        if let Some(deferred) = self.deferred_active.take() {
            self.retire_streaming_session(deferred.session);
        }
    }

    fn discard_deferred_pending_install(&mut self) {
        if let Some(deferred) = self.deferred_pending.take() {
            self.retire_streaming_session(deferred.session);
        }
    }
    /// Retry owner-slot admissions after the bounded retirement drain. A
    /// failed admission returns to the command loop without waiting or retaining
    /// a publication lock.
    pub(super) fn retry_publications(&mut self, target_lufs: f64) {
        self.sync_pending_swap(target_lufs);
        self.drain_abandoned_pending_streaming(target_lufs);

        if let Some(retire_if_unswapped) = self.retry_pending_clear {
            let _ = self.clear_pending_streaming(retire_if_unswapped, target_lufs);
        }
        if self.retry_active_clear {
            let _ = self.clear_active_streaming_session();
        }

        if let Some(deferred) = self.deferred_pending.take() {
            self.install_pending_streaming_session(deferred, target_lufs);
        }

        if let Some(deferred) = self.deferred_active.take() {
            if self.retry_pending_clear.is_some() {
                self.defer_streaming_install(deferred);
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
            self.install_streaming_session(deferred, target_lufs);
        }
    }

    fn retire_streaming_session(&mut self, session: PersistentStreamingSession) {
        let PersistentStreamingSession { producer, .. } = session;
        let handle = self
            .reaper
            .handle()
            .expect("streaming reaper handle remains available");
        // Each producer holds admission through its join. The reaper channel
        // has room for every admitted producer, even if none have exited.
        if let Err(producer) = producer.retire(&handle) {
            log::error!("Streaming producer reaper unexpectedly stopped accepting work");
            drop(producer);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PendingAbandonDisposition {
    WaitForSession,
    ClearStaleRequest,
    RetireStaleSession,
    RetireSession,
}

fn pending_abandon_disposition(
    identity: crate::player::streaming::rt_view::PendingPreloadIdentity,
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
    if producer.decode_state == crate::player::streaming::rt_view::StreamingDecodeState::Failed {
        shared_state
            .loading
            .is_loading
            .store(false, Ordering::Release);
        let was_active = shared_state.state.load() != PlayerState::Stopped;
        shared_state.state.store(PlayerState::Stopped);
        *autoplay_pending = false;
        let mut flags = 0;
        if was_active {
            flags |= crate::player::state::EVENT_PLAYBACK_STOPPED;
        }
        if shared_state.loading.load_error.read().is_none() {
            *shared_state.loading.load_error.write() =
                Some("Audio decoding failed; see the application log".into());
            flags |= crate::player::state::EVENT_LOAD_ERROR;
        }
        if flags != 0 {
            shared_state
                .events
                .event_flags
                .fetch_or(flags, Ordering::Release);
        }
        return false;
    }
    let ready = session.rt.identity().active
        && matches!(
            producer.decode_state,
            crate::player::streaming::rt_view::StreamingDecodeState::Ready
                | crate::player::streaming::rt_view::StreamingDecodeState::EndOfStream
        );
    let finished = producer.decode_state
        == crate::player::streaming::rt_view::StreamingDecodeState::EndOfStream;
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
        crate::player::state::EVENT_LOAD_COMPLETE | crate::player::state::EVENT_TRACK_CHANGED,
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
    command: crate::player::ab_loop::AbLoopRegionCommand,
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
        .publish_identity(crate::player::streaming::rt_view::WindowIdentitySnapshot {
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
        crate::player::streaming::rt_view::WindowSeekKind::Backward
    } else {
        crate::player::streaming::rt_view::WindowSeekKind::Forward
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
        .publish_identity(crate::player::streaming::rt_view::WindowIdentitySnapshot {
            active: false,
            ..identity
        });
    session.rt.record_source_seek_request();
    session.producer.request_source_seek(target_frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activated_receipt_waits_for_owner_install() {
        let shared = SharedState::new();
        shared.state.store(PlayerState::Playing);
        let token = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        let receipt = shared.subscribe_gapless_owner_receipt();
        assert!(shared.arm_manual_promote(token));
        assert!(shared.publish_pending_preload_owner(token));

        assert_eq!(shared.claim_preload_for_activation(token), Some(true));
        assert!(shared.mark_preload_swapped(token, true));

        assert_eq!(*receipt.borrow(), (0, crate::player::state::OUTCOME_IDLE));

        assert_eq!(shared.mark_preload_installed(token), Some(true));
        shared.publish_gapless_owner_receipt();
        assert_eq!(
            *receipt.borrow(),
            (token, crate::player::state::OUTCOME_ACTIVATED)
        );
    }

    #[test]
    fn future_abandon_token_waits_for_its_session_instead_of_being_lost() {
        let identity = crate::player::streaming::rt_view::PendingPreloadIdentity {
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
