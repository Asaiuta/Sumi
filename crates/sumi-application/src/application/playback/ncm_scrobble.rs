use crate::application::{
    online::NcmScrobbleMode,
    state::{AppState, NcmScrobbleSession},
    state_view::PlaybackSnapshot,
};
use crate::player::{PlayerState, SharedState};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use sumi_ncm_api::{NcmScrobbleReport, NcmScrobbleResourceKind, NcmScrobbleSourceKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReportAction {
    StartPlay,
    Play,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NcmScrobbleSource {
    id: u64,
    kind: NcmScrobbleSourceKind,
}

fn scrobble_source(song_id: u64, source_page_url: Option<&str>) -> NcmScrobbleSource {
    let track = || NcmScrobbleSource {
        id: song_id,
        kind: NcmScrobbleSourceKind::Track,
    };
    let Some(url) = source_page_url else {
        return track();
    };
    let Some((authority, path_and_query)) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .and_then(|value| value.split_once('/'))
    else {
        return track();
    };
    if !matches!(
        authority.to_ascii_lowercase().as_str(),
        "music.163.com" | "m.music.163.com" | "y.music.163.com"
    ) {
        return track();
    }
    let path = path_and_query
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    let path_kind = path.rsplit('/').next().unwrap_or_default();
    let kind = match path_kind {
        "playlist" => NcmScrobbleSourceKind::Playlist,
        "album" => NcmScrobbleSourceKind::Album,
        "artist" => NcmScrobbleSourceKind::Artist,
        "djradio" => NcmScrobbleSourceKind::Radio,
        _ => return track(),
    };
    let Some(id) = url
        .split_once('?')
        .map(|(_, query)| query)
        .and_then(|query| query.split('&').find_map(|pair| pair.strip_prefix("id=")))
        .and_then(|id| id.parse::<u64>().ok())
        .filter(|id| *id > 0)
    else {
        return track();
    };
    NcmScrobbleSource { id, kind }
}

fn reportable_played_seconds(accumulated: Duration) -> Option<u64> {
    let rounded = accumulated.as_secs_f64().round() as u64;
    (rounded > 0).then_some(rounded)
}

fn scrobble_account_matches(round_user_id: i64, active_user_id: Option<i64>) -> bool {
    active_user_id == Some(round_user_id)
}

fn active_cookie_for_account(data: &AppState, user_id: i64) -> Option<String> {
    let account = data.app_db.active_ncm_account().ok().flatten()?;
    (scrobble_account_matches(user_id, Some(account.user_id))
        && account.has_cookie
        && sumi_ncm_api::has_login_cookie(&account.cookie))
    .then_some(account.cookie)
}

pub(crate) fn begin_ncm_scrobble_session(
    data: &Arc<AppState>,
    session_id: i64,
    source_path: &str,
    playback: &PlaybackSnapshot,
) {
    let generation = data.playback.ncm_scrobble.lock().generation;
    let online_settings = data.online.online_settings.get();
    if !online_settings.ncm_scrobble_enabled {
        return;
    }
    let account = match data.app_db.active_ncm_account() {
        Ok(Some(account))
            if account.has_cookie && sumi_ncm_api::has_login_cookie(&account.cookie) =>
        {
            account
        }
        Ok(_) => return,
        Err(error) => {
            log::warn!("Failed to read NCM account for scrobble: {error}");
            return;
        }
    };
    let song_id = match data.app_db.online_track_source_for_path(source_path) {
        Ok(Some(track_source)) => match track_source.track_id.ncm() {
            Some(id) => id,
            None => return,
        },
        Ok(None) => return,
        Err(err) => {
            log::warn!("Failed to read NCM track source for scrobble: {}", err);
            return;
        }
    };

    let mut scrobble = data.playback.ncm_scrobble.lock();
    if scrobble.generation != generation {
        return;
    }
    let source = scrobble_source(song_id, playback.ncm_source_page_url.as_deref());
    scrobble.sessions.insert(
        session_id,
        NcmScrobbleSession {
            source_path: source_path.to_string(),
            song_id,
            account_user_id: account.user_id,
            mode: online_settings.ncm_scrobble_mode,
            started: false,
            duration_secs: if playback.duration.is_finite() {
                playback.duration.max(0.0).round() as u64
            } else {
                0
            },
            bitrate: playback
                .stream_quality
                .and_then(|quality| match quality {
                    crate::stream_quality::StreamQuality::Ncm(quality) => {
                        Some(ncm_quality_bitrate(quality))
                    }
                    _ => None,
                })
                .unwrap_or(320),
            level: playback
                .stream_quality
                .and_then(|quality| match quality {
                    crate::stream_quality::StreamQuality::Ncm(quality) => {
                        Some(quality.code().to_owned())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| "exhigh".to_owned()),
            source_id: source.id,
            source_type: source.kind,
            accumulated: Duration::ZERO,
            segment_started_at: None,
        },
    );
    drop(scrobble);
    if playback.is_playing && !playback.is_loading {
        start_ncm_scrobble_segment(data, session_id);
    }
}

fn ncm_quality_bitrate(quality: crate::stream_quality::NcmQuality) -> u32 {
    use crate::stream_quality::NcmQuality;
    match quality {
        NcmQuality::Standard => 128,
        NcmQuality::Higher => 192,
        NcmQuality::Exhigh => 320,
        NcmQuality::Lossless | NcmQuality::Hires => 999,
        NcmQuality::Jyeffect | NcmQuality::Sky | NcmQuality::Jymaster => 320,
    }
}

pub(crate) fn start_ncm_scrobble_segment(data: &Arc<AppState>, session_id: i64) {
    let (session, generation) = {
        let mut state = data.playback.ncm_scrobble.lock();
        let Some(session) = state.sessions.get_mut(&session_id) else {
            return;
        };
        if session.segment_started_at.is_some() {
            return;
        }
        session.segment_started_at = Some(Instant::now());
        if session.started {
            return;
        }
        session.started = true;
        (session.clone(), state.generation)
    };
    if session.mode == NcmScrobbleMode::Legacy {
        enqueue_ncm_scrobble(data, session, generation, ReportAction::StartPlay);
    }
}

pub(crate) fn stop_ncm_scrobble_segment(data: &Arc<AppState>, session_id: i64) {
    let mut state = data.playback.ncm_scrobble.lock();
    if let Some(session) = state.sessions.get_mut(&session_id) {
        stop_ncm_scrobble_segment_inner(session);
    }
}

pub(crate) fn sync_ncm_scrobble_segment_from_shared(
    data: &Arc<AppState>,
    shared_state: &Arc<SharedState>,
) {
    let Some(session_id) = *data.playback.active_session_id.lock() else {
        return;
    };
    let is_audible_playback = shared_state.state.load() == PlayerState::Playing
        && !shared_state.loading.is_loading.load(Ordering::Acquire);
    if is_audible_playback {
        start_ncm_scrobble_segment(data, session_id);
    } else {
        stop_ncm_scrobble_segment(data, session_id);
    }
}

pub(crate) fn finish_ncm_scrobble_session(data: &Arc<AppState>, session_id: i64, reason: &str) {
    let (finished, generation) = {
        let mut state = data.playback.ncm_scrobble.lock();
        let Some(mut session) = state.sessions.remove(&session_id) else {
            return;
        };
        stop_ncm_scrobble_segment_inner(&mut session);
        (session, state.generation)
    };

    if reportable_played_seconds(finished.accumulated).is_none() {
        log::debug!(
            "Skipping NCM scrobble for song {} after {}s ({})",
            finished.song_id,
            0,
            reason
        );
        return;
    }
    if !finished.started {
        return;
    }

    enqueue_ncm_scrobble(data, finished, generation, ReportAction::Play);
}

fn report_for_session(session: &NcmScrobbleSession, played_seconds: u64) -> NcmScrobbleReport {
    NcmScrobbleReport {
        resource_id: session.song_id,
        resource_kind: NcmScrobbleResourceKind::Song,
        played_seconds,
        total_seconds: if session.duration_secs == 0 {
            played_seconds
        } else {
            session.duration_secs
        },
        source_id: session.source_id,
        source_kind: session.source_type,
        bitrate: session.bitrate,
        level: session.level.clone(),
        fee: 0,
    }
}

fn enqueue_ncm_scrobble(
    data: &Arc<AppState>,
    session: NcmScrobbleSession,
    generation: u64,
    action: ReportAction,
) {
    let app_state = Arc::clone(data);
    let song_id = session.song_id;
    let mode = session.mode;
    let jobs = &data.playback.ncm_scrobble_jobs;
    let closing = jobs.cancellation();
    if let Err(error) = jobs.spawn_drain(async move {
        let deadline = match mode {
            NcmScrobbleMode::Legacy => Duration::from_secs(12),
            // NCBL submits two files, each with up to three 15-second network
            // attempts and bounded backoff.
            NcmScrobbleMode::Ncbl => Duration::from_secs(95),
        };
        // The owner drains these jobs after stopping playback. Give already accepted
        // reports a short grace period within the runtime's 15-second shutdown limit.
        let result = tokio::select! {
            result = tokio::time::timeout(deadline, submit_ncm_scrobble(app_state, session, action, generation)) => result,
            _ = async {
                closing.cancelled().await;
                tokio::time::sleep(Duration::from_secs(4)).await;
            } => {
                log::warn!("NCM scrobble for song {song_id} timed out during shutdown");
                return Ok(());
            }
        };
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log::warn!("NCM scrobble for song {song_id} failed: {error}"),
            Err(_) => {
                log::warn!("NCM scrobble for song {song_id} exceeded its request deadline")
            }
        }
        Ok(())
    }) {
        log::warn!("NCM scrobble for song {song_id} was not admitted: {error}");
    }
}

fn stop_ncm_scrobble_segment_inner(session: &mut NcmScrobbleSession) {
    if let Some(started_at) = session.segment_started_at.take() {
        session.accumulated += started_at.elapsed();
    }
}

async fn submit_ncm_scrobble(
    data: Arc<AppState>,
    session: NcmScrobbleSession,
    action: ReportAction,
    generation: u64,
) -> Result<(), crate::application::AppError> {
    let song_id = session.song_id;
    let listen_secs = reportable_played_seconds(session.accumulated);
    if data.playback.ncm_scrobble.lock().generation != generation {
        return Ok(());
    }
    let Some(cookie) = active_cookie_for_account(&data, session.account_user_id) else {
        log::debug!(
            "Skipping NCM scrobble for song {} because its playback account is no longer active",
            song_id
        );
        return Ok(());
    };
    #[cfg(test)]
    {
        // Application tests stop at the transport boundary, after both account
        // and generation checks. Never submit fixture plays to the provider.
        let _ = cookie;
        data.playback
            .ncm_scrobble
            .lock()
            .reports
            .push((session.mode, song_id, listen_secs));
    }
    #[cfg(not(test))]
    send_report(
        &data.online.ncm_client,
        &cookie,
        &session,
        action,
        listen_secs,
    )
    .await?;
    if action == ReportAction::Play
        && let Some(listen_secs) = listen_secs
        && let Err(err) = data
            .app_db
            .mark_online_track_scrobbled(&session.source_path, listen_secs)
    {
        log::warn!(
            "Failed to mark NCM song {} scrobbled after submit: {}",
            song_id,
            err
        );
    }
    log::info!(
        "NCM scrobble song {} after {}s ({})",
        song_id,
        listen_secs.unwrap_or_default(),
        match action {
            ReportAction::StartPlay => "startPlay",
            ReportAction::Play => "play",
        }
    );
    Ok(())
}

#[cfg(not(test))]
async fn send_report(
    client: &sumi_ncm_api::NcmApiClient,
    cookie: &str,
    session: &NcmScrobbleSession,
    action: ReportAction,
    listen_secs: Option<u64>,
) -> Result<(), sumi_ncm_api::NcmApiError> {
    match (session.mode, action) {
        (NcmScrobbleMode::Legacy, ReportAction::StartPlay) => {
            client
                .scrobble_start(cookie, session.song_id, NcmScrobbleResourceKind::Song)
                .await?;
        }
        (mode, ReportAction::Play) => {
            let Some(listen_secs) = listen_secs else {
                return Ok(());
            };
            let report = report_for_session(session, listen_secs);
            match mode {
                NcmScrobbleMode::Legacy => client.scrobble_legacy(cookie, &report).await?,
                NcmScrobbleMode::Ncbl => client.scrobble_ncbl(cookie, &report).await?,
            };
        }
        (NcmScrobbleMode::Ncbl, ReportAction::StartPlay) => return Ok(()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        NcmScrobbleSource, report_for_session, reportable_played_seconds, scrobble_account_matches,
        scrobble_source, stop_ncm_scrobble_segment_inner,
    };
    use crate::application::{online::NcmScrobbleMode, state::NcmScrobbleSession};
    use std::time::{Duration, Instant};
    use sumi_ncm_api::NcmScrobbleSourceKind;

    #[test]
    fn stop_segment_accumulates_elapsed_time_once() {
        let mut session = NcmScrobbleSession {
            source_path: "ncm://track".to_string(),
            song_id: 42,
            account_user_id: 7,
            mode: NcmScrobbleMode::Legacy,
            started: true,
            duration_secs: 180,
            bitrate: 320,
            level: "exhigh".to_owned(),
            source_id: 42,
            source_type: NcmScrobbleSourceKind::Track,
            accumulated: Duration::from_secs(5),
            segment_started_at: Some(Instant::now() - Duration::from_secs(2)),
        };

        stop_ncm_scrobble_segment_inner(&mut session);
        let after_first_stop = session.accumulated;
        stop_ncm_scrobble_segment_inner(&mut session);

        assert!(after_first_stop >= Duration::from_secs(7));
        assert_eq!(session.accumulated, after_first_stop);
        assert!(session.segment_started_at.is_none());
    }

    #[test]
    fn settles_any_positive_rounded_play_time() {
        assert_eq!(reportable_played_seconds(Duration::ZERO), None);
        assert_eq!(reportable_played_seconds(Duration::from_millis(400)), None);
        assert_eq!(
            reportable_played_seconds(Duration::from_millis(600)),
            Some(1)
        );
        assert_eq!(reportable_played_seconds(Duration::from_secs(30)), Some(30));
    }

    #[test]
    fn captured_session_projects_to_a_typed_report() {
        let session = NcmScrobbleSession {
            source_path: "ncm://track".to_string(),
            song_id: 42,
            account_user_id: 7,
            mode: NcmScrobbleMode::Ncbl,
            started: true,
            duration_secs: 180,
            bitrate: 999,
            level: "lossless".to_owned(),
            source_id: 700,
            source_type: NcmScrobbleSourceKind::Playlist,
            accumulated: Duration::from_secs(25),
            segment_started_at: None,
        };

        let report = report_for_session(&session, 25);
        assert_eq!(report.resource_id, 42);
        assert_eq!(report.played_seconds, 25);
        assert_eq!(report.total_seconds, 180);
        assert_eq!(report.source_id, 700);
        assert_eq!(report.source_kind, NcmScrobbleSourceKind::Playlist);
        assert_eq!(report.bitrate, 999);
        assert_eq!(report.level, "lossless");
    }

    #[test]
    fn scrobble_round_does_not_transfer_to_a_different_active_account() {
        assert!(scrobble_account_matches(7, Some(7)));
        assert!(!scrobble_account_matches(7, Some(8)));
        assert!(!scrobble_account_matches(7, None));
    }

    #[test]
    fn source_context_uses_only_known_ncm_collection_urls() {
        assert_eq!(
            scrobble_source(42, Some("https://music.163.com/playlist?id=700")),
            NcmScrobbleSource {
                id: 700,
                kind: NcmScrobbleSourceKind::Playlist,
            }
        );
        assert_eq!(
            scrobble_source(42, Some("https://music.163.com/album?id=701")),
            NcmScrobbleSource {
                id: 701,
                kind: NcmScrobbleSourceKind::Album,
            }
        );
        assert_eq!(
            scrobble_source(42, Some("https://music.163.com/artist?id=702")),
            NcmScrobbleSource {
                id: 702,
                kind: NcmScrobbleSourceKind::Artist,
            }
        );
        assert_eq!(
            scrobble_source(42, Some("https://music.163.com/song?id=42")),
            NcmScrobbleSource {
                id: 42,
                kind: NcmScrobbleSourceKind::Track,
            }
        );
        assert_eq!(
            scrobble_source(42, Some("https://evil.example/playlist?id=700")),
            NcmScrobbleSource {
                id: 42,
                kind: NcmScrobbleSourceKind::Track,
            }
        );
    }
}
