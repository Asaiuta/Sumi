use crate::{
    TrackId,
    application::{
        AppError,
        lyrics::{self, LyricLine, OnlineLyricFormat},
    },
    track_metadata::ProviderTrackMetadata,
};
use base64::Engine;
use reqwest::Client;
use serde_json::Value;
use std::time::{Duration, Instant};
use sumi_kugou_api::lyrics as kugou;
use sumi_qq_api as qq;

#[cfg(test)]
mod tests;

pub struct CatalogLyricsRequest {
    pub track_id: TrackId,
    pub metadata: Option<ProviderTrackMetadata>,
    pub title: String,
    pub artist: Option<String>,
    pub duration_secs: Option<f64>,
    pub format_order: Vec<OnlineLyricFormat>,
}

#[derive(Debug)]
pub struct ResolvedCatalogLyrics {
    pub lines: Vec<LyricLine>,
    pub format: OnlineLyricFormat,
    pub instrumental: bool,
}

pub(crate) async fn resolve(
    client: &Client,
    request: &CatalogLyricsRequest,
    deadline: Instant,
) -> Result<ResolvedCatalogLyrics, AppError> {
    if request
        .metadata
        .as_ref()
        .is_some_and(|m| !m.matches_track(request.track_id))
    {
        return Err(AppError::InvalidInput(
            "Lyric metadata belongs to another provider".into(),
        ));
    }
    match request.track_id {
        TrackId::Ncm(_) => Err(AppError::InvalidInput(
            "NCM lyrics must use the NCM lyrics service".into(),
        )),
        TrackId::Qq(mid) => {
            let mid = std::str::from_utf8(&mid).expect("QQ track IDs are validated ASCII");
            fetch_qq_lyric(
                client,
                mid,
                deadline,
                qq::lyrics::ENDPOINT,
                qq::NATIVE_ENDPOINT,
            )
            .await
        }
        TrackId::Kugou(hash) => {
            fetch_kugou_lyric(
                client,
                &hash,
                request,
                kugou::SEARCH_ENDPOINT,
                kugou::DOWNLOAD_ENDPOINT,
            )
            .await
        }
    }
}

async fn fetch_qq_lyric(
    client: &Client,
    mid: &str,
    deadline: Instant,
    endpoint: &str,
    translation_endpoint: &str,
) -> Result<ResolvedCatalogLyrics, AppError> {
    let primary = qq::lyrics::fetch(client, endpoint, mid).await?;
    let remaining = deadline.saturating_duration_since(Instant::now());
    let budget = remaining
        .saturating_sub(Duration::from_millis(250))
        .min(Duration::from_secs(2));
    let translation = if primary.can_supplement && !budget.is_zero() {
        match tokio::time::timeout(
            budget,
            qq::lyric_translation(client, translation_endpoint, mid),
        )
        .await
        {
            Ok(Ok(text)) => text,
            Ok(Err(_)) | Err(_) => None,
        }
    } else {
        primary.translation
    };
    let lines = lyrics::read_translated_lrc(&primary.main, translation.as_deref())
        .map_err(AppError::Failed)?;
    if lyrics::is_instrumental_placeholder(&lines) {
        return Ok(ResolvedCatalogLyrics {
            lines: Vec::new(),
            format: OnlineLyricFormat::Lrc,
            instrumental: true,
        });
    }
    Ok(ResolvedCatalogLyrics {
        lines,
        format: OnlineLyricFormat::Lrc,
        instrumental: false,
    })
}

async fn fetch_kugou_lyric(
    client: &Client,
    hash: &[u8; 16],
    request: &CatalogLyricsRequest,
    search_endpoint: &str,
    download_endpoint: &str,
) -> Result<ResolvedCatalogLyrics, AppError> {
    let title = if request.title.trim().is_empty() {
        request.artist.as_deref().unwrap_or_default()
    } else {
        &request.title
    };
    let candidates =
        kugou::search_candidates(client, search_endpoint, hash, title, request.duration_secs)
            .await?;
    let order = &request.format_order;
    let prefer_krc =
        OnlineLyricFormat::Krc.priority_in(order) < OnlineLyricFormat::Lrc.priority_in(order);
    let mut last_error = None;
    for candidate in candidates.iter().take(3) {
        if prefer_krc {
            match kugou::download(client, download_endpoint, candidate, "krc").await {
                Ok(payload) => {
                    if let Some(lyrics) = parse_kugou_lyric(&payload)? {
                        return Ok(lyrics);
                    }
                }
                Err(error) => {
                    let app_error = AppError::from(error);
                    if matches!(
                        app_error,
                        AppError::Unauthorized(_) | AppError::RateLimited(_)
                    ) {
                        return Err(app_error);
                    }
                    last_error = Some(app_error);
                }
            }
        }
        match kugou::download(client, download_endpoint, candidate, "lrc").await {
            Ok(payload) => {
                if let Some(lyrics) = parse_kugou_lyric(&payload)? {
                    return Ok(lyrics);
                }
            }
            Err(error) => {
                let app_error = AppError::from(error);
                if matches!(
                    app_error,
                    AppError::Unauthorized(_) | AppError::RateLimited(_)
                ) {
                    return Err(app_error);
                }
                last_error = Some(app_error);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| AppError::NotFound("Kugou returned no timed lyrics".into())))
}

fn parse_kugou_lyric(payload: &Value) -> Result<Option<ResolvedCatalogLyrics>, AppError> {
    let Some(encoded) = payload["content"].as_str().filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return Ok(None);
    };
    let (format, text) = match payload["fmt"].as_str() {
        Some("krc") if bytes.starts_with(b"krc1") => {
            (OnlineLyricFormat::Krc, lyrics::krc::decode(&bytes).ok())
        }
        Some("krc") => (OnlineLyricFormat::Krc, String::from_utf8(bytes).ok()),
        Some("lrc") => (OnlineLyricFormat::Lrc, String::from_utf8(bytes).ok()),
        _ => return Ok(None),
    };
    let Some(text) = text else { return Ok(None) };
    let source = if format == OnlineLyricFormat::Krc {
        "krc"
    } else {
        "lrc"
    };
    let lines = lyrics::read_lyric_lines_from_source(&text, source).map_err(AppError::Failed)?;
    if lines.is_empty() {
        return Ok(None);
    }
    if lyrics::is_instrumental_placeholder(&lines) {
        return Ok(Some(ResolvedCatalogLyrics {
            lines: Vec::new(),
            format,
            instrumental: true,
        }));
    }
    Ok(Some(ResolvedCatalogLyrics {
        lines,
        format,
        instrumental: false,
    }))
}
