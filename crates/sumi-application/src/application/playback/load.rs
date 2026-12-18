use super::PlaybackSnapshot;
use super::lastfm_dispatch;
use super::lifecycle::append_playback_history_and_emit;
use super::ncm_scrobble::begin_ncm_scrobble_session;
use super::queue_order::{emit_queue_updated_from_shared, sync_queue_snapshot_from_shared};
use super::queue_source::schedule_online_entry;
use super::source_access::{
    ResolvedMediaSource, resolve_cue_media_source, resolve_media_source,
    resolve_public_media_source, resolve_queue_media_source,
};
use crate::app_database::{QueueEntryRecord, QueueEntryStatus};
use crate::application::state_view::{
    RawPlaybackSnapshot, capture_player_state, enrich_player_state, playback_runtime_snapshot,
};
use crate::application::{
    AppError,
    state::{AppState, PlaybackIntentToken},
};
use crate::player::{
    GaplessCompletion, PendingPromotionReadiness, PlayerState, SharedState,
    pending_promotion_readiness,
};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Upper bound on waiting for a preload before falling back to a cold load.
///
/// This is a *cost* bound, not a preference. A cold streaming load measures
/// 456-925 ms end to end on the reference host, so waiting past that can only
/// make the user wait longer than giving up would have. The previous 4 s value
/// exceeded the entire cold-load budget several times over, which is why a
/// manual next during the last five seconds of a track sat for ~4020 ms and
/// then still paid ~800 ms to load.
const MANUAL_NEXT_PRELOAD_WAIT: Duration = Duration::from_millis(900);

/// The promote handshake is one callback period plus scheduling. It is far
/// shorter than a cold load, so it gets its own tight bound: the callback only
/// needs a few blocks to observe the request and perform the swap.
const MANUAL_NEXT_PROMOTE_WAIT: Duration = Duration::from_millis(250);

pub(crate) fn load_queue_entry_for_playback(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    autoplay: bool,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), AppError> {
    crate::application::playback::radio::exit(data);
    data.playback.queue_source_refresh_attempt.lock().take();
    load_queue_entry(data, entry, autoplay)
}

pub(crate) fn load_queue_entry_for_playback_with_state(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    playback_state: PlayerState,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), AppError> {
    crate::application::playback::radio::exit(data);
    data.playback.queue_source_refresh_attempt.lock().take();
    load_queue_entry_with_state(data, entry, playback_state)
}

pub(super) fn load_queue_entry(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    autoplay: bool,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), AppError> {
    load_queue_entry_with_state(
        data,
        entry,
        if autoplay {
            PlayerState::Playing
        } else {
            PlayerState::Stopped
        },
    )
}

pub(super) fn load_queue_entry_with_state(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    playback_state: PlayerState,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), AppError> {
    load_queue_entry_at(data, entry, playback_state, 0.0)
}

pub(crate) fn load_queue_entry_at(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    playback_state: PlayerState,
    start_position: f64,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), AppError> {
    load_queue_entry_at_pre_resolved(data, entry, playback_state, start_position, None)
}

pub(crate) fn load_queue_entry_at_pre_resolved(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    playback_state: PlayerState,
    start_position: f64,
    prepared_source: Option<ResolvedMediaSource>,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), AppError> {
    let autoplay = playback_state == PlayerState::Playing;
    data.playback.advance_intent();
    if entry.source.is_pending() {
        schedule_online_entry(data, entry, Some((playback_state, start_position)))?;
        let (snapshot, shared) = {
            let player = data.player.lock();
            (capture_player_state(&player), player.shared_state())
        };
        return Ok((enrich_player_state(data, snapshot), shared));
    }
    super::source_access::validate_queue_media_server_revision(&data.app_db, &entry)?;
    let resolved = match prepared_source {
        Some(source) => source,
        None => resolve_queue_media_source(&data.app_db, &entry)?,
    };
    data.playback
        .queue_load_autoplay
        .store(autoplay, Ordering::Release);

    let (state_response, shared_state) = {
        let mut player = data.player.lock();
        player
            .load_with_source_identity_and_range(
                &resolved.path,
                &resolved.identity_path,
                &resolved.access,
                resolved.cue_range_ticks,
                autoplay,
                start_position,
            )
            .map_err(AppError::Failed)?;
        if !autoplay && playback_state == PlayerState::Paused {
            player.pause().map_err(AppError::Failed)?;
        }
        (capture_player_state(&player), player.shared_state())
    };
    finish_queue_entry_playback_start(data, &entry, autoplay, state_response, shared_state, true)
}

pub(crate) fn schedule_media_server_queue_load(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    expected_current_entry_id: Option<i64>,
    playback_state: PlayerState,
    start_position: f64,
    advance_intent: bool,
) -> Result<(), AppError> {
    let intent = if advance_intent {
        data.playback.advance_intent()
    } else {
        data.playback.current_intent()
    };
    let load_generation = data
        .player_shared
        .loading
        .load_generation
        .load(Ordering::Acquire);
    let owned = Arc::clone(data);
    data.media_server_jobs.spawn(async move {
        let result = async {
            let prepared = super::source_access::resolve_queue_media_source_async(&owned, &entry)
                .await?
                .ok_or_else(|| {
                    AppError::Conflict("Media-server queue source was not prepared".into())
                })?;
            let commit = Arc::clone(&owned);
            owned
                .control
                .submit_wait(move || {
                    if !commit.playback.is_intent_current(intent)
                        || commit
                            .player_shared
                            .loading
                            .load_generation
                            .load(Ordering::Acquire)
                            != load_generation
                    {
                        return Err(AppError::Conflict(
                            "Playback changed while preparing media-server queue entry".into(),
                        ));
                    }
                    if let Some(cursor) = expected_current_entry_id {
                        let next = commit
                            .app_db
                            .peek_next_queue_entry("active", Some(cursor))?;
                        if next.as_ref().map(|candidate| candidate.entry_id) != Some(entry.entry_id)
                        {
                            return Err(AppError::Conflict(
                                "Queue cursor changed while preparing media-server entry".into(),
                            ));
                        }
                    }
                    load_queue_entry_at_pre_resolved(
                        &commit,
                        entry,
                        playback_state,
                        start_position,
                        Some(prepared),
                    )
                    .map(|_| ())
                })
                .await?
                .result()
                .await
        }
        .await;
        if let Err(error) = result
            && !matches!(error, AppError::Closing | AppError::Cancelled)
        {
            log::warn!("Deferred media-server playback did not start: {error}");
        }
        Ok(())
    })?;
    Ok(())
}

pub(crate) fn restore_queue_entry(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    state: PlayerState,
    position: f64,
) -> Result<(), AppError> {
    if matches!(
        &entry.source,
        crate::app_database::QueueEntrySource::MediaServer { .. }
    ) {
        return schedule_media_server_queue_load(data, entry, None, state, position, false);
    }
    if entry.source.online().is_some() {
        data.playback.advance_intent();
        schedule_online_entry(data, entry, Some((state, position)))
    } else {
        load_queue_entry_at(data, entry, state, position).map(|_| ())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ManualPromoteOutcome {
    Activated,
    Abandoned,
    TimedOut,
    Stale,
    Unavailable,
}

pub(crate) struct ManualPromoteWait {
    load_generation: u64,
    request_id: u64,
    receipt: tokio::sync::watch::Receiver<(u64, u64)>,
}

pub(in crate::application) fn request_manual_promote_for_playback(
    data: &AppState,
    entry_id: i64,
    expected_path: &str,
    intent: PlaybackIntentToken,
    load_generation: u64,
) -> Result<Option<ManualPromoteWait>, AppError> {
    let shared = &data.player_shared;
    let swap_generation = shared
        .gapless_swap_generation()
        .unwrap_or_else(|| shared.gapless_published_generation());
    let already_published =
        shared.gapless_generation_published(swap_generation, Some((expected_path, entry_id)));
    if (!data.playback.is_intent_current(intent) && !already_published)
        || shared.loading.load_generation.load(Ordering::Acquire) != load_generation
    {
        return Err(AppError::Conflict(
            "Playback changed while preparing next track".into(),
        ));
    }
    let entry = data
        .app_db
        .queue_entry_by_id("active", entry_id)?
        .ok_or_else(|| AppError::NotFound("Next queue entry not found".into()))?;
    let entry_identity = super::source_access::queue_identity_path(&entry)?;
    if entry_identity != expected_path {
        return Err(AppError::Conflict(
            "Queue entry identity changed while preparing next track".into(),
        ));
    }
    let readiness = pending_promotion_readiness(shared, &entry_identity, Some(entry.entry_id));
    if matches!(
        readiness,
        PendingPromotionReadiness::Mismatch | PendingPromotionReadiness::Unavailable
    ) && !shared.preload_swap_claimed()
    {
        return Ok(None);
    }

    let request_id = shared.preload_generation();
    let receipt = shared.subscribe_gapless_owner_receipt();
    Ok(shared
        .arm_manual_promote(request_id)
        .then_some(ManualPromoteWait {
            load_generation,
            request_id,
            receipt,
        }))
}

pub(in crate::application) async fn wait_for_manual_promote(
    data: &Arc<AppState>,
    shared: &Arc<SharedState>,
    intent: PlaybackIntentToken,
    request: ManualPromoteWait,
) -> Result<ManualPromoteOutcome, AppError> {
    let ManualPromoteWait {
        load_generation,
        request_id,
        receipt,
    } = request;
    let deadline = async {
        let fade_grace = if shared.fade.enabled() && shared.state.load() == PlayerState::Playing {
            Duration::from_millis(u64::from(shared.fade.duration_ms()))
        } else {
            Duration::ZERO
        };
        tokio::time::sleep(MANUAL_NEXT_PROMOTE_WAIT + fade_grace).await;
        let owned = data.clone();
        let shared = shared.clone();
        data.control
            .submit_wait(move || {
                if !owned.playback.is_intent_current(intent)
                    || shared.loading.load_generation.load(Ordering::Acquire) != load_generation
                {
                    return Ok(Some(ManualPromoteOutcome::Stale));
                }
                Ok(shared
                    .cancel_manual_promote(request_id)
                    .then_some(ManualPromoteOutcome::TimedOut))
            })
            .await?
            .result()
            .await
    };
    tokio::time::timeout(
        MANUAL_NEXT_PRELOAD_WAIT,
        wait_for_manual_promote_receipt(shared, load_generation, request_id, receipt, deadline),
    )
    .await
    .unwrap_or(Ok(ManualPromoteOutcome::Unavailable))
}

async fn wait_for_manual_promote_receipt<D>(
    shared: &SharedState,
    expected_load_generation: u64,
    request_id: u64,
    mut receipt: tokio::sync::watch::Receiver<(u64, u64)>,
    deadline: D,
) -> Result<ManualPromoteOutcome, AppError>
where
    D: std::future::Future<Output = Result<Option<ManualPromoteOutcome>, AppError>>,
{
    tokio::pin!(deadline);
    let mut expired = false;
    loop {
        match shared.gapless_completion(expected_load_generation, request_id) {
            GaplessCompletion::Activated => return Ok(ManualPromoteOutcome::Activated),
            GaplessCompletion::Abandoned => return Ok(ManualPromoteOutcome::Abandoned),
            GaplessCompletion::Stale => return Ok(ManualPromoteOutcome::Stale),
            GaplessCompletion::Pending => {}
        }

        tokio::select! {
            biased;
            outcome = &mut deadline, if !expired => {
                if let Some(outcome) = outcome? {
                    return Ok(outcome);
                }
                expired = true;
            }
            changed = receipt.changed() => {
                if changed.is_err() {
                    return Ok(ManualPromoteOutcome::Stale);
                }
            }
        }
    }
}

fn finish_promoted_queue_entry_for_playback(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), AppError> {
    let shared_state = {
        let player = data.player.lock();
        player.shared_state()
    };
    let state_response = {
        let player = data.player.lock();
        capture_player_state(&player)
    };
    log::info!(
        "Promoted windowed preload for manual next: '{}' (entry {})",
        super::source_access::queue_identity_path(&entry)?,
        entry.entry_id
    );
    finish_queue_entry_playback_start(data, &entry, true, state_response, shared_state, false)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GaplessPublication {
    Committed,
    AlreadyCommitted,
    NotReady,
}

/// The ordered control lane is the sole writer of application identity for a
/// callback swap. Natural events and manual Next call this same idempotent path.
pub(crate) fn publish_gapless_swap_for_playback(
    data: &Arc<AppState>,
    shared: &Arc<SharedState>,
    load_generation: u64,
    preload_generation: u64,
    expected_entry: Option<(&str, i64)>,
) -> Result<GaplessPublication, AppError> {
    let mut publication = match shared.publish_gapless_track_identity(
        load_generation,
        preload_generation,
        expected_entry,
    ) {
        crate::player::GaplessTrackPublicationAttempt::Published(publication) => publication,
        crate::player::GaplessTrackPublicationAttempt::AlreadyPublished => {
            return Ok(GaplessPublication::AlreadyCommitted);
        }
        crate::player::GaplessTrackPublicationAttempt::NotReady => {
            return Ok(GaplessPublication::NotReady);
        }
    };
    data.playback.advance_intent();
    let previous_entry_id = publication.previous_entry_id;
    let next_entry_id = publication.next_entry_id;
    let manual = publication.manual;

    let mut status_error = None;
    if let Some(entry_id) = previous_entry_id
        && let Err(error) =
            data.app_db
                .mark_queue_entry_status("active", entry_id, QueueEntryStatus::Played)
    {
        status_error = Some(error);
    }
    if let Some(entry_id) = next_entry_id
        && let Err(error) = data.app_db.mark_queue_entry_playing("active", entry_id)
    {
        status_error.get_or_insert(error);
    }
    sync_queue_snapshot_from_shared(data, shared);
    publication.complete();
    emit_queue_updated_from_shared(shared);
    if let Some(error) = status_error {
        return Err(AppError::Database(error));
    }
    drop(publication);
    if manual
        && let Some(entry_id) = next_entry_id
        && let Some(entry) = data.app_db.queue_entry_by_id("active", entry_id)?
    {
        finish_promoted_queue_entry_for_playback(data, entry)?;
    }
    Ok(GaplessPublication::Committed)
}

#[derive(Debug)]
pub(crate) enum ManualNextCommit {
    Preloaded(PlaybackSnapshot),
    ColdLoaded(PlaybackSnapshot),
}

pub(in crate::application) fn commit_manual_next_for_playback(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    intent: PlaybackIntentToken,
    load_generation: u64,
    promote_outcome: ManualPromoteOutcome,
    prepared_source: Option<ResolvedMediaSource>,
) -> Result<ManualNextCommit, AppError> {
    let shared = &data.player_shared;
    let current_intent = data.playback.current_intent();
    let swap_generation = shared
        .gapless_swap_generation()
        .unwrap_or_else(|| shared.gapless_published_generation());
    let expected_identity = super::source_access::queue_identity_path(&entry)?;
    let already_published = shared.gapless_generation_published(
        swap_generation,
        Some((expected_identity.as_str(), entry.entry_id)),
    );
    if already_published {
        if shared.loading.load_generation.load(Ordering::Acquire) != load_generation {
            return Err(AppError::Conflict(
                "Playback changed after the next track was committed".into(),
            ));
        }
        let snapshot = capture_player_state(&data.player.lock());
        return Ok(ManualNextCommit::Preloaded(enrich_player_state(
            data, snapshot,
        )));
    }
    if current_intent != intent
        || shared.loading.load_generation.load(Ordering::Acquire) != load_generation
    {
        return Err(AppError::Conflict(
            "Playback changed while preparing next track".into(),
        ));
    }

    let current = data
        .app_db
        .queue_entry_by_id("active", entry.entry_id)?
        .ok_or_else(|| AppError::NotFound("Next queue entry not found".into()))?;
    let current_identity = super::source_access::queue_identity_path(&current)?;

    if (promote_outcome == ManualPromoteOutcome::Activated
        || shared.gapless_completion(load_generation, shared.preload_generation())
            == GaplessCompletion::Activated)
        && let Some(phase_generation) = shared.gapless_swap_generation()
    {
        match publish_gapless_swap_for_playback(
            data,
            shared,
            load_generation,
            phase_generation,
            Some((current_identity.as_str(), current.entry_id)),
        )? {
            GaplessPublication::Committed | GaplessPublication::AlreadyCommitted => {
                let raw = capture_player_state(&data.player.lock());
                let snapshot = enrich_player_state(data, raw);
                return Ok(ManualNextCommit::Preloaded(snapshot));
            }
            GaplessPublication::NotReady => {}
        }
    }

    if !data
        .player
        .lock()
        .cancel_preload_generation(shared.preload_generation())
    {
        return Err(AppError::Conflict(
            "Gapless transition won the cancellation race; refusing a cold load".into(),
        ));
    }

    load_queue_entry_at_pre_resolved(data, current, PlayerState::Playing, 0.0, prepared_source)
        .map(|(snapshot, _)| ManualNextCommit::ColdLoaded(snapshot))
}

pub(crate) async fn wait_for_pending_promotion_ready(
    shared: &SharedState,
    expected_path: &str,
    expected_entry_id: i64,
) -> bool {
    let deadline = std::time::Instant::now() + MANUAL_NEXT_PRELOAD_WAIT;
    loop {
        match pending_promotion_readiness(shared, expected_path, Some(expected_entry_id)) {
            PendingPromotionReadiness::Ready => {
                shared
                    .diagnostics
                    .manual_next_ready_count
                    .fetch_add(1, Ordering::Relaxed);
                return true;
            }
            PendingPromotionReadiness::Mismatch | PendingPromotionReadiness::Unavailable => {
                shared
                    .diagnostics
                    .manual_next_unavailable_count
                    .fetch_add(1, Ordering::Relaxed);
                return false;
            }
            PendingPromotionReadiness::Waiting => {
                if std::time::Instant::now() >= deadline {
                    return false;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
}

fn finish_queue_entry_playback_start(
    data: &Arc<AppState>,
    entry: &QueueEntryRecord,
    autoplay: bool,
    mut raw_state: RawPlaybackSnapshot,
    shared_state: Arc<SharedState>,
    publish_queue_identity: bool,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), AppError> {
    let track_identity = shared_state.track_identity();
    let source_path = entry
        .source
        .path()
        .or(track_identity.file_path.as_deref())
        .ok_or_else(|| AppError::Conflict("Queue source has not been resolved".into()))?
        .to_owned();
    drop(track_identity);

    data.playback
        .queue_load_autoplay
        .store(autoplay, Ordering::Release);
    if publish_queue_identity {
        shared_state.set_current_queue_entry_id(Some(entry.entry_id));
        raw_state.current_queue_entry_id = Some(entry.entry_id);
    } else if shared_state.current_queue_entry_id() != Some(entry.entry_id) {
        return Err(AppError::Conflict(
            "Promoted queue entry was not published".into(),
        ));
    }
    let runtime_snapshot = playback_runtime_snapshot(&raw_state);
    let state_response = enrich_player_state(data, raw_state);

    let media_id = data.app_db.record_media_stub(&source_path);
    if let Err(e) = &media_id {
        log::warn!(
            "Failed to ensure media item for queued '{}': {}",
            source_path,
            e
        );
    }
    super::lifecycle::finish_replaced_session(data, &runtime_snapshot)?;

    let session_status = if state_response.is_paused {
        "paused"
    } else if autoplay {
        "playing"
    } else {
        "loaded"
    };
    let session_id =
        data.app_db
            .start_playback_session(&source_path, session_status, &runtime_snapshot)?;
    *data.playback.active_session_id.lock() = Some(session_id);
    begin_ncm_scrobble_session(
        data,
        session_id,
        &source_path,
        &state_response,
        state_response.is_playing && !state_response.is_loading,
    );
    lastfm_dispatch::begin(data, session_id, &state_response);
    let payload = serde_json::json!({
        "media_id": media_id.ok(),
        "kind": if autoplay { "queue_autoplay" } else { "queue_load" },
        "entry_id": entry.entry_id
    });
    append_playback_history_and_emit(
        data,
        &shared_state,
        Some(session_id),
        &source_path,
        "load_requested",
        runtime_snapshot.position_secs,
        Some(&payload),
    )?;
    if publish_queue_identity {
        data.app_db
            .mark_queue_entry_playing("active", entry.entry_id)?;
        sync_queue_snapshot_from_shared(data, &shared_state);
        emit_queue_updated_from_shared(&shared_state);
    }
    Ok((state_response, shared_state))
}

pub(crate) fn load_validated_path_for_playback(
    data: &Arc<AppState>,
    path: &str,
    source_key: Option<&str>,
    autoplay: bool,
    history_kind: &'static str,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), AppError> {
    load_validated_path_for_playback_at(data, path, source_key, autoplay, history_kind, 0.0)
}

pub(crate) fn load_validated_path_for_playback_at(
    data: &Arc<AppState>,
    path: &str,
    source_key: Option<&str>,
    autoplay: bool,
    history_kind: &'static str,
    start_position: f64,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), AppError> {
    crate::application::playback::radio::exit(data);
    let resolved = resolve_media_source(&data.app_db, path, source_key)?;
    load_resolved_media_source_for_playback_at(
        data,
        resolved,
        autoplay,
        history_kind,
        start_position,
    )
}

pub(crate) fn load_public_path_for_playback(
    data: &Arc<AppState>,
    path: &str,
    autoplay: bool,
    history_kind: &'static str,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), AppError> {
    load_public_path_for_playback_at(data, path, autoplay, history_kind, 0.0)
}

pub(crate) fn load_public_path_for_playback_at(
    data: &Arc<AppState>,
    path: &str,
    autoplay: bool,
    history_kind: &'static str,
    start_position: f64,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), AppError> {
    if history_kind != "personal_fm" {
        crate::application::playback::radio::exit(data);
    }
    let resolved = match resolve_cue_media_source(&data.app_db, path)? {
        Some(cue) => cue,
        None => resolve_public_media_source(path)?,
    };
    load_resolved_media_source_for_playback_at(
        data,
        resolved,
        autoplay,
        history_kind,
        start_position,
    )
}

fn load_resolved_media_source_for_playback_at(
    data: &Arc<AppState>,
    resolved: ResolvedMediaSource,
    autoplay: bool,
    history_kind: &'static str,
    start_position: f64,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), AppError> {
    data.playback.advance_intent();
    let path = resolved.path;
    let identity_path = resolved.identity_path;

    let (raw_state, shared_state) = {
        let mut player = data.player.lock();
        player
            .load_with_source_identity_and_range(
                &path,
                &identity_path,
                &resolved.access,
                resolved.cue_range_ticks,
                autoplay,
                start_position,
            )
            .map_err(AppError::Failed)?;
        (capture_player_state(&player), player.shared_state())
    };
    let runtime_snapshot = playback_runtime_snapshot(&raw_state);
    let state_response = enrich_player_state(data, raw_state);

    let media_id = data.app_db.record_media_stub(&identity_path);
    if let Err(e) = &media_id {
        log::warn!("Failed to ensure media item for '{}': {}", identity_path, e);
    }
    super::lifecycle::finish_replaced_session(data, &runtime_snapshot)?;

    match data.app_db.start_playback_session(
        &identity_path,
        if autoplay { "playing" } else { "loaded" },
        &runtime_snapshot,
    ) {
        Ok(session_id) => {
            *data.playback.active_session_id.lock() = Some(session_id);
            begin_ncm_scrobble_session(
                data,
                session_id,
                &identity_path,
                &state_response,
                state_response.is_playing && !state_response.is_loading,
            );
            lastfm_dispatch::begin(data, session_id, &state_response);
            let payload = serde_json::json!({
                "media_id": media_id.ok(),
                "kind": history_kind
            });
            if let Err(e) = append_playback_history_and_emit(
                data,
                &shared_state,
                Some(session_id),
                &identity_path,
                "load_requested",
                runtime_snapshot.position_secs,
                Some(&payload),
            ) {
                log::warn!("Failed to append load history: {}", e);
            }
        }
        Err(e) => log::warn!(
            "Failed to start playback session for '{}': {}",
            identity_path,
            e
        ),
    }

    sync_queue_snapshot_from_shared(data, &shared_state);
    Ok((state_response, shared_state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_preserves_missing_source_and_database_failure_categories() {
        use crate::app_database::DbError;
        use crate::application::playback::LoadTrack;
        use crate::application::{AppOptions, AppRuntime};

        let directory = std::env::temp_dir().join(format!(
            "sumi-load-error-boundary-{}",
            rand::random::<u64>()
        ));
        let options = AppOptions::in_directory(&directory);
        let database = options.paths.app_db_path.clone();
        let (runtime, services) = AppRuntime::start(options).unwrap();
        let request = |source_key| LoadTrack {
            path: "unopened.wav".into(),
            source_key,
            autoplay: false,
        };

        let missing = services
            .playback()
            .load(request(Some("missing".into())))
            .unwrap()
            .blocking_result();
        assert!(matches!(missing, Err(AppError::NotFound(_))));

        let connection = rusqlite::Connection::open(&database).unwrap();
        connection.execute_batch("DROP TABLE cue_tracks").unwrap();
        let failed = services
            .playback()
            .load(request(None))
            .unwrap()
            .blocking_result();
        match failed {
            Err(AppError::Database(DbError::Sqlite { source, .. })) => {
                assert!(matches!(
                    source.as_ref(),
                    rusqlite::Error::SqliteFailure(_, _)
                ));
            }
            other => panic!("expected source-bearing database error, got {other:?}"),
        }
        drop(connection);
        runtime.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn released_manual_intent_returns_to_natural_claim() {
        let shared = SharedState::new();
        shared.state.store(PlayerState::Playing);
        let token = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        assert!(shared.arm_manual_promote(token));

        assert!(shared.release_armed_manual_promote());
        assert_eq!(
            shared.preload_claim_snapshot().1,
            crate::player::PreloadClaimPhase::Staged
        );
        assert!(shared.publish_pending_preload_owner(token));
        assert_eq!(shared.claim_preload_for_activation(token), Some(false));
        assert_eq!(
            shared.preload_claim_snapshot().1,
            crate::player::PreloadClaimPhase::ClaimedNatural
        );
    }

    #[test]
    fn the_manual_next_wait_stays_below_the_cold_load_it_is_avoiding() {
        // Reference measurement (2026-11-12 baseline): a cold streaming load
        // reaches first audible position in 456-925 ms. A wait budget at or above
        // that can only make the user wait longer than giving up would have; the
        // 4 s predecessor turned one manual next into 4020 ms of waiting followed
        // by the same ~800 ms cold load.
        const MEASURED_COLD_LOAD_P95: Duration = Duration::from_millis(925);
        assert!(
            MANUAL_NEXT_PRELOAD_WAIT < MEASURED_COLD_LOAD_P95,
            "{MANUAL_NEXT_PRELOAD_WAIT:?} must stay under {MEASURED_COLD_LOAD_P95:?}"
        );
        // The windowed handshake is a callback round trip, not a decode: if this
        // grows toward the preload budget, the cheap cold-load fallback is honest.
        assert!(MANUAL_NEXT_PROMOTE_WAIT < MANUAL_NEXT_PRELOAD_WAIT);
    }

    #[tokio::test]
    async fn manual_promote_wait_accepts_only_owner_receipt_for_installed_token() {
        let shared = SharedState::new();
        const LOAD_GENERATION: u64 = 7;
        shared
            .loading
            .load_generation
            .store(LOAD_GENERATION, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        let request_id = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        assert!(shared.arm_manual_promote(request_id));
        assert!(shared.publish_pending_preload_owner(request_id));
        assert_eq!(shared.claim_preload_for_activation(request_id), Some(true));
        assert!(shared.mark_preload_swapped(request_id, true));
        assert_eq!(shared.mark_preload_installed(request_id), Some(true));
        shared.publish_gapless_owner_receipt();
        let receiver = shared.subscribe_gapless_owner_receipt();

        let result = wait_for_manual_promote_receipt(
            &shared,
            LOAD_GENERATION,
            request_id,
            receiver,
            std::future::pending(),
        )
        .await;

        assert_eq!(result.unwrap(), ManualPromoteOutcome::Activated);
    }

    #[tokio::test]
    async fn manual_promote_timeout_cancels_only_before_callback_claim() {
        let shared = SharedState::new();
        const LOAD_GENERATION: u64 = 7;
        shared
            .loading
            .load_generation
            .store(LOAD_GENERATION, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        let request_id = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        assert!(shared.arm_manual_promote(request_id));
        let receiver = shared.subscribe_gapless_owner_receipt();

        let result = wait_for_manual_promote_receipt(
            &shared,
            LOAD_GENERATION,
            request_id,
            receiver,
            async {
                Ok(shared
                    .cancel_manual_promote(request_id)
                    .then_some(ManualPromoteOutcome::TimedOut))
            },
        )
        .await;

        assert_eq!(result.unwrap(), ManualPromoteOutcome::TimedOut);
        assert_eq!(
            shared.preload_claim_snapshot().1,
            crate::player::PreloadClaimPhase::Cancelled
        );
    }

    #[tokio::test]
    async fn expired_wait_cannot_cold_load_after_callback_claim() {
        use std::task::Poll;

        let shared = SharedState::new();
        const LOAD_GENERATION: u64 = 7;
        shared
            .loading
            .load_generation
            .store(LOAD_GENERATION, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        let request_id = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        assert!(shared.arm_manual_promote(request_id));
        assert!(shared.publish_pending_preload_owner(request_id));
        assert_eq!(shared.claim_preload_for_activation(request_id), Some(true));
        assert!(shared.mark_preload_swapped(request_id, true));
        let receiver = shared.subscribe_gapless_owner_receipt();
        let wait = wait_for_manual_promote_receipt(
            &shared,
            LOAD_GENERATION,
            request_id,
            receiver,
            async {
                Ok(shared
                    .cancel_manual_promote(request_id)
                    .then_some(ManualPromoteOutcome::TimedOut))
            },
        );
        tokio::pin!(wait);

        assert!(futures_util::poll!(&mut wait).is_pending());
        assert_eq!(
            shared.preload_claim_snapshot().1,
            crate::player::PreloadClaimPhase::SwappedManual
        );
        assert_eq!(shared.mark_preload_installed(request_id), Some(true));
        shared.publish_gapless_owner_receipt();

        assert!(matches!(
            futures_util::poll!(&mut wait),
            Poll::Ready(Ok(ManualPromoteOutcome::Activated))
        ));
    }

    #[tokio::test]
    async fn manual_promote_wait_rejects_a_stale_load_generation() {
        let shared = SharedState::new();
        shared.loading.load_generation.store(8, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        let request_id = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        assert!(shared.arm_manual_promote(request_id));
        let receiver = shared.subscribe_gapless_owner_receipt();

        let result = wait_for_manual_promote_receipt(
            &shared,
            7,
            request_id,
            receiver,
            std::future::pending(),
        )
        .await;

        assert_eq!(result.unwrap(), ManualPromoteOutcome::Stale);
        shared.disarm_manual_promote();
        assert_eq!(
            shared.preload_claim_snapshot().1,
            crate::player::PreloadClaimPhase::Cancelled
        );
    }
}
