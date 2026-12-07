//! Shazam request encoding and response interpretation; no account context.
use crate::application::{AppError, providers::http};
use base64::Engine;
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::json;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SHAZAM_TIMEOUT: Duration = Duration::from_secs(10);
const SHAZAM_ENDPOINT: &str = "https://amp.shazam.com/discovery/v5/en/US/android/-/tag";

#[derive(Deserialize)]
struct ShazamEnvelope {
    track: Option<ShazamTrack>,
}

#[derive(Deserialize)]
struct ShazamTrack {
    title: Option<String>,
    subtitle: Option<String>,
    images: Option<ShazamImages>,
    sections: Option<Vec<ShazamSection>>,
}

#[derive(Deserialize)]
struct ShazamImages {
    coverart: Option<String>,
}

#[derive(Deserialize)]
struct ShazamSection {
    metadata: Option<Vec<ShazamMetadata>>,
}

#[derive(Deserialize)]
struct ShazamMetadata {
    title: Option<String>,
    text: Option<String>,
}

pub(super) struct Match {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub cover_url: Option<String>,
}

pub(super) async fn identify(
    signature: &[u8],
    sample_count: usize,
) -> Result<Option<Match>, AppError> {
    shazam_match_at(
        http::http_client(),
        SHAZAM_ENDPOINT,
        signature,
        sample_count,
    )
    .await
}

async fn shazam_match_at(
    client: &Client,
    endpoint: &str,
    signature: &[u8],
    sample_count: usize,
) -> Result<Option<Match>, AppError> {
    let body = shazam_request_body(signature, sample_count);
    let url = format!("{endpoint}/{}/{}", request_id(), request_id());
    let response = client
        .post(url)
        .query(&[
            ("sync", "true"),
            ("webv3", "true"),
            ("sampling", "true"),
            ("connected", ""),
            ("shazamapiversion", "v3"),
            ("sharehub", "true"),
            ("video", "v3"),
        ])
        .header("Content-Language", "en_US")
        .timeout(SHAZAM_TIMEOUT)
        .json(&body)
        .send()
        .await
        .map_err(|error| {
            AppError::Upstream(format!("Shazam recognition request failed: {error}"))
        })?;
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        return Err(AppError::RateLimited(
            "Shazam recognition rate limited".into(),
        ));
    }
    let payload = http::decode_json::<ShazamEnvelope>(response, "Shazam recognition").await?;
    parse_shazam_track(payload.track)
}

fn shazam_request_body(signature: &[u8], sample_count: usize) -> serde_json::Value {
    let encoded = base64::engine::general_purpose::STANDARD.encode(signature);
    json!({
        "signature": {
            "uri": format!("data:audio/vnd.shazam.sig;base64,{encoded}"),
            "samplems": sample_count.saturating_mul(1000) / 16_000,
        },
        "timestamp": SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
        "context": {},
        "geolocation": {},
    })
}

fn parse_shazam_track(track: Option<ShazamTrack>) -> Result<Option<Match>, AppError> {
    let Some(track) = track else {
        return Ok(None);
    };
    let title = track
        .title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::Upstream("Shazam response is missing a title".into()))?;
    let artist = track
        .subtitle
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::Upstream("Shazam response is missing an artist".into()))?;
    let album = track
        .sections
        .into_iter()
        .flatten()
        .flat_map(|section| section.metadata.into_iter().flatten())
        .find(|metadata| metadata.title.as_deref() == Some("Album"))
        .and_then(|metadata| metadata.text)
        .filter(|value| !value.trim().is_empty());
    Ok(Some(Match {
        title: title.to_owned(),
        artist: artist.to_owned(),
        album,
        cover_url: track.images.and_then(|images| images.coverart),
    }))
}

fn request_id() -> String {
    let id = hex::encode_upper(rand::random::<[u8; 16]>());
    format!(
        "{}-{}-{}-{}-{}",
        &id[..8],
        &id[8..12],
        &id[12..16],
        &id[16..20],
        &id[20..]
    )
}

#[cfg(test)]
mod tests {
    use super::{parse_shazam_track, shazam_match_at, shazam_request_body};
    use crate::application::AppError;
    use crate::application::test_support::serve_http_once;
    use serde_json::json;

    #[test]
    fn request_body_contains_only_the_signature_and_sample_duration() {
        let body = shazam_request_body(&[1, 2, 3], 128_000);
        assert_eq!(
            body["signature"]["uri"],
            "data:audio/vnd.shazam.sig;base64,AQID"
        );
        assert_eq!(body["signature"]["samplems"], 8_000);
        assert!(body.get("audio").is_none());
        assert!(body.get("cookie").is_none());
    }

    #[test]
    fn parses_track_metadata_and_treats_missing_track_as_no_match() {
        let track = serde_json::from_value(json!({
            "title": "Dreaming Again",
            "subtitle": "Aurora",
            "images": {"coverart": "https://img.example/cover.jpg"},
            "sections": [{"metadata": [{"title": "Album", "text": "Night Sky"}]}]
        }))
        .unwrap();
        let matched = parse_shazam_track(Some(track)).unwrap().unwrap();
        assert_eq!(matched.title, "Dreaming Again");
        assert_eq!(matched.artist, "Aurora");
        assert_eq!(matched.album.as_deref(), Some("Night Sky"));
        assert_eq!(
            matched.cover_url.as_deref(),
            Some("https://img.example/cover.jpg")
        );
        assert!(parse_shazam_track(None).unwrap().is_none());
    }

    #[tokio::test]
    async fn recognition_posts_the_signature_without_cookies() {
        let response = r#"{"track":{"title":"Dreaming Again","subtitle":"Aurora"}}"#;
        let (endpoint, server) = serve_http_once(200, response);
        let matched = shazam_match_at(
            &reqwest::Client::builder().no_proxy().build().unwrap(),
            &endpoint,
            &[1, 2, 3],
            48_000,
        )
        .await
        .unwrap()
        .unwrap();
        let request = String::from_utf8(server.join().unwrap()).unwrap();
        assert!(request.starts_with("POST /fixture/"));
        assert!(!request.to_ascii_lowercase().contains("\r\ncookie:"));
        assert!(request.contains("data:audio/vnd.shazam.sig;base64,AQID"));
        assert_eq!(matched.title, "Dreaming Again");
    }

    #[tokio::test]
    async fn rate_limit_is_preserved_as_a_typed_error() {
        let (endpoint, server) = serve_http_once(429, "{}");
        assert!(matches!(
            shazam_match_at(
                &reqwest::Client::builder().no_proxy().build().unwrap(),
                &endpoint,
                &[1, 2, 3],
                48_000
            )
            .await,
            Err(AppError::RateLimited(_))
        ));
        let _ = server.join().unwrap();
    }

    #[tokio::test]
    async fn no_match_and_malformed_track_have_distinct_results() {
        let (endpoint, server) = serve_http_once(200, "{\"track\":null}");
        assert!(
            shazam_match_at(
                &reqwest::Client::builder().no_proxy().build().unwrap(),
                &endpoint,
                &[1],
                48_000
            )
            .await
            .unwrap()
            .is_none()
        );
        let _ = server.join().unwrap();

        let (endpoint, server) = serve_http_once(200, "{\"track\":{\"subtitle\":\"Artist\"}}");
        assert!(matches!(
            shazam_match_at(
                &reqwest::Client::builder().no_proxy().build().unwrap(),
                &endpoint,
                &[1],
                48_000
            )
            .await,
            Err(AppError::Upstream(_))
        ));
        let _ = server.join().unwrap();
    }

    #[tokio::test]
    async fn server_errors_are_reported_without_parsing_an_error_body() {
        let (endpoint, server) = serve_http_once(503, "not-json");
        assert!(matches!(
            shazam_match_at(&reqwest::Client::builder().no_proxy().build().unwrap(), &endpoint, &[1], 48_000).await,
            Err(AppError::Upstream(message)) if message.contains("503")
        ));
        let _ = server.join().unwrap();
    }
}
