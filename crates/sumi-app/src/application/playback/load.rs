use super::lifecycle::append_playback_history_and_emit;
use super::ncm_scrobble::begin_ncm_scrobble_session;
use super::queue_order::{emit_queue_updated_from_shared, sync_queue_snapshot_from_shared};
use super::queue_source::schedule_online_entry;
use super::source_access::{
    resolve_cue_media_source, resolve_media_source, resolve_public_media_source,
    resolve_queue_media_source, ResolvedMediaSource,
};
use super::PlaybackSnapshot;
use crate::app_database::{PlaybackRuntimeSnapshot, QueueEntryRecord};
use crate::application::state_view::{enrich_player_state, get_player_state};
use crate::application::{state::AppState, AppError};
use crate::player::{
    pending_promotion_readiness, PendingPromotionReadiness, PlayerState, SharedState,
    OUTCOME_ACTIVATED,
};
use std::sync::atomic::Ordering;
use std::sync::Arc;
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

fn playback_runtime_snapshot_from_state(state: &PlaybackSnapshot) -> PlaybackRuntimeSnapshot {
    PlaybackRuntimeSnapshot {
        position_secs: Some(state.current_time),
        duration_secs: Some(state.duration),
        volume: Some(state.volume),
        device_id: state.device_id,
        exclusive_mode: state.exclusive_mode,
    }
}

pub(crate) fn load_queue_entry_for_playback(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    autoplay: bool,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    crate::application::ncm::radio::exit(data);
    data.playback.queue_source_refresh_attempt.lock().take();
    load_queue_entry(data, entry, autoplay)
}

pub(crate) fn load_queue_entry_for_playback_with_state(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    playback_state: PlayerState,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    crate::application::ncm::radio::exit(data);
    data.playback.queue_source_refresh_attempt.lock().take();
    load_queue_entry_with_state(data, entry, playback_state)
}

pub(super) fn load_queue_entry(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    autoplay: bool,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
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
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    let autoplay = playback_state == PlayerState::Playing;
    data.playback.intent.fetch_add(1, Ordering::AcqRel);
    if entry.source_path.is_empty() && entry.track_id.is_some() {
        schedule_online_entry(data, entry, Some(playback_state))?;
        let (snapshot, shared) = {
            let player = data.player.lock();
            (get_player_state(&player), player.shared_state())
        };
        return Ok((enrich_player_state(data, snapshot), shared));
    }
    let resolved = resolve_queue_media_source(&data.app_db, &entry)?;
    data.playback
        .queue_load_autoplay
        .store(autoplay, Ordering::Release);

    let (state_response, shared_state) = {
        let mut player = data.player.lock();
        player.load_with_source_identity_and_range(
            &resolved.path,
            &resolved.identity_path,
            &resolved.access,
            resolved.cue_range_ticks,
            autoplay,
        )?;
        if !autoplay && playback_state == PlayerState::Paused {
            player.pause()?;
        }
        (get_player_state(&player), player.shared_state())
    };
    finish_queue_entry_playback_start(data, &entry, autoplay, state_response, shared_state, true)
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

pub(crate) fn release_armed_manual_promote(shared: &SharedState) -> bool {
    let (request_id, phase) = shared.preload_claim_snapshot();
    phase == crate::player::PreloadClaimPhase::Armed
        && shared.release_manual_promote_to_staged(request_id)
}

pub(crate) fn request_manual_promote_for_playback(
    data: &AppState,
    entry_id: i64,
    expected_path: &str,
    intent: u64,
    load_generation: u64,
) -> Result<Option<ManualPromoteWait>, AppError> {
    let shared = &data.player_shared;
    let swap_generation = shared
        .preload
        .gapless_swap_preload_generation
        .load(Ordering::Acquire);
    let already_published =
        gapless_generation_published(shared, swap_generation, Some((expected_path, entry_id)));
    if (data.playback.intent.load(Ordering::Acquire) != intent && !already_published)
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
    let readiness = pending_promotion_readiness(shared, &entry.source_path, Some(entry.entry_id));
    if matches!(
        readiness,
        PendingPromotionReadiness::Mismatch | PendingPromotionReadiness::Unavailable
    ) {
        let (request_id, phase) = shared.preload_claim_snapshot();
        if request_id != shared.preload.preload_generation.load(Ordering::Acquire)
            || !matches!(
                phase,
                crate::player::PreloadClaimPhase::ClaimedNatural
                    | crate::player::PreloadClaimPhase::ClaimedManual
                    | crate::player::PreloadClaimPhase::SwappedNatural
                    | crate::player::PreloadClaimPhase::SwappedManual
                    | crate::player::PreloadClaimPhase::InstalledNatural
                    | crate::player::PreloadClaimPhase::InstalledManual
            )
        {
            return Ok(None);
        }
    }

    let request_id = shared.preload.preload_generation.load(Ordering::Acquire);
    let receipt = shared.preload.manual_promote_receipt.subscribe();
    Ok(shared
        .arm_manual_promote(request_id)
        .then_some(ManualPromoteWait {
            load_generation,
            request_id,
            receipt,
        }))
}

pub(crate) async fn wait_for_manual_promote(
    data: &Arc<AppState>,
    shared: &Arc<SharedState>,
    intent: u64,
    request: ManualPromoteWait,
) -> Result<ManualPromoteOutcome, AppError> {
    let ManualPromoteWait {
        load_generation,
        request_id,
        receipt,
    } = request;
    let deadline = async {
        tokio::time::sleep(MANUAL_NEXT_PROMOTE_WAIT).await;
        let owned = data.clone();
        let shared = shared.clone();
        data.control
            .submit_wait(move || {
                if owned.playback.intent.load(Ordering::Acquire) != intent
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
        if shared.loading.load_generation.load(Ordering::Acquire) != expected_load_generation {
            return Ok(ManualPromoteOutcome::Stale);
        }
        if gapless_generation_published(shared, request_id, None) {
            return Ok(ManualPromoteOutcome::Activated);
        }
        let (current_id, phase) = shared.preload_claim_snapshot();
        if current_id != request_id {
            return Ok(ManualPromoteOutcome::Stale);
        }
        match phase {
            crate::player::PreloadClaimPhase::InstalledNatural
            | crate::player::PreloadClaimPhase::InstalledManual
                if *receipt.borrow() == (request_id, OUTCOME_ACTIVATED) =>
            {
                return Ok(ManualPromoteOutcome::Activated);
            }
            crate::player::PreloadClaimPhase::Cancelled
            | crate::player::PreloadClaimPhase::Withdrawn => {
                return Ok(ManualPromoteOutcome::Abandoned);
            }
            _ => {}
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
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    let shared_state = {
        let player = data.player.lock();
        player.shared_state()
    };
    let state_response = {
        let player = data.player.lock();
        get_player_state(&player)
    };
    log::info!(
        "Promoted windowed preload for manual next: '{}' (entry {})",
        entry.source_path,
        entry.entry_id
    );
    finish_queue_entry_playback_start(data, &entry, true, state_response, shared_state, false)
}

pub(crate) fn gapless_generation_published(
    shared: &SharedState,
    generation: u64,
    expected_entry: Option<(&str, i64)>,
) -> bool {
    generation != 0
        && shared
            .preload
            .gapless_swap_preload_generation
            .load(Ordering::Acquire)
            == generation
        && shared
            .preload
            .gapless_published_generation
            .load(Ordering::Acquire)
            == generation
        && expected_entry.is_none_or(|(path, entry_id)| {
            shared.current_queue_entry_id() == Some(entry_id)
                && shared.current_track_path.read().as_deref() == Some(path)
        })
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
    let Some(load_publication) = shared.lock_load_publication(load_generation) else {
        return Ok(GaplessPublication::NotReady);
    };
    let publication = shared.preload.preload_publication.lock();
    let already_committed =
        || gapless_generation_published(shared, preload_generation, expected_entry);
    if !shared.preload.gapless_swap_pending.load(Ordering::Acquire) {
        return Ok(if already_committed() {
            GaplessPublication::AlreadyCommitted
        } else {
            GaplessPublication::NotReady
        });
    }
    if shared.loading.load_generation.load(Ordering::Acquire) != load_generation
        || shared.preload.preload_generation.load(Ordering::Acquire) != preload_generation
    {
        return Ok(GaplessPublication::NotReady);
    }
    let (claim_generation, phase) = shared.preload_claim_snapshot();
    if claim_generation != preload_generation
        || !matches!(
            phase,
            crate::player::PreloadClaimPhase::InstalledNatural
                | crate::player::PreloadClaimPhase::InstalledManual
        )
        || *shared.preload.manual_promote_receipt.borrow()
            != (preload_generation, OUTCOME_ACTIVATED)
    {
        return Ok(GaplessPublication::NotReady);
    }
    let next_path = shared.preload.pending_file_path.read().clone();
    let next_entry_id = shared.pending_queue_entry_id();
    if expected_entry.is_some_and(|(path, entry_id)| {
        next_path.as_deref() != Some(path) || next_entry_id != Some(entry_id)
    }) {
        return Ok(GaplessPublication::NotReady);
    }
    let Some(next_path) = next_path else {
        return Ok(GaplessPublication::NotReady);
    };
    if !shared.claim_gapless_publication(preload_generation) {
        return Ok(if already_committed() {
            GaplessPublication::AlreadyCommitted
        } else {
            GaplessPublication::NotReady
        });
    }
    let _ = shared.preload.pending_file_path.write().take();

    data.playback.intent.fetch_add(1, Ordering::AcqRel);
    let previous_entry_id = shared.current_queue_entry_id();
    let next_entry_id = shared.take_pending_queue_entry_id();
    if let Some(metadata) = shared.pending_metadata.write().take() {
        *shared.track_metadata.write() = metadata;
    }
    *shared.current_cached_loudness.write() = shared.pending_cached_loudness.write().take();
    *shared.file_path.write() = Some(next_path.clone());
    *shared.current_track_path.write() = Some(next_path);
    shared.set_current_queue_entry_id(next_entry_id);

    let mut status_error = None;
    if let Some(entry_id) = previous_entry_id {
        if let Err(error) = data
            .app_db
            .mark_queue_entry_status("active", entry_id, "played")
        {
            status_error = Some(error);
        }
    }
    if let Some(entry_id) = next_entry_id {
        if let Err(error) = data.app_db.mark_queue_entry_playing("active", entry_id) {
            status_error.get_or_insert(error);
        }
    }
    sync_queue_snapshot_from_shared(data, shared);
    shared.complete_gapless_publication(preload_generation);
    emit_queue_updated_from_shared(shared);
    if let Some(error) = status_error {
        return Err(AppError::Failed(error));
    }
    drop(publication);
    drop(load_publication);
    if phase == crate::player::PreloadClaimPhase::InstalledManual {
        if let Some(entry_id) = next_entry_id {
            if let Some(entry) = data.app_db.queue_entry_by_id("active", entry_id)? {
                finish_promoted_queue_entry_for_playback(data, entry).map_err(AppError::Failed)?;
            }
        }
    }
    Ok(GaplessPublication::Committed)
}

#[derive(Debug)]
pub(crate) enum ManualNextCommit {
    Preloaded(PlaybackSnapshot),
    ColdLoaded(PlaybackSnapshot),
}

/// Commit manual Next after its asynchronous preload and promote waits.
///
/// All decisions that can publish, withdraw, or replace a pending transition
/// live on the ordered control lane in this operation.
pub(crate) fn commit_manual_next_for_playback(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    intent: u64,
    load_generation: u64,
    promote_outcome: ManualPromoteOutcome,
) -> Result<ManualNextCommit, AppError> {
    let shared = &data.player_shared;
    let current_intent = data.playback.intent.load(Ordering::Acquire);
    let swap_generation = shared
        .preload
        .gapless_swap_preload_generation
        .load(Ordering::Acquire);
    let already_published = gapless_generation_published(
        shared,
        swap_generation,
        Some((&entry.source_path, entry.entry_id)),
    );
    if already_published {
        if shared.loading.load_generation.load(Ordering::Acquire) != load_generation {
            return Err(AppError::Conflict(
                "Playback changed after the next track was committed".into(),
            ));
        }
        let snapshot = get_player_state(&data.player.lock());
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

    let (_, phase) = shared.preload_claim_snapshot();
    if promote_outcome == ManualPromoteOutcome::Activated
        || matches!(
            phase,
            crate::player::PreloadClaimPhase::InstalledNatural
                | crate::player::PreloadClaimPhase::InstalledManual
        )
    {
        let phase_generation = shared
            .preload
            .gapless_swap_preload_generation
            .load(Ordering::Acquire);
        match publish_gapless_swap_for_playback(
            data,
            shared,
            load_generation,
            phase_generation,
            Some((&current.source_path, current.entry_id)),
        )? {
            GaplessPublication::Committed | GaplessPublication::AlreadyCommitted => {
                let raw = get_player_state(&data.player.lock());
                let snapshot = enrich_player_state(data, raw);
                return Ok(ManualNextCommit::Preloaded(snapshot));
            }
            GaplessPublication::NotReady => {}
        }
    }

    let (claim_generation, phase) = shared.preload_claim_snapshot();
    match phase {
        crate::player::PreloadClaimPhase::ClaimedNatural
        | crate::player::PreloadClaimPhase::ClaimedManual
        | crate::player::PreloadClaimPhase::SwappedNatural
        | crate::player::PreloadClaimPhase::SwappedManual
        | crate::player::PreloadClaimPhase::InstalledNatural
        | crate::player::PreloadClaimPhase::InstalledManual => {
            return Err(AppError::Conflict(
                "Gapless transition is already claimed; refusing a duplicate cold load".into(),
            ));
        }
        crate::player::PreloadClaimPhase::Staged | crate::player::PreloadClaimPhase::Armed => {
            if !shared.cancel_manual_promote(claim_generation) {
                return Err(AppError::Conflict(
                    "Gapless transition won the cancellation race; refusing a cold load".into(),
                ));
            }
            data.player.lock().cancel_preload();
        }
        crate::player::PreloadClaimPhase::Idle
        | crate::player::PreloadClaimPhase::Cancelled
        | crate::player::PreloadClaimPhase::Withdrawn => {}
    }

    load_queue_entry_for_playback(data, current, true)
        .map(|(snapshot, _)| ManualNextCommit::ColdLoaded(snapshot))
        .map_err(|error| AppError::Failed(format!("Failed to play next queue entry: {error}")))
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
    mut state_response: PlaybackSnapshot,
    shared_state: Arc<SharedState>,
    publish_queue_identity: bool,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    data.playback
        .queue_load_autoplay
        .store(autoplay, Ordering::Release);
    if publish_queue_identity {
        shared_state.set_current_queue_entry_id(Some(entry.entry_id));
        state_response.current_queue_entry_id = Some(entry.entry_id);
    } else if shared_state.current_queue_entry_id() != Some(entry.entry_id) {
        return Err("Promoted queue entry was not published".into());
    }
    let state_response = enrich_player_state(data, state_response);

    let media_id = data.app_db.record_media_stub(&entry.source_path);
    if let Err(e) = &media_id {
        log::warn!(
            "Failed to ensure media item for queued '{}': {}",
            entry.source_path,
            e
        );
    }
    let snapshot = playback_runtime_snapshot_from_state(&state_response);

    super::lifecycle::finish_replaced_session(data, &snapshot)?;

    let session_status = if state_response.is_paused {
        "paused"
    } else if autoplay {
        "playing"
    } else {
        "loaded"
    };
    let session_id =
        data.app_db
            .start_playback_session(&entry.source_path, session_status, &snapshot)?;
    *data.playback.active_session_id.lock() = Some(session_id);
    begin_ncm_scrobble_session(
        data,
        session_id,
        &entry.source_path,
        state_response.is_playing && !state_response.is_loading,
    );
    let payload = serde_json::json!({
        "media_id": media_id.ok(),
        "kind": if autoplay { "queue_autoplay" } else { "queue_load" },
        "entry_id": entry.entry_id
    });
    append_playback_history_and_emit(
        data,
        &shared_state,
        Some(session_id),
        &entry.source_path,
        "load_requested",
        snapshot.position_secs,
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
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    crate::application::ncm::radio::exit(data);
    let resolved = resolve_media_source(&data.app_db, path, source_key)?;
    load_resolved_media_source_for_playback(data, resolved, autoplay, history_kind)
}

pub(crate) fn load_public_path_for_playback(
    data: &Arc<AppState>,
    path: &str,
    autoplay: bool,
    history_kind: &'static str,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    if history_kind != "personal_fm" {
        crate::application::ncm::radio::exit(data);
    }
    let resolved = match resolve_cue_media_source(&data.app_db, path)? {
        Some(cue) => cue,
        None => resolve_public_media_source(path)?,
    };
    load_resolved_media_source_for_playback(data, resolved, autoplay, history_kind)
}

fn load_resolved_media_source_for_playback(
    data: &Arc<AppState>,
    resolved: ResolvedMediaSource,
    autoplay: bool,
    history_kind: &'static str,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    data.playback.intent.fetch_add(1, Ordering::AcqRel);
    let path = resolved.path;
    let identity_path = resolved.identity_path;

    let (state_response, shared_state) = {
        let mut player = data.player.lock();
        player.load_with_source_identity_and_range(
            &path,
            &identity_path,
            &resolved.access,
            resolved.cue_range_ticks,
            autoplay,
        )?;
        (get_player_state(&player), player.shared_state())
    };
    let state_response = enrich_player_state(data, state_response);

    let media_id = data.app_db.record_media_stub(&identity_path);
    if let Err(e) = &media_id {
        log::warn!("Failed to ensure media item for '{}': {}", identity_path, e);
    }
    let snapshot = playback_runtime_snapshot_from_state(&state_response);

    super::lifecycle::finish_replaced_session(data, &snapshot)?;

    match data.app_db.start_playback_session(
        &identity_path,
        if autoplay { "playing" } else { "loaded" },
        &snapshot,
    ) {
        Ok(session_id) => {
            *data.playback.active_session_id.lock() = Some(session_id);
            begin_ncm_scrobble_session(
                data,
                session_id,
                &identity_path,
                state_response.is_playing && !state_response.is_loading,
            );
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
                snapshot.position_secs,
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
    fn released_manual_intent_returns_to_natural_claim() {
        let shared = SharedState::new();
        shared.state.store(PlayerState::Playing);
        let token = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        assert!(shared.arm_manual_promote(token));

        assert!(release_armed_manual_promote(&shared));
        assert_eq!(
            shared.preload_claim_snapshot().1,
            crate::player::PreloadClaimPhase::Staged
        );
        assert!(!shared
            .preload
            .streaming_promote_requested
            .load(Ordering::Acquire));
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
        assert_eq!(shared.claim_preload_for_activation(request_id), Some(true));
        shared
            .preload
            .gapless_swap_pending
            .store(true, Ordering::Release);
        assert!(shared.mark_preload_swapped(request_id, true));
        assert_eq!(shared.mark_preload_installed(request_id), Some(true));
        shared
            .preload
            .manual_promote_receipt
            .send_replace((request_id, OUTCOME_ACTIVATED));
        let receiver = shared.preload.manual_promote_receipt.subscribe();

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
        let receiver = shared.preload.manual_promote_receipt.subscribe();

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
        assert!(!shared
            .preload
            .streaming_promote_requested
            .load(Ordering::Acquire));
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
        assert_eq!(shared.claim_preload_for_activation(request_id), Some(true));
        shared
            .preload
            .gapless_swap_pending
            .store(true, Ordering::Release);
        assert!(shared.mark_preload_swapped(request_id, true));
        let receiver = shared.preload.manual_promote_receipt.subscribe();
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
        shared
            .preload
            .manual_promote_receipt
            .send_replace((request_id, OUTCOME_ACTIVATED));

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
        let receiver = shared.preload.manual_promote_receipt.subscribe();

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
