use super::{native_operations::checked, ncm_id, parsers::*, types::*, AppError, RequestContext};
use crate::application::{changes::Domain, lyrics};
use ncm_api_rs::{NcmError, Query};

mod resolve;
pub(super) use resolve::resolve;

async fn persist_resolved_track(
    context: &RequestContext,
    track: &ResolvedNcmTrack,
    requested_level: &str,
) -> Result<(), AppError> {
    let track = track.clone();
    let cache_tier = track
        .actual_level
        .clone()
        .unwrap_or_else(|| requested_level.to_string());
    context
        .commit(move |state| {
            if let Err(error) = state.app_db.record_external_media_metadata(
                &track.stream_url,
                track.title.as_deref(),
                track.artist.as_deref(),
                track.album.as_deref(),
                track.duration_secs,
                track.cover_url.as_deref(),
            ) {
                log::warn!(
                    "Failed to persist NCM metadata for song {}: {error}",
                    track.song_id
                );
            }
            if let Err(error) = state.app_db.record_online_track_source(
                &track.stream_url,
                track.song_id,
                Some(&track.source_page_url),
            ) {
                log::warn!(
                    "Failed to persist NCM source for song {}: {error}",
                    track.song_id
                );
            }
            state.changes.publish(&[Domain::Catalog]);
            if is_remote_url(&track.stream_url) {
                state.online.ncm_audio_cache.spawn_download(
                    &state.online.cache_jobs,
                    track.song_id,
                    cache_tier,
                    track.stream_url,
                );
            }
            Ok(())
        })
        .await
}

/// Fetches and parses the `song/url/v1` response for a single quality tier.
async fn fetch_ncm_url_info(
    data: &RequestContext,
    song_id: u64,
    level: &str,
    cookie: Option<&str>,
) -> Result<Option<NcmUrlInfo>, NcmError> {
    let mut query = Query::new()
        .param("id", &song_id.to_string())
        .param("level", level);
    if let Some(cookie) = cookie {
        query.cookie = Some(cookie.to_string());
    }
    let response = data.client.song_url_v1(&query).await?;
    Ok(read_song_url_rich(&response.body))
}

/// Accepts a resolved URL only when it is playable and either non-trial or
/// trials are explicitly allowed by the caller.
fn accept_ncm_url(info: Option<NcmUrlInfo>, allow_trial: bool) -> Option<NcmUrlInfo> {
    let info = info?;
    if info.url.is_some() && (!info.is_trial || allow_trial) {
        Some(info)
    } else {
        None
    }
}

/// Whether a resolved stream source is a remote URL (vs a local cache file path).
fn is_remote_url(stream_url: &str) -> bool {
    let lower = stream_url.trim_start().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Fetches song detail metadata (title/artist/album/cover), tolerating upstream
/// failures by returning the default (empty) detail.
async fn fetch_ncm_detail(
    data: &RequestContext,
    song_id: u64,
    cookie: Option<&str>,
) -> NcmTrackDetail {
    let mut query = Query::new().param("ids", &song_id.to_string());
    if let Some(cookie) = cookie {
        query.cookie = Some(cookie.to_string());
    }
    match data.client.song_detail(&query).await {
        Ok(response) => read_song_detail(&response.body, song_id).unwrap_or_default(),
        Err(err) => {
            log::warn!("NCM resolve track {} detail -> ERROR: {}", song_id, err);
            NcmTrackDetail::default()
        }
    }
}

fn needs_track_detail(request: &ResolveNcmTrackRequest) -> bool {
    [&request.title, &request.artist, &request.album]
        .into_iter()
        .any(|value| value.as_deref().is_none_or(|text| text.trim().is_empty()))
}

pub(super) async fn resolve_ncm_track_supplement(
    data: &RequestContext,
    body: ResolveNcmTrackSupplementRequest,
) -> Result<ResolvedNcmTrackSupplement, AppError> {
    let request = body;
    let ncm = ncm_id(request.song_id)?;

    let cookie = data.cookie.clone();
    let mut detail_query = Query::new().param("ids", &ncm.to_string());
    let mut dynamic_cover_query = Query::new().param("id", &ncm.to_string());
    if let Some(cookie) = cookie.as_deref() {
        detail_query.cookie = Some(cookie.to_string());
        dynamic_cover_query.cookie = Some(cookie.to_string());
    }

    let start = std::time::Instant::now();
    let dynamic_cover_enabled = request.dynamic_cover.unwrap_or(false);
    let dynamic_cover_future = async {
        if dynamic_cover_enabled {
            Some(data.client.song_dynamic_cover(&dynamic_cover_query).await)
        } else {
            None
        }
    };
    let (detail_result, dynamic_cover_result) =
        tokio::join!(data.client.song_detail(&detail_query), dynamic_cover_future);

    let (detail, detail_error) = match detail_result {
        Ok(response) => (read_song_detail(&response.body, ncm), None),
        Err(err) => {
            let message = err.to_string();
            log::warn!(
                "NCM supplement track {} detail -> ERROR: {} ({:.1?})",
                request.song_id,
                message,
                start.elapsed()
            );
            (None, Some(message))
        }
    };
    let detail = detail.unwrap_or_default();
    let (dynamic_cover_url, dynamic_cover_error) = match dynamic_cover_result {
        Some(Ok(response)) => (read_song_dynamic_cover_url(&response.body), None),
        Some(Err(err)) => {
            let message = err.to_string();
            log::warn!(
                "NCM supplement track {} dynamic cover -> ERROR: {} ({:.1?})",
                request.song_id,
                message,
                start.elapsed()
            );
            (None, Some(message))
        }
        None => (None, None),
    };

    log::info!(
        "NCM supplement track {} -> OK ({:.1?})",
        request.song_id,
        start.elapsed()
    );

    Ok(ResolvedNcmTrackSupplement {
        song_id: request.song_id,
        title: detail.title,
        alias: detail.alias,
        artist: detail.artist,
        artists: detail.artists,
        album: detail.album,
        album_id: detail.album_id,
        cover_url: detail.cover_url,
        dynamic_cover_url,
        detail_error,
        dynamic_cover_error,
    })
}

pub(super) async fn resolve_ncm_track_lyrics(
    data: &RequestContext,
    body: ResolveNcmTrackLyricsRequest,
) -> Result<ResolvedNcmTrackLyrics, AppError> {
    let request = body;
    let ncm = ncm_id(request.song_id)?;

    let cookie = data.cookie.clone();
    let mut lyrics_query = Query::new().param("id", &ncm.to_string());
    if let Some(cookie) = cookie.as_deref() {
        lyrics_query.cookie = Some(cookie.to_string());
    }

    let start = std::time::Instant::now();
    match data.client.lyric_new(&lyrics_query).await {
        Ok(response) => {
            let lyrics =
                lyrics::read_lyric_lines_from_payload(&response.body).map_err(AppError::Failed)?;
            log::info!(
                "NCM lyrics track {} -> OK ({:.1?})",
                request.song_id,
                start.elapsed()
            );
            Ok(ResolvedNcmTrackLyrics {
                song_id: request.song_id,
                lyrics,
            })
        }
        Err(err) => {
            log::warn!(
                "NCM lyrics track {} -> ERROR: {} ({:.1?})",
                request.song_id,
                err,
                start.elapsed()
            );
            Err(err.into())
        }
    }
}

pub(super) async fn search_ncm_song_for_metadata(
    data: &RequestContext,
    title: &str,
    artist: Option<&str>,
    limit: usize,
) -> Result<Option<crate::TrackId>, AppError> {
    let title = title.trim();
    if title.is_empty() {
        return Ok(None);
    }
    let artist = artist.map(str::trim).filter(|value| !value.is_empty());
    let keywords = match artist {
        Some(artist) => format!("{title} {artist}"),
        None => title.to_string(),
    };

    let mut search_query = Query::new()
        .param("keywords", &keywords)
        .param("type", "1")
        .param("limit", &limit.to_string());
    super::inject_active_ncm_cookie(data, &mut search_query);
    let payload = checked(data.client.search(&search_query).await?)?;
    Ok(pick_best_lyrics_match(
        &read_search_tracks(&payload),
        title,
        artist,
    ))
}

/// Search NCM by `title` and `artist`, then return the matched track's lyrics.
/// Used for local tracks without embedded or sidecar lyrics.
pub(super) async fn fetch_online_lyrics_for_metadata(
    data: &RequestContext,
    title: &str,
    artist: Option<&str>,
) -> Result<Vec<crate::application::lyrics::LyricLine>, AppError> {
    let song_id = match search_ncm_song_for_metadata(data, title, artist, 10).await {
        Ok(Some(song_id)) => song_id,
        Ok(None) => return Ok(Vec::new()),
        Err(error) => {
            log::warn!("Online lyric search for '{title}' -> ERROR: {error}");
            return Ok(Vec::new());
        }
    };

    let mut lyric_query = Query::new().param("id", &song_id.local());
    super::inject_active_ncm_cookie(data, &mut lyric_query);
    match data.client.lyric_new(&lyric_query).await {
        Ok(response) => crate::application::lyrics::read_lyric_lines_from_payload(&response.body)
            .map_err(AppError::Failed),
        Err(err) => {
            log::warn!("Online lyric fetch for song {song_id} -> ERROR: {err}");
            Ok(Vec::new())
        }
    }
}

/// Pick the NCM song id whose title/artist best match the local track. Scores an
/// exact title match highest, a partial title match next, and adds a point when
/// the artist also overlaps; falls back to the first usable result on a tie.
pub(super) fn pick_best_lyrics_match(
    tracks: &[NcmTrackSummary],
    title: &str,
    artist: Option<&str>,
) -> Option<crate::TrackId> {
    let matcher = MetadataMatch::new(title, artist);
    let mut best: Option<(i32, crate::TrackId)> = None;
    for track in tracks {
        let score = matcher.score(track.title.as_deref(), track.artist.as_deref());
        if best.is_none_or(|(best_score, _)| score > best_score) {
            best = Some((score, track.song_id));
        }
    }
    best.map(|(_, song_id)| song_id)
}

pub(super) struct MetadataMatch {
    title: String,
    artist: Option<String>,
}

impl MetadataMatch {
    pub(super) fn new(title: &str, artist: Option<&str>) -> Self {
        Self {
            title: title.to_lowercase(),
            artist: artist.map(str::to_lowercase),
        }
    }

    pub(super) fn score(
        &self,
        candidate_title: Option<&str>,
        candidate_artist: Option<&str>,
    ) -> i32 {
        let mut score = candidate_title.map_or(0, |candidate| {
            let candidate = candidate.to_lowercase();
            if candidate == self.title {
                4
            } else if candidate.contains(&self.title) || self.title.contains(&candidate) {
                2
            } else {
                0
            }
        });
        if let (Some(artist), Some(candidate_artist)) = (self.artist.as_deref(), candidate_artist) {
            let artist = artist.to_lowercase();
            let candidate_artist = candidate_artist.to_lowercase();
            if candidate_artist.contains(&artist) || artist.contains(&candidate_artist) {
                score += 1;
            }
        }
        score
    }
}

#[cfg(test)]
mod tests {
    use super::{is_remote_url, needs_track_detail};
    use crate::{application::ncm::types::ResolveNcmTrackRequest, TrackId};

    #[test]
    fn is_remote_url_distinguishes_urls_from_local_paths() {
        assert!(is_remote_url("https://m701.music.126.net/song.flac"));
        assert!(is_remote_url("http://example.com/x"));
        assert!(is_remote_url("HTTPS://EXAMPLE.COM/x"));
        assert!(!is_remote_url(r"D:\AI\cache\42_lossless.flac"));
        assert!(!is_remote_url("/home/user/cache/42_lossless.flac"));
        assert!(!is_remote_url(r"\\?\D:\cache\song.mp3"));
    }

    #[test]
    fn complete_cached_track_metadata_skips_detail_lookup() {
        let mut request = ResolveNcmTrackRequest {
            song_id: TrackId::Ncm(1),
            failed_source: None,
            level: None,
            source_page_url: String::new(),
            title: Some("Title".into()),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            duration_secs: Some(180.0),
            artwork_url: None,
        };
        assert!(!needs_track_detail(&request));
        request.album = Some("  ".into());
        assert!(needs_track_detail(&request));
    }
}
