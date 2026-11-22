mod capture;

use super::{http, resolution, signature, AppError, NcmService, RequestContext};
use crate::application::jobs::{Cancellation, Ticket};
use base64::Engine;
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering},
        Arc, OnceLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_CAPTURE_SAMPLES: usize = 16_000 * 8;
const MIN_RECOGNITION_SAMPLES: usize = 16_000 * 3;
const CAPTURE_SECONDS: Duration = Duration::from_secs(8);
const SHAZAM_TIMEOUT: Duration = Duration::from_secs(10);
const SHAZAM_ENDPOINT: &str = "https://amp.shazam.com/discovery/v5/en/US/android/-/tag";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureSource {
    System,
    Microphone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RecognitionPhase {
    Capturing,
    Fingerprinting,
    Matching,
}

#[derive(Clone)]
pub struct CaptureControl {
    canceled: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
    phase: Arc<AtomicU8>,
    request_cancel: Cancellation,
}

impl CaptureControl {
    pub fn cancel(&self) {
        self.canceled.store(true, Ordering::Release);
        self.request_cancel.cancel();
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Acquire))
    }

    pub fn phase(&self) -> RecognitionPhase {
        match self.phase.load(Ordering::Acquire) {
            1 => RecognitionPhase::Fingerprinting,
            2 => RecognitionPhase::Matching,
            _ => RecognitionPhase::Capturing,
        }
    }

    fn set_phase(&self, phase: RecognitionPhase) {
        self.phase.store(phase as u8, Ordering::Release);
    }
}

pub struct CaptureSession {
    pub control: CaptureControl,
    pub ticket: Ticket<Vec<i16>>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecognitionResult {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub cover_url: Option<String>,
    pub song_id: Option<crate::TrackId>,
}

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

struct ShazamMatch {
    title: String,
    artist: String,
    album: Option<String>,
    cover_url: Option<String>,
}

impl NcmService {
    pub fn begin_recognition_capture(
        &self,
        source: CaptureSource,
    ) -> Result<CaptureSession, AppError> {
        let state = self.0.state()?;
        let canceled = Arc::new(AtomicBool::new(false));
        let level = Arc::new(AtomicU32::new(0.0_f32.to_bits()));
        let phase = Arc::new(AtomicU8::new(RecognitionPhase::Capturing as u8));
        let worker_canceled = canceled.clone();
        let worker_level = level.clone();
        let ticket = state.online.jobs.spawn_blocking(move |shutdown| {
            capture::capture_pcm(source, worker_canceled, worker_level, shutdown)
        })?;
        Ok(CaptureSession {
            control: CaptureControl {
                canceled,
                level,
                phase,
                request_cancel: Cancellation::default(),
            },
            ticket,
        })
    }

    pub fn recognize(
        &self,
        samples: Vec<i16>,
        control: CaptureControl,
    ) -> Result<Ticket<Vec<RecognitionResult>>, AppError> {
        validate_samples(&samples)?;
        let cancellation = control.request_cancel.clone();
        self.perform_cancellable(cancellation, move |context| async move {
            let sample_count = samples.len();
            let fingerprint_control = control.clone();
            let fingerprint = context.state.online.jobs.spawn_blocking(move |shutdown| {
                fingerprint_control.set_phase(RecognitionPhase::Fingerprinting);
                let signature =
                    signature::generate_cancellable(&samples, &fingerprint_control.canceled)
                        .ok_or_else(|| {
                            if fingerprint_control.canceled.load(Ordering::Acquire) {
                                AppError::Cancelled
                            } else {
                                AppError::NotFound("No identifiable audio was captured".into())
                            }
                        })?;
                shutdown.check()?;
                Ok(signature)
            })?;
            let signature = fingerprint.result().await?;
            control.set_phase(RecognitionPhase::Matching);
            recognize_signature(&context, signature, sample_count).await
        })
    }
}

fn validate_samples(samples: &[i16]) -> Result<(), AppError> {
    if !(MIN_RECOGNITION_SAMPLES..=MAX_CAPTURE_SAMPLES).contains(&samples.len()) {
        return Err(AppError::InvalidInput(
            "Recognition input must contain between 3 and 8 seconds of 16 kHz mono PCM".into(),
        ));
    }
    Ok(())
}

async fn recognize_signature(
    context: &RequestContext,
    signature: Vec<u8>,
    sample_count: usize,
) -> Result<Vec<RecognitionResult>, AppError> {
    let Some(matched) = shazam_match(&signature, sample_count).await? else {
        return Ok(Vec::new());
    };
    let song_id = match resolution::search_ncm_song_for_metadata(
        context,
        &matched.title,
        Some(&matched.artist),
        20,
    )
    .await
    {
        Ok(song_id) => song_id,
        Err(error) => {
            log::warn!("NCM mapping for recognized track failed: {error}");
            None
        }
    };
    Ok(vec![RecognitionResult {
        title: matched.title,
        artist: matched.artist,
        album: matched.album,
        cover_url: matched.cover_url,
        song_id,
    }])
}

async fn shazam_match(
    signature: &[u8],
    sample_count: usize,
) -> Result<Option<ShazamMatch>, AppError> {
    shazam_match_at(SHAZAM_ENDPOINT, signature, sample_count).await
}

async fn shazam_match_at(
    endpoint: &str,
    signature: &[u8],
    sample_count: usize,
) -> Result<Option<ShazamMatch>, AppError> {
    let body = shazam_request_body(signature, sample_count);
    let url = format!("{endpoint}/{}/{}", request_id(), request_id());
    let response = shazam_client()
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

fn parse_shazam_track(track: Option<ShazamTrack>) -> Result<Option<ShazamMatch>, AppError> {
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
    Ok(Some(ShazamMatch {
        title: title.to_owned(),
        artist: artist.to_owned(),
        album,
        cover_url: track.images.and_then(|images| images.coverart),
    }))
}

fn shazam_client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(Client::new)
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
    use super::{
        parse_shazam_track, shazam_match_at, shazam_request_body, validate_samples, CaptureControl,
        RecognitionPhase, MAX_CAPTURE_SAMPLES, MIN_RECOGNITION_SAMPLES,
    };
    use crate::application::test_support::serve_http_once;
    use crate::application::AppError;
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
        let matched = shazam_match_at(&endpoint, &[1, 2, 3], 48_000)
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
            shazam_match_at(&endpoint, &[1, 2, 3], 48_000).await,
            Err(AppError::RateLimited(_))
        ));
        let _ = server.join().unwrap();
    }

    #[tokio::test]
    async fn no_match_and_malformed_track_have_distinct_results() {
        let (endpoint, server) = serve_http_once(200, "{\"track\":null}");
        assert!(shazam_match_at(&endpoint, &[1], 48_000)
            .await
            .unwrap()
            .is_none());
        let _ = server.join().unwrap();

        let (endpoint, server) = serve_http_once(200, "{\"track\":{\"subtitle\":\"Artist\"}}");
        assert!(matches!(
            shazam_match_at(&endpoint, &[1], 48_000).await,
            Err(AppError::Upstream(_))
        ));
        let _ = server.join().unwrap();
    }

    #[tokio::test]
    async fn server_errors_are_reported_without_parsing_an_error_body() {
        let (endpoint, server) = serve_http_once(503, "not-json");
        assert!(matches!(
            shazam_match_at(&endpoint, &[1], 48_000).await,
            Err(AppError::Upstream(message)) if message.contains("503")
        ));
        let _ = server.join().unwrap();
    }

    #[test]
    fn cancellation_control_carries_phase_and_interrupts_the_request() {
        let control = CaptureControl {
            canceled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            level: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0.0_f32.to_bits())),
            phase: std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0)),
            request_cancel: crate::application::jobs::Cancellation::default(),
        };
        assert_eq!(control.phase(), RecognitionPhase::Capturing);
        control.set_phase(RecognitionPhase::Matching);
        assert_eq!(control.phase(), RecognitionPhase::Matching);
        control.cancel();
        assert!(control.request_cancel.is_cancelled());
        assert!(control.canceled.load(std::sync::atomic::Ordering::Acquire));
    }

    #[test]
    fn recognition_window_is_bounded_to_eight_seconds_and_at_least_three() {
        assert_eq!(MAX_CAPTURE_SAMPLES, 128_000);
        assert_eq!(MIN_RECOGNITION_SAMPLES, 48_000);
        assert_eq!(super::SHAZAM_TIMEOUT, std::time::Duration::from_secs(10));
        assert!(validate_samples(&vec![0; 47_999]).is_err());
        assert!(validate_samples(&vec![0; 48_000]).is_ok());
        assert!(validate_samples(&vec![0; 128_000]).is_ok());
        assert!(validate_samples(&vec![0; 128_001]).is_err());
    }
}
