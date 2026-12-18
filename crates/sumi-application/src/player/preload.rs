//! Player-owned gapless preload setup, cancellation, and promotion readiness.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{AudioCommand, AudioPlayer, GaplessManager};
use crate::player::state::{PlayerState, SharedState};

impl AudioPlayer {
    pub(crate) fn queue_next_with_source_access(
        &self,
        path: &str,
        source_access: &super::MediaSourceAccess,
        pending_queue_entry_id: Option<i64>,
    ) -> Result<(), String> {
        self.queue_next_with_source_identity_and_range(
            path,
            path,
            source_access,
            None,
            pending_queue_entry_id,
        )
    }

    pub(crate) fn queue_next_with_source_identity_and_range(
        &self,
        path: &str,
        identity_path: &str,
        source_access: &super::MediaSourceAccess,
        frame_range_ticks: Option<(u64, Option<u64>)>,
        pending_queue_entry_id: Option<i64>,
    ) -> Result<(), String> {
        if !self.can_preload_next_track() {
            return Err("Preload disabled or awaiting a fresh load for audio settings".to_string());
        }
        if !self
            .shared_state
            .streaming
            .windowed_streaming_enabled
            .load(Ordering::Acquire)
        {
            return Err("Windowed playback is not ready for preload".to_string());
        }
        self.queue_next_windowed_streaming(
            path,
            identity_path,
            source_access.clone(),
            frame_range_ticks,
            pending_queue_entry_id,
        )
    }

    /// Gapless preload for the streaming-windowed engine: opens the next track as a
    /// windowed session at the current output format and hands it to the audio
    /// thread as the pending swap target (consumed at the current track's EOF).
    fn queue_next_windowed_streaming(
        &self,
        path: &str,
        identity_path: &str,
        source_access: super::MediaSourceAccess,
        frame_range_ticks: Option<(u64, Option<u64>)>,
        pending_queue_entry_id: Option<i64>,
    ) -> Result<(), String> {
        if self.shared_state.pending_preload_is_installed() {
            return Err(
                "Gapless(windowed) preload is already ready for another request".to_string(),
            );
        }
        let producer_slot = self
            .producer_admission
            .try_acquire()
            .map_err(|error| error.to_string())?;
        let reservation = self.workers.reserve(super::workers::Kind::Preload)?;
        let setup_cancel = reservation.cancellation();
        let cancel = setup_cancel.token();
        let path = path.to_string();
        let identity_path = identity_path.to_string();
        let generation = self
            .shared_state
            .loading
            .load_generation
            .load(Ordering::Acquire);
        let preload_generation = self
            .shared_state
            .begin_preload(identity_path.clone(), pending_queue_entry_id)?;
        let config = self.config.clone();
        let cmd_tx = self.cmd_tx.clone();
        let shared_state = Arc::clone(&self.shared_state);
        let loudness_db = self.loudness_db.clone();
        // Hand the upcoming track path + metadata to the gapless chain early —
        // the same slots legacy preload uses; the WS coordinator publishes them
        // when the callback fires EVENT_TRACK_CHANGED at the swap. The lofty
        // parse is blocking file I/O, so it runs inside the preload thread.
        // Force the preload session to the active output format (the callback
        // does not channel-resample on swap; it only switches `channels`).
        let active_sample_rate = self.shared_state.sample_rate.load(Ordering::Acquire) as u32;
        let active_channels = self.shared_state.channels.load(Ordering::Acquire).max(1) as usize;
        reservation.spawn(move || {
            use crate::player::streaming::source::{StreamFetchPolicy, StreamSourceFactory};
            log::info!("Gapless preload(windowed) started: {}", path);
            let open_request = crate::player::streaming::source::OpenRequest {
                generation,
                intent: crate::player::streaming::source::StreamOpenIntent::GaplessPreload,
                path: std::path::Path::new(&path),
                cancel: cancel.clone(),
                source_access: &source_access,
                expected_identity: None,
                fetch_policy: if super::is_remote_http_path(&path) {
                    StreamFetchPolicy::AllowRemote
                } else {
                    StreamFetchPolicy::LocalOnly
                },
            };
            let result = if super::is_remote_http_path(&path) {
                crate::player::streaming::source::RemoteHttpSourceFactory.open(open_request)
            } else {
                crate::player::streaming::source::LocalFileSourceFactory.open(open_request)
            }
            .map_err(|error| error.to_string());
            let opened = match result {
                Ok(opened) => opened,
                Err(error) => {
                    clear_failed_windowed_streaming_preload(
                        &shared_state,
                        generation,
                        preload_generation,
                        &identity_path,
                        pending_queue_entry_id,
                    );
                    log::warn!("Gapless preload(windowed) open failed: {}", error);
                    return;
                }
            };
            let capacity_bytes = usize::try_from(config.streaming_pcm_window_limit_mib)
                .ok()
                .and_then(|mib| mib.checked_mul(1024 * 1024))
                .unwrap_or(64 * 1024 * 1024);
            // Publish basic metadata for the upcoming track so the WS gapless
            // chain can hand over title/artist instead of leaving stale data.
            let mut preload_metadata = crate::decoder::TrackMetadata::default();
            match crate::metadata::extract_lofty_metadata(&path) {
                Ok(Some(lofty)) => {
                    crate::metadata::merge_lofty_into(&mut preload_metadata, &lofty);
                }
                Ok(None) => {}
                Err(error) => log::warn!("Gapless preload Lofty read failed for '{path}': {error}"),
            }
            if cancel.is_cancelled()
                || shared_state.preload_generation() != preload_generation
                || shared_state.preload_cancelled(preload_generation)
            {
                return;
            }
            let session = match crate::player::streaming::session::PersistentStreamingSession::
                start_local_with_capacity_and_range(
                    opened,
                    capacity_bytes,
                    crate::player::streaming::session::LocalSessionConfig {
                        target_output_sample_rate: Some(active_sample_rate),
                        epoch: 1,
                        origin_frame: 0,
                        phase_response: config.phase_response,
                        resample_quality: config.resample_quality,
                        window_owner: crate::player::streaming::memory::DecodedMemoryOwner::PendingPlayback,
                    },
                    frame_range_ticks,
                    producer_slot,
                )
            {
                Ok(session) => session,
                Err(error) => {
                    clear_failed_windowed_streaming_preload(
                        &shared_state,
                        generation,
                        preload_generation,
                        &identity_path,
                        pending_queue_entry_id,
                    );
                    log::warn!("Gapless preload(windowed) session failed: {}", error);
                    return;
                }
            };
            if session.channels != active_channels {
                clear_failed_windowed_streaming_preload(
                    &shared_state,
                    generation,
                    preload_generation,
                    &identity_path,
                    pending_queue_entry_id,
                );
                log::warn!(
                    "Gapless preload(windowed) channel mismatch (pending {} vs active {}), dropping preload",
                    session.channels,
                    active_channels
                );
                return;
            }
            if preload_metadata.rg_track_gain.is_none() {
                preload_metadata.rg_track_gain = session.metadata.rg_track_gain;
                preload_metadata.rg_track_peak = session.metadata.rg_track_peak;
            }
            if preload_metadata.rg_album_gain.is_none() {
                preload_metadata.rg_album_gain = session.metadata.rg_album_gain;
                preload_metadata.rg_album_peak = session.metadata.rg_album_peak;
            }
            let cached_loudness = super::loading::cached_loudness_from_db(
                loudness_db.as_deref(),
                &identity_path,
                &source_access,
            );
            if !setup_cancel.hand_off()
                || shared_state.preload_generation() != preload_generation
                || shared_state.preload_cancelled(preload_generation)
            {
                log::debug!("Gapless preload(windowed) cancelled before install: {}", path);
                return;
            }
            log::info!(
                "Gapless preload(windowed) installed: {} (gen {})",
                path,
                generation
            );
            if let Err(error) = cmd_tx.send(AudioCommand::InstallPendingWindowedSession {
                generation,
                preload_generation,
                metadata: preload_metadata,
                cached_loudness,
                session: Box::new(session),
            }) {
                clear_failed_windowed_streaming_preload(
                    &shared_state,
                    generation,
                    preload_generation,
                    &identity_path,
                    pending_queue_entry_id,
                );
                log::warn!("Gapless preload(windowed) install failed: {}", error);
            }
        })?;
        Ok(())
    }

    pub fn cancel_preload(&self) -> bool {
        let generation = self.shared_state.preload_generation();
        self.cancel_preload_generation(generation)
    }

    pub(crate) fn cancel_preload_generation(&self, generation: u64) -> bool {
        if !GaplessManager::cancel_preload_generation(&self.shared_state, generation) {
            return false;
        }
        self.workers.cancel(super::workers::Kind::Preload);
        let _ = self.cmd_tx.send(AudioCommand::CancelPendingWindowedSession);
        true
    }
}
fn comparable_media_path(value: &str) -> String {
    strip_extended_windows_path_prefix(value)
        .replace('\\', "/")
        .to_lowercase()
}

fn strip_extended_windows_path_prefix(value: &str) -> &str {
    value
        .strip_prefix(r"\\?\UNC\")
        .map(strip_leading_path_separator)
        .or_else(|| {
            value
                .strip_prefix("//?/UNC/")
                .map(strip_leading_path_separator)
        })
        .or_else(|| value.strip_prefix(r"\\?\"))
        .or_else(|| value.strip_prefix("//?/"))
        .unwrap_or(value)
}

fn strip_leading_path_separator(value: &str) -> &str {
    value
        .strip_prefix('\\')
        .or_else(|| value.strip_prefix('/'))
        .unwrap_or(value)
}

fn pending_path_matches(pending: &str, expected: &str) -> bool {
    comparable_media_path(pending) == comparable_media_path(expected)
}

fn clear_failed_windowed_streaming_preload(
    shared: &SharedState,
    load_generation: u64,
    preload_generation: u64,
    path: &str,
    pending_queue_entry_id: Option<i64>,
) -> bool {
    let Some(_publication) = shared.lock_preload_publication(preload_generation) else {
        return false;
    };
    if shared.preload_generation() != preload_generation {
        return false;
    }
    if shared.loading.load_generation.load(Ordering::Acquire) != load_generation {
        return false;
    }
    if !shared.clear_pending_preload_if_matches(path, pending_queue_entry_id) {
        return false;
    }
    *shared.pending_metadata.write() = None;
    *shared.pending_cached_loudness.write() = None;
    shared.report_preload_failure_locked(
        load_generation,
        preload_generation,
        pending_queue_entry_id,
    );
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingPromotionReadiness {
    Ready,
    Waiting,
    Mismatch,
    Unavailable,
}

pub(crate) fn pending_promotion_readiness(
    shared: &SharedState,
    expected_path: &str,
    expected_queue_entry_id: Option<i64>,
) -> PendingPromotionReadiness {
    if shared.state.load() != PlayerState::Playing
        || shared.loading.is_loading.load(Ordering::Acquire)
    {
        return PendingPromotionReadiness::Unavailable;
    }

    let Some(pending_path) = shared.preload.pending_file_path.read().clone() else {
        return PendingPromotionReadiness::Unavailable;
    };
    if !pending_path_matches(&pending_path, expected_path) {
        return PendingPromotionReadiness::Mismatch;
    }
    if shared.pending_queue_entry_id() != expected_queue_entry_id {
        return PendingPromotionReadiness::Mismatch;
    }

    current_preload_readiness(shared)
}

pub(crate) fn current_preload_readiness(shared: &SharedState) -> PendingPromotionReadiness {
    let Some((rt, identity)) = shared.pending_preload_snapshot() else {
        return if shared.preload_in_progress_generation().is_some() {
            PendingPromotionReadiness::Waiting
        } else {
            PendingPromotionReadiness::Unavailable
        };
    };

    match shared.pending_preload_readiness(&rt, identity) {
        crate::player::PendingPreloadReadiness::Renderable => PendingPromotionReadiness::Ready,
        crate::player::PendingPreloadReadiness::Waiting => PendingPromotionReadiness::Waiting,
        crate::player::PendingPreloadReadiness::Unavailable => {
            PendingPromotionReadiness::Unavailable
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_path_matches_extended_windows_path_variants() {
        assert!(pending_path_matches(
            r"D:\Music\Artist\Track.FLAC",
            "//?/D:/Music/Artist/Track.flac"
        ));
        assert!(pending_path_matches(
            r"\\?\UNC\Server\Share\Artist\Track.FLAC",
            "//?/UNC/Server/Share/Artist/Track.flac"
        ));
    }

    #[test]
    fn failed_windowed_preload_clears_only_its_owned_pending_identity() {
        let shared = Arc::new(SharedState::new());
        shared.loading.load_generation.store(3, Ordering::Release);
        let first_generation = shared
            .begin_preload("https://nas.test/song.flac".to_string(), Some(42))
            .unwrap();
        shared.preload.needs_preload.store(false, Ordering::Release);

        assert!(clear_failed_windowed_streaming_preload(
            &shared,
            3,
            first_generation,
            "https://nas.test/song.flac",
            Some(42),
        ));
        assert_eq!(shared.pending_queue_entry_id(), None);
        assert_eq!(*shared.preload.pending_file_path.read(), None);
        assert!(!shared.preload.needs_preload.load(Ordering::Acquire));
        assert!(shared.preload_failed_for_load(3));
        assert_eq!(shared.failed_preload_entry_for_load(3), Some(42));
        assert_ne!(
            shared.events.event_flags.load(Ordering::Acquire)
                & super::super::state::EVENT_PRELOAD_FAILED,
            0
        );

        let second_generation = shared
            .begin_preload("https://nas.test/song.flac".to_string(), Some(43))
            .unwrap();
        assert!(!clear_failed_windowed_streaming_preload(
            &shared,
            3,
            first_generation,
            "https://nas.test/song.flac",
            Some(42),
        ));
        assert_eq!(shared.preload_generation(), second_generation);
        assert_eq!(shared.pending_queue_entry_id(), Some(43));
        assert_eq!(
            shared.preload.pending_file_path.read().as_deref(),
            Some("https://nas.test/song.flac")
        );
    }

    /// Publish a pending windowed slot whose producer reports `decode_state`.
    ///
    /// Readiness consults the producer, not just the published-slot flag,
    /// because those two move at different times: the slot is published as soon
    /// as the session is installed, while the window is only renderable once the
    /// producer has decoded into it.
    fn streaming_preload_fixture(
        decode_state: crate::player::streaming::rt_view::StreamingDecodeState,
    ) -> Arc<SharedState> {
        use crate::player::streaming::memory::DecodedMemoryOwner;
        use crate::player::streaming::pcm_window::{PcmWindow, geometry::PcmWindowGeometry};
        use crate::player::streaming::rt_view::{
            PendingPreloadIdentity, ProducerSnapshot, StreamingRtView, WindowIdentitySnapshot,
        };

        let shared = Arc::new(SharedState::new());
        shared.state.store(PlayerState::Playing);
        shared.sample_rate.store(48_000, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.loading.load_generation.store(1, Ordering::Release);
        let preload_generation = shared
            .begin_preload(r"D:\Music\next.flac".into(), Some(7))
            .unwrap();

        let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");
        let parts =
            PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow).expect("window");
        let rt = Arc::new(StreamingRtView::new());
        rt.install_window(Some(parts.window));
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        rt.publish_pending_preload_identity(PendingPreloadIdentity {
            load_generation: 1,
            preload_generation,
            queue_entry_id: Some(7),
        });
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: 0,
            decode_state,
        });
        shared
            .preload
            .windowed_pending_rt
            .store(Some(Arc::clone(&rt)));
        assert!(shared.publish_pending_preload_owner(preload_generation));

        shared
    }

    fn streaming_ready_fixture() -> Arc<SharedState> {
        use crate::player::streaming::rt_view::StreamingDecodeState;
        streaming_preload_fixture(StreamingDecodeState::Ready)
    }

    #[test]
    fn a_published_but_still_decoding_windowed_preload_is_waiting_not_ready() {
        use crate::player::streaming::rt_view::StreamingDecodeState;
        // Observed on 2026-11-12: the owner-published slot existed when
        // the manual next arrived, but the producer held no renderable window
        // yet. Readiness said Ready, the caller stopped waiting, the swap declined
        // with Waiting, and the request was cleared at its own bound — a flag that
        // lied, a budget spent, and a cold load anyway.
        let shared = streaming_preload_fixture(StreamingDecodeState::Loading);
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\next.flac", Some(7)),
            PendingPromotionReadiness::Waiting
        );

        // It becomes Ready as soon as the window is actually renderable.
        let shared = streaming_preload_fixture(StreamingDecodeState::EndOfStream);
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\next.flac", Some(7)),
            PendingPromotionReadiness::Ready
        );
    }

    #[test]
    fn a_ready_windowed_preload_is_ready() {
        let shared = streaming_ready_fixture();
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\next.flac", Some(7)),
            PendingPromotionReadiness::Ready
        );
    }

    #[test]
    fn readiness_still_rejects_a_preload_for_a_different_entry() {
        let shared = streaming_ready_fixture();
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\other.flac", Some(7)),
            PendingPromotionReadiness::Mismatch
        );
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\next.flac", Some(8)),
            PendingPromotionReadiness::Mismatch
        );
        // Cancelled preloads are final, not slow: reporting Waiting here is what
        // made the caller sit through the timeout before doing the obvious thing.
        GaplessManager::cancel_preload(&shared);
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\next.flac", Some(7)),
            PendingPromotionReadiness::Unavailable
        );
    }

    #[test]
    fn cancelled_preload_is_unavailable_before_the_audio_thread_clears_its_rt() {
        let shared = streaming_ready_fixture();
        assert_eq!(
            current_preload_readiness(&shared),
            PendingPromotionReadiness::Ready
        );

        GaplessManager::cancel_preload(&shared);

        // Control withdraws the staged claim synchronously. Audio command
        // processing, including clearing the RT and its ready bit, has not run.
        assert!(!shared.pending_preload_is_installed());
        assert!(shared.preload.windowed_pending_rt.load().is_some());
        assert_eq!(
            current_preload_readiness(&shared),
            PendingPromotionReadiness::Unavailable
        );
    }

    #[test]
    fn a_paused_player_never_advertises_a_promotable_preload() {
        let shared = streaming_ready_fixture();
        shared.state.store(PlayerState::Paused);
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\next.flac", Some(7)),
            PendingPromotionReadiness::Unavailable
        );
    }
}
