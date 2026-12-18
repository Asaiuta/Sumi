use crate::application::{
    lastfm_api::Scrobble, lastfm_integration::LastFmIntegration,
    playback::state_view::PlaybackSnapshot, state::AppState,
};
use crate::decoder::TrackMetadata as DecoderTrackMetadata;
use crate::player::{PlayerState, SharedState};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

use super::lastfm_scrobble::{PlaybackUpdate, Session};

pub(crate) struct TrackedSession {
    session: Session,
    load_generation: u64,
    entry_id: Option<i64>,
    file_path: Option<String>,
}

impl TrackedSession {
    fn matches_track(&self, load_generation: u64, entry_id: Option<i64>, path: &str) -> bool {
        self.load_generation == load_generation
            && self.entry_id == entry_id
            && self.file_path.as_deref() == Some(path)
    }

    fn apply_metadata(&mut self, metadata: &DecoderTrackMetadata, duration_secs: f64) {
        self.session.update_metadata(
            metadata.artist.as_deref(),
            metadata.title.as_deref(),
            metadata.album.as_deref(),
            Some(duration_secs),
        );
    }
}

pub(crate) fn begin(data: &Arc<AppState>, session_id: i64, playback: &PlaybackSnapshot) {
    let settings = data.lastfm_settings.get();
    if !settings.enabled || (!settings.scrobble_enabled && !settings.now_playing_enabled) {
        return;
    }
    let Some(account_generation) = data.lastfm.connected_generation() else {
        return;
    };
    let load_generation = data
        .player_shared
        .loading
        .load_generation
        .load(Ordering::Acquire);
    let mut session = Session::new(account_generation);
    let (entry_id, file_path) = if playback.track_identity_pending {
        (None, None)
    } else {
        session.update_metadata(
            playback.artist.as_deref(),
            playback.title.as_deref(),
            playback.album.as_deref(),
            Some(playback.duration),
        );
        (playback.current_queue_entry_id, playback.file_path.clone())
    };
    data.playback.lastfm_scrobble.lock().insert(
        session_id,
        TrackedSession {
            session,
            load_generation,
            entry_id,
            file_path,
        },
    );
    sync_for_session(
        data,
        &data.player_shared,
        session_id,
        playback.is_playing && !playback.is_loading,
    );
}

pub(crate) fn sync_from_shared(data: &Arc<AppState>, shared: &SharedState) {
    let Some(session_id) = *data.playback.active_session_id.lock() else {
        return;
    };
    sync_for_session(data, shared, session_id, is_audible(shared));
}

/// Applies runtime/Lofty metadata published asynchronously for a track if it
/// still matches the active Last.fm session's playback and account identity.
pub(crate) fn apply_resolved_metadata(
    data: &Arc<AppState>,
    shared: &SharedState,
    load_generation: u64,
    entry_id: Option<i64>,
    path: &str,
    metadata: &DecoderTrackMetadata,
    duration_secs: f64,
) {
    let now = Instant::now();
    let wall = super::now_epoch_secs().min(i64::MAX as u64) as i64;
    let same_active_track = !shared.preload_swap_claimed()
        && shared.loading.load_generation.load(Ordering::Acquire) == load_generation
        && shared.current_queue_entry_id() == entry_id;
    let audible = same_active_track && is_audible(shared);
    let outcome = {
        let mut sessions = data.playback.lastfm_scrobble.lock();
        let Some((&session_id, _)) = sessions
            .iter()
            .find(|(_, tracked)| tracked.matches_track(load_generation, entry_id, path))
        else {
            return;
        };
        let account_generation = sessions[&session_id].session.account_generation();
        if data.lastfm.connected_generation() != Some(account_generation) {
            sessions.remove(&session_id);
            return;
        }
        let tracked = sessions.get_mut(&session_id).expect("session was matched");
        tracked.apply_metadata(metadata, duration_secs);
        (
            session_id,
            account_generation,
            tracked.session.sync(audible, now, wall),
        )
    };
    dispatch(data, outcome.0, outcome.1, outcome.2);
}

fn sync_for_session(data: &Arc<AppState>, shared: &SharedState, session_id: i64, audible: bool) {
    let now = Instant::now();
    let wall = super::now_epoch_secs().min(i64::MAX as u64) as i64;
    let lookup = {
        let mut sessions = data.playback.lastfm_scrobble.lock();
        let Some(tracked) = sessions.get_mut(&session_id) else {
            return;
        };
        let account_generation = tracked.session.account_generation();
        if data.lastfm.connected_generation() != Some(account_generation) {
            sessions.remove(&session_id);
            return;
        }
        if tracked.session.needs_metadata()
            && let Some(path) = tracked.file_path.clone()
        {
            Some((tracked.load_generation, tracked.entry_id, path))
        } else {
            let updates = tracked.session.sync(audible, now, wall);
            drop(sessions);
            dispatch(data, session_id, account_generation, updates);
            return;
        }
    };

    let captured = lookup
        .as_ref()
        .and_then(|(load_generation, entry_id, path)| {
            capture_matching_metadata(shared, *load_generation, *entry_id, path)
        });
    let outcome = {
        let mut sessions = data.playback.lastfm_scrobble.lock();
        let Some(tracked) = sessions.get_mut(&session_id) else {
            return;
        };
        let account_generation = tracked.session.account_generation();
        if data.lastfm.connected_generation() != Some(account_generation) {
            sessions.remove(&session_id);
            return;
        }
        if let Some((_, _, path)) = lookup.as_ref()
            && let Some((generation, entry_id, metadata, duration_secs)) = captured.as_ref()
            && tracked.matches_track(*generation, *entry_id, path)
        {
            tracked.apply_metadata(metadata, *duration_secs);
        }
        (account_generation, tracked.session.sync(audible, now, wall))
    };
    dispatch(data, session_id, outcome.0, outcome.1);
}

pub(crate) fn finish(data: &Arc<AppState>, session_id: i64) {
    let Some(mut tracked) = data.playback.lastfm_scrobble.lock().remove(&session_id) else {
        return;
    };
    let account_generation = tracked.session.account_generation();
    if data.lastfm.connected_generation() != Some(account_generation) {
        return;
    }
    if tracked.session.needs_metadata()
        && let Some(path) = tracked.file_path.as_deref()
        && let Some((_, _, metadata, duration_secs)) = capture_matching_metadata(
            &data.player_shared,
            tracked.load_generation,
            tracked.entry_id,
            path,
        )
    {
        tracked.apply_metadata(&metadata, duration_secs);
    }
    let updates = tracked.session.finish(Instant::now());
    dispatch(data, session_id, account_generation, updates);
}

fn is_audible(shared: &SharedState) -> bool {
    shared.state.load() == PlayerState::Playing
        && !shared.loading.is_loading.load(Ordering::Acquire)
}

fn capture_matching_metadata(
    shared: &SharedState,
    load_generation: u64,
    entry_id: Option<i64>,
    path: &str,
) -> Option<(u64, Option<i64>, DecoderTrackMetadata, f64)> {
    if shared.preload_swap_claimed() {
        return None;
    }
    shared
        .capture_track_metadata(path)
        .filter(|captured| captured.generation == load_generation && captured.entry_id == entry_id)
        .map(|captured| {
            (
                captured.generation,
                captured.entry_id,
                captured.metadata,
                captured.duration_secs,
            )
        })
}

fn dispatch(
    data: &Arc<AppState>,
    session_id: i64,
    account_generation: u64,
    updates: Vec<PlaybackUpdate>,
) {
    if updates.is_empty() {
        return;
    }
    let settings = data.lastfm_settings.get();
    if !settings.enabled {
        return;
    }
    let integration = Arc::clone(&data.lastfm);
    for update in updates {
        match update {
            PlaybackUpdate::Started(track) if settings.now_playing_enabled => {
                enqueue_now_playing(data, Arc::clone(&integration), account_generation, track);
            }
            PlaybackUpdate::Scrobble(scrobble) if settings.scrobble_enabled => {
                enqueue_scrobble(
                    data,
                    Arc::clone(&integration),
                    account_generation,
                    session_id,
                    scrobble,
                );
            }
            _ => {}
        }
    }
}

fn enqueue_now_playing(
    data: &AppState,
    integration: Arc<LastFmIntegration>,
    account_generation: u64,
    track: crate::application::lastfm_api::TrackMetadata,
) {
    if let Err(error) = data.lastfm_jobs.spawn(async move {
        if let Err(error) = integration
            .update_now_playing(account_generation, &track)
            .await
        {
            log::debug!("Last.fm now-playing update was not accepted: {error}");
        }
        Ok(())
    }) {
        log::debug!("Last.fm now-playing update was not admitted: {error}");
    }
}

fn enqueue_scrobble(
    data: &AppState,
    integration: Arc<LastFmIntegration>,
    account_generation: u64,
    playback_session_id: i64,
    scrobble: Scrobble,
) {
    if let Err(error) = data.lastfm_jobs.spawn(async move {
        if let Err(error) = integration
            .scrobble(account_generation, playback_session_id, &scrobble)
            .await
        {
            log::debug!("Last.fm scrobble was not accepted: {error}");
        }
        Ok(())
    }) {
        log::debug!("Last.fm scrobble was not admitted: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{
        lastfm_settings::LastFmSettings,
        state_view::{capture_player_state, enrich_player_state},
        test_support::playback_test_state,
    };
    use std::time::Duration;

    fn enable_lastfm(data: &AppState) {
        data.lastfm_settings
            .change(
                |settings| {
                    *settings = LastFmSettings {
                        enabled: true,
                        scrobble_enabled: true,
                        now_playing_enabled: true,
                        love_sync_enabled: false,
                    };
                    Ok(())
                },
                |_| {},
            )
            .unwrap();
        data.lastfm.set_scrobbling_enabled(true);
    }

    fn snapshot_for(data: &AppState) -> PlaybackSnapshot {
        let raw = capture_player_state(&data.player.lock());
        enrich_player_state(data, raw)
    }

    #[tokio::test]
    async fn late_metadata_scrobbles_matching_local_session_and_ignores_stale_generation() {
        let (data, temp_dir) = playback_test_state("lastfm-late-metadata");
        enable_lastfm(&data);
        data.lastfm.set_test_connected_session("alice", "alice-key");

        let shared = Arc::clone(&data.player_shared);
        let path = "D:/music/unindexed.flac";
        shared.loading.load_generation.store(5, Ordering::Release);
        shared.loading.is_loading.store(true, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        shared.test_track_identity().file_path = Some(path.into());
        shared.test_track_identity().current_path = Some(path.into());

        let snapshot = snapshot_for(&data);
        assert!(snapshot.title.is_none());
        assert!(snapshot.artist.is_none());
        begin(&data, 101, &snapshot);
        assert!(data.playback.lastfm_scrobble.lock().contains_key(&101));

        shared.loading.is_loading.store(false, Ordering::Release);
        {
            let mut sessions = data.playback.lastfm_scrobble.lock();
            sessions
                .get_mut(&101)
                .unwrap()
                .session
                .add_test_accumulated(Duration::from_secs(60), 1_700_000_000);
        }

        // Stale generation metadata must not attach to session 101.
        let stale = DecoderTrackMetadata {
            artist: Some("Wrong Artist".into()),
            title: Some("Wrong Track".into()),
            ..Default::default()
        };
        apply_resolved_metadata(&data, &shared, 4, None, path, &stale, 100.0);
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        assert!(data.lastfm.test_outbox_entries().is_empty());
        assert!(
            data.playback
                .lastfm_scrobble
                .lock()
                .get(&101)
                .unwrap()
                .session
                .needs_metadata()
        );

        // Matching generation metadata arrives late from decoder/Lofty.
        let enriched = DecoderTrackMetadata {
            artist: Some("Local Artist".into()),
            title: Some("Local Track".into()),
            album: Some("Local Album".into()),
            ..Default::default()
        };
        apply_resolved_metadata(&data, &shared, 5, None, path, &enriched, 100.0);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while data.lastfm.test_outbox_entries().is_empty() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "late metadata scrobble was not written to the outbox"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let entries = data.lastfm.test_outbox_entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "alice");
        assert_eq!(entries[0].1, 101);
        assert_eq!(entries[0].2.track.artist, "Local Artist");
        assert_eq!(entries[0].2.track.track, "Local Track");
        assert_eq!(entries[0].2.track.album.as_deref(), Some("Local Album"));
        assert_eq!(entries[0].2.timestamp, 1_700_000_000);

        data.lastfm_jobs.drain().await.unwrap();
        drop(data);
        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[tokio::test]
    async fn account_switch_or_authorizing_start_does_not_credit_new_account() {
        let (data, temp_dir) = playback_test_state("lastfm-account-switch");
        enable_lastfm(&data);
        let shared = Arc::clone(&data.player_shared);
        let path = "D:/music/song.flac";
        shared.loading.load_generation.store(2, Ordering::Release);
        shared.state.store(PlayerState::Playing);
        {
            let mut identity = shared.test_track_identity();
            identity.file_path = Some(path.into());
            identity.current_path = Some(path.into());
            identity.metadata.artist = Some("Artist".into());
            identity.metadata.title = Some("Track".into());
        }

        // Disconnected or authorizing playback does not start a session.
        begin(&data, 200, &snapshot_for(&data));
        assert!(data.playback.lastfm_scrobble.lock().is_empty());
        data.lastfm.set_test_authorizing();
        begin(&data, 201, &snapshot_for(&data));
        assert!(data.playback.lastfm_scrobble.lock().is_empty());

        // Start under alice, then switch to bob before finishing.
        data.lastfm.set_test_connected_session("alice", "alice-key");
        begin(&data, 202, &snapshot_for(&data));
        data.playback
            .lastfm_scrobble
            .lock()
            .get_mut(&202)
            .unwrap()
            .session
            .add_test_accumulated(Duration::from_secs(240), 1_700_000_000);

        data.lastfm.set_test_connected_session("bob", "bob-key");
        finish(&data, 202);
        assert!(data.playback.lastfm_scrobble.lock().is_empty());

        // Even an already-started session dropped during sync after switch is discarded.
        begin(&data, 203, &snapshot_for(&data));
        data.playback
            .lastfm_scrobble
            .lock()
            .get_mut(&203)
            .unwrap()
            .session
            .add_test_accumulated(Duration::from_secs(240), 1_700_000_000);
        *data.playback.active_session_id.lock() = Some(203);
        data.lastfm.set_test_connected_session("carol", "carol-key");
        sync_from_shared(&data, &shared);
        assert!(data.playback.lastfm_scrobble.lock().is_empty());

        // Switching accounts after spawning a scrobble job but before it runs also drops it.
        begin(&data, 204, &snapshot_for(&data));
        data.playback
            .lastfm_scrobble
            .lock()
            .get_mut(&204)
            .unwrap()
            .session
            .add_test_accumulated(Duration::from_secs(240), 1_700_000_000);
        finish(&data, 204);
        data.lastfm.set_test_connected_session("dave", "dave-key");

        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(data.lastfm.test_outbox_entries().is_empty());
        data.lastfm_jobs.drain().await.unwrap();

        drop(data);
        let _ = std::fs::remove_dir_all(temp_dir);
    }
}
