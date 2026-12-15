use crate::application::{
    lastfm_api::Scrobble, lastfm_integration::LastFmIntegration,
    playback::state_view::PlaybackSnapshot, state::AppState,
};
use std::{sync::Arc, time::Instant};

use super::lastfm_scrobble::{PlaybackUpdate, Session};

pub(crate) fn begin(data: &Arc<AppState>, session_id: i64, playback: &PlaybackSnapshot) {
    let settings = data.lastfm_settings.get();
    if !settings.enabled || (!settings.scrobble_enabled && !settings.now_playing_enabled) {
        return;
    }
    let Some(title) = playback.title.as_deref() else {
        return;
    };
    let Some(artist) = playback.artist.as_deref() else {
        return;
    };
    let session = Session::new(
        artist,
        title,
        playback.album.clone(),
        Some(playback.duration),
    );
    data.playback
        .lastfm_scrobble
        .lock()
        .insert(session_id, session);
    sync_for_session(
        data,
        session_id,
        playback.is_playing && !playback.is_loading,
    );
}

pub(crate) fn sync_from_shared(data: &Arc<AppState>, shared: &crate::player::SharedState) {
    let Some(session_id) = *data.playback.active_session_id.lock() else {
        return;
    };
    let audible = shared.state.load() == crate::player::PlayerState::Playing
        && !shared
            .loading
            .is_loading
            .load(std::sync::atomic::Ordering::Acquire);
    sync_for_session(data, session_id, audible);
}

fn sync_for_session(data: &Arc<AppState>, session_id: i64, audible: bool) {
    let now = Instant::now();
    let wall = super::now_epoch_secs().min(i64::MAX as u64) as i64;
    let updates = data
        .playback
        .lastfm_scrobble
        .lock()
        .get_mut(&session_id)
        .map(|session| session.sync(audible, now, wall))
        .unwrap_or_default();
    dispatch(data, session_id, updates);
}

pub(crate) fn finish(data: &Arc<AppState>, session_id: i64) {
    let updates = data
        .playback
        .lastfm_scrobble
        .lock()
        .remove(&session_id)
        .map(|mut session| session.finish(Instant::now()))
        .unwrap_or_default();
    dispatch(data, session_id, updates);
}

fn dispatch(data: &Arc<AppState>, session_id: i64, updates: Vec<PlaybackUpdate>) {
    let settings = data.lastfm_settings.get();
    if !settings.enabled {
        return;
    }
    let integration = Arc::clone(&data.lastfm);
    for update in updates {
        match update {
            PlaybackUpdate::Started(track) if settings.now_playing_enabled => {
                enqueue_now_playing(data, Arc::clone(&integration), track);
            }
            PlaybackUpdate::Scrobble(scrobble) if settings.scrobble_enabled => {
                enqueue_scrobble(data, Arc::clone(&integration), session_id, scrobble);
            }
            _ => {}
        }
    }
}

fn enqueue_now_playing(
    data: &AppState,
    integration: Arc<LastFmIntegration>,
    track: crate::application::lastfm_api::TrackMetadata,
) {
    if let Err(error) = data.lastfm_jobs.spawn(async move {
        if let Err(error) = integration.update_now_playing(&track).await {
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
    playback_session_id: i64,
    scrobble: Scrobble,
) {
    if let Err(error) = data.lastfm_jobs.spawn(async move {
        if let Err(error) = integration.scrobble(playback_session_id, &scrobble).await {
            log::debug!("Last.fm scrobble was not accepted: {error}");
        }
        Ok(())
    }) {
        log::debug!("Last.fm scrobble was not admitted: {error}");
    }
}
