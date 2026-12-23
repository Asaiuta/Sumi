//! Binary assets and lyrics consumed directly by native clients.
use super::{AppError, AppServices, changes::Domain, jobs::Ticket, lyrics::LyricLine};
use std::sync::Arc;
pub const MAX_LOCAL_LYRIC_DIRECTORIES: usize = 16;
pub(crate) mod library;
pub(in crate::application) mod local_cover;

mod local;
mod lyrics;
pub mod motion;
pub use super::lyrics::{LyricFormat, OnlineLyricFormat};
pub use lyrics::{LyricsRequestControl, LyricsUpdate};
pub(crate) mod remote;

pub(crate) fn remove_cached_matched_lyrics(path: &std::path::Path) -> std::io::Result<bool> {
    lyrics::remove_cached_matched_lyrics(path)
}

pub(crate) fn remove_cached_ttml_lyrics(path: &std::path::Path) -> std::io::Result<bool> {
    lyrics::remove_cached_ttml_lyrics(path)
}

pub(crate) fn cached_lyric_flags(path: &std::path::Path) -> std::io::Result<(bool, bool)> {
    lyrics::cached_lyric_flags(path)
}

#[derive(Clone, Debug)]
pub struct CoverArt {
    pub id: String,
    pub mime_type: String,
    pub bytes: Arc<[u8]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LyricProvider {
    Ncm,
    Qq,
    Kugou,
}

impl LyricProvider {
    pub const ALL: [Self; 3] = [Self::Ncm, Self::Qq, Self::Kugou];

    pub fn index(self) -> usize {
        match self {
            Self::Ncm => 0,
            Self::Qq => 1,
            Self::Kugou => 2,
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Ncm => "settings.lyric_provider_ncm",
            Self::Qq => "settings.lyric_provider_qq",
            Self::Kugou => "settings.lyric_provider_kugou",
        }
    }

    pub(crate) fn for_track(id: crate::TrackId) -> Self {
        match id {
            crate::TrackId::Ncm(_) => Self::Ncm,
            crate::TrackId::Qq(_) => Self::Qq,
            crate::TrackId::Kugou(_) => Self::Kugou,
        }
    }
}

#[derive(
    Clone, Copy, Debug, Default, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum LyricSourcePreference {
    /// Follow the track's own provider, then the configured fallback order.
    #[default]
    Auto,
    Ncm,
    Qq,
    Kugou,
    /// Restrict online resolution to the provider that owns the track.
    Track,
}

impl LyricSourcePreference {
    pub const ALL: [Self; 5] = [Self::Auto, Self::Qq, Self::Kugou, Self::Ncm, Self::Track];

    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|value| *value == self)
            .unwrap_or(0)
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    pub fn ordered_sources(
        self,
        configured: &[LyricProvider],
        track_provider: Option<LyricProvider>,
    ) -> Vec<LyricProvider> {
        let preferred = match self {
            Self::Auto | Self::Track => track_provider,
            Self::Ncm => Some(LyricProvider::Ncm),
            Self::Qq => Some(LyricProvider::Qq),
            Self::Kugou => Some(LyricProvider::Kugou),
        };
        if self == Self::Track {
            return preferred.into_iter().collect();
        }

        let mut result = Vec::with_capacity(LyricProvider::ALL.len());
        if let Some(preferred) = preferred {
            result.push(preferred);
        }
        for provider in configured.iter().copied() {
            if !result.contains(&provider) {
                result.push(provider);
            }
        }
        result
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricResolutionOptions {
    /// Upgrade an existing lyric only when an exact-ID online candidate has a
    /// strictly higher-ranked supported format and matches the displayed text.
    pub prefer_online: bool,
    /// Highest-priority online payload format first.
    pub format_order: Vec<OnlineLyricFormat>,
    /// Providers tried in order when resolving a track or searching by metadata.
    pub source_order: Vec<LyricProvider>,
    /// Preferred provider before the configurable fallback order.
    pub source_preference: LyricSourcePreference,
    /// Enable the optional AMLL TTML database lookup.
    pub amll_enabled: bool,
    /// Empty selects the official AMLL API; otherwise `%s` is required and `%p` is optional.
    pub amll_db_server: String,
}

impl Default for LyricResolutionOptions {
    fn default() -> Self {
        Self {
            prefer_online: true,
            format_order: OnlineLyricFormat::default_order(),
            source_order: LyricProvider::ALL.to_vec(),
            source_preference: LyricSourcePreference::Auto,
            amll_enabled: false,
            amll_db_server: String::new(),
        }
    }
}

impl LyricResolutionOptions {
    pub fn normalize(&mut self) {
        self.format_order = OnlineLyricFormat::complete_order(&self.format_order);
        let mut order = Vec::with_capacity(LyricProvider::ALL.len());
        for provider in self.source_order.iter().copied().chain(LyricProvider::ALL) {
            if !order.contains(&provider) {
                order.push(provider);
            }
        }
        self.source_order = order;
        self.amll_db_server = self.amll_db_server.trim().to_owned();
        if self.validate_amll_server().is_err() {
            self.amll_db_server.clear();
        }
    }

    pub fn validate_amll_server(&self) -> Result<(), String> {
        let template = self.amll_db_server.trim();
        if template.is_empty() {
            return Ok(());
        }
        let bytes = template.as_bytes();
        let mut ncm_id_count = 0;
        let mut platform_count = 0;
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] != b'%' {
                index += 1;
                continue;
            }
            match bytes.get(index + 1).copied() {
                Some(b's') => {
                    ncm_id_count += 1;
                    index += 2;
                }
                Some(b'p') => {
                    platform_count += 1;
                    index += 2;
                }
                Some(high) if high.is_ascii_hexdigit() => {
                    if !bytes.get(index + 2).is_some_and(u8::is_ascii_hexdigit) {
                        return Err("AMLL mirror URL contains an invalid percent escape".into());
                    }
                    index += 3;
                }
                _ => {
                    return Err("AMLL mirror template contains an unsupported % placeholder".into());
                }
            }
        }
        if ncm_id_count != 1 || platform_count > 1 {
            return Err("AMLL mirror template must contain exactly one %s placeholder and at most one %p placeholder".into());
        }
        let expanded = template.replace("%p", "ncm-lyrics").replace("%s", "12345");
        let url = reqwest::Url::parse(&expanded)
            .map_err(|error| format!("Invalid AMLL mirror URL: {error}"))?;
        crate::http_policy::validate_public_url(&url)
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentLyricsRequest {
    pub song_id: Option<crate::TrackId>,
    pub lyric_dirs: Vec<String>,
    #[serde(default)]
    pub options: LyricResolutionOptions,
}

#[derive(Clone, Debug, Default)]
pub struct CurrentLyrics {
    pub format: LyricFormat,
    pub lyrics: Arc<Vec<LyricLine>>,
    pub source: Option<String>,
}

#[derive(Clone)]
pub struct AssetService(AppServices);

impl AssetService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn refresh_local_lyrics(&self) -> Result<(), AppError> {
        self.0.state()?.lyric_library.invalidate();
        Ok(())
    }

    pub fn cover(&self, media_id: String) -> Result<Ticket<CoverArt>, AppError> {
        self.cover_for(CoverSource::Media(media_id))
    }

    pub fn track_cover(&self, track_key: i64) -> Result<Ticket<CoverArt>, AppError> {
        self.cover_for(CoverSource::LibraryTrack(track_key))
    }

    /// Fetches a public remote image under the application's artwork limits,
    /// reusing the bounded on-disk remote cover cache when present.
    pub fn remote_cover(&self, url: String) -> Result<Ticket<Option<CoverArt>>, AppError> {
        let state = self.0.state()?;
        let cancellation = state.online.jobs.cancellation();
        let client = state.network.clients.load_full().artwork.clone();
        let cache_dir = state
            .runtime_paths
            .cache_dir
            .join(super::cache::REMOTE_COVER_DIRECTORY);
        let epoch = state
            .online
            .cover_cache_epoch
            .load(std::sync::atomic::Ordering::Acquire);
        let write_state = state.clone();
        state.online.jobs.spawn(async move {
            remote::fetch_cached(
                &client,
                &url,
                remote::MAX_ARTWORK_BYTES,
                &cache_dir,
                write_state,
                epoch,
                &cancellation,
            )
            .await
        })
    }

    fn cover_for(&self, source: CoverSource) -> Result<Ticket<CoverArt>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.online.jobs.spawn_drain(async move {
            let read_state = owned.clone();
            let prepared = owned
                .db_jobs
                .spawn_blocking(move |cancel| {
                    cancel.check()?;
                    let media_id = match source {
                        CoverSource::Media(id) => id,
                        CoverSource::LibraryTrack(key) => read_state
                            .app_db
                            .media_id_for_track_key(key)
                            .map_err(AppError::Database)?
                            .ok_or_else(|| AppError::NotFound("Library track not found".into()))?,
                    };
                    if let Some((record, bytes)) = read_state
                        .app_db
                        .get_cover_art_for_media(&media_id)
                        .map_err(AppError::Database)?
                    {
                        return Ok(PreparedCover::Ready(CoverArt {
                            id: record.cover_art_id,
                            mime_type: record
                                .mime_type
                                .unwrap_or_else(|| "application/octet-stream".into()),
                            bytes: bytes.into(),
                        }));
                    }
                    if let Some((mime_type, bytes)) =
                        local::runtime_cover_art_for_media(&read_state, &media_id)
                    {
                        return Ok(PreparedCover::Ready(CoverArt {
                            id: format!("{media_id}:runtime-cover"),
                            mime_type,
                            bytes: bytes.into(),
                        }));
                    }
                    let path = read_state
                        .app_db
                        .source_path_for_media_id(&media_id)
                        .map_err(AppError::Database)?
                        .ok_or_else(|| AppError::NotFound("Cover art not found".into()))?;
                    if crate::source_policy::looks_like_http_url(&path) {
                        return Err(AppError::NotFound("Cover art not found".into()));
                    }
                    let (mime_type, bytes, metadata, duration_secs) =
                        local::resolve_local_cover_bytes(
                            &path,
                            read_state.library_scans.cover_max_bytes(),
                        )
                        .ok_or_else(|| AppError::NotFound("Cover art not found".into()))?;
                    cancel.check()?;
                    Ok(PreparedCover::Local {
                        media_id: media_id.clone(),
                        path,
                        metadata: Box::new(metadata),
                        duration_secs,
                        cover: CoverArt {
                            id: format!("{media_id}:local-cover"),
                            mime_type,
                            bytes: bytes.into(),
                        },
                    })
                })?
                .result()
                .await?;
            match prepared {
                PreparedCover::Ready(cover) => Ok(cover),
                PreparedCover::Local {
                    media_id,
                    path,
                    metadata,
                    duration_secs,
                    cover,
                } => {
                    let commit_state = owned.clone();
                    owned
                        .control
                        .submit_wait(move || {
                            if commit_state.closing.is_cancelled() {
                                return Err(AppError::Closing);
                            }
                            if commit_state
                                .app_db
                                .source_path_for_media_id(&media_id)
                                .map_err(AppError::Database)?
                                .as_deref()
                                != Some(path.as_str())
                            {
                                return Err(AppError::NotFound(
                                    "Media was removed while loading its cover".into(),
                                ));
                            }
                            commit_state
                                .app_db
                                .record_media_metadata(&path, &metadata, duration_secs, None, None)
                                .map_err(AppError::Database)?;
                            commit_state.changes.publish(&[Domain::Catalog]);
                            Ok(cover)
                        })
                        .await?
                        .result()
                        .await
                }
            }
        })
    }

    pub fn current_lyrics(
        &self,
        input: CurrentLyricsRequest,
        control: LyricsRequestControl,
    ) -> Result<Ticket<CurrentLyrics>, AppError> {
        lyrics::current_lyrics(&self.0, input, control)
    }

    /// Read the current track's local or embedded lyrics without provider lookup.
    pub fn current_local_lyrics(&self) -> Result<Ticket<CurrentLyrics>, AppError> {
        lyrics::current_local_lyrics(&self.0)
    }
}

enum CoverSource {
    Media(String),
    LibraryTrack(i64),
}
enum PreparedCover {
    Ready(CoverArt),
    Local {
        media_id: String,
        path: String,
        metadata: Box<crate::decoder::TrackMetadata>,
        duration_secs: Option<f64>,
        cover: CoverArt,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{AppOptions, AppRuntime};

    #[test]
    fn lyric_source_preference_orders_owner_before_fallbacks() {
        let configured = [LyricProvider::Kugou, LyricProvider::Ncm, LyricProvider::Qq];
        assert_eq!(
            LyricSourcePreference::Auto.ordered_sources(&configured, Some(LyricProvider::Qq)),
            [LyricProvider::Qq, LyricProvider::Kugou, LyricProvider::Ncm]
        );
        assert_eq!(
            LyricSourcePreference::Ncm.ordered_sources(&configured, Some(LyricProvider::Qq)),
            [LyricProvider::Ncm, LyricProvider::Kugou, LyricProvider::Qq]
        );
        assert_eq!(
            LyricSourcePreference::Track.ordered_sources(&configured, Some(LyricProvider::Qq)),
            [LyricProvider::Qq]
        );
        assert!(
            LyricSourcePreference::Track
                .ordered_sources(&configured, None)
                .is_empty()
        );
    }

    #[test]
    fn amll_server_template_accepts_only_supported_placeholders() {
        let options = LyricResolutionOptions {
            amll_db_server: "https://mirror.example/%p/%s.ttml?mode=%20".into(),
            ..LyricResolutionOptions::default()
        };
        assert!(options.validate_amll_server().is_ok());
        for invalid in [
            "https://mirror.example/%s/%s.ttml",
            "https://mirror.example/%x/%s.ttml",
            "https://mirror.example/%p/%p/%s.ttml",
            "file:///tmp/%s.ttml",
        ] {
            let options = LyricResolutionOptions {
                amll_db_server: invalid.into(),
                ..LyricResolutionOptions::default()
            };
            assert!(options.validate_amll_server().is_err(), "{invalid}");
        }
    }

    #[test]
    fn assets_use_local_bytes_and_lyrics_without_http() {
        let directory = std::env::temp_dir().join(format!("sumi-assets-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("song.flac");
        std::fs::write(&path, b"metadata fixture").unwrap();
        std::fs::write(path.with_extension("lrc"), "[00:01.00]Local lyrics").unwrap();
        let (owner, services) =
            AppRuntime::start(AppOptions::in_directory(directory.join("data"))).unwrap();
        let state = services.state().unwrap();
        let source = path.to_string_lossy().into_owned();
        let metadata = crate::decoder::TrackMetadata {
            cover_art: Some(vec![1, 2, 3, 4]),
            cover_art_mime: Some("image/png".into()),
            ..Default::default()
        };
        let media_id = state
            .app_db
            .record_media_metadata(&source, &metadata, None, None, None)
            .unwrap();
        let shared = &state.player_shared;
        shared.test_track_identity().current_path = Some(source);
        let cover = services
            .assets()
            .cover(media_id)
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_eq!(cover.mime_type, "image/png");
        assert_eq!(&*cover.bytes, &[1, 2, 3, 4]);
        let request = CurrentLyricsRequest {
            song_id: None,
            lyric_dirs: Vec::new(),
            options: LyricResolutionOptions::default(),
        };
        let lyrics = services
            .assets()
            .current_lyrics(request.clone(), LyricsRequestControl::default())
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_eq!(lyrics.lyrics[0].text, "Local lyrics");
        assert_eq!(lyrics.source.as_deref(), Some("lrc"));
        let cancel = LyricsRequestControl::default();
        cancel.cancel();
        assert!(matches!(
            services
                .assets()
                .current_lyrics(request, cancel)
                .unwrap()
                .blocking_result(),
            Err(AppError::Cancelled)
        ));
        drop(state);
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn lyric_completion_rejects_track_replacement_while_control_is_held() {
        let directory =
            std::env::temp_dir().join(format!("sumi-assets-stale-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let state = services.state().unwrap();
        let shared = Arc::clone(&state.player_shared);
        // Hold control before admission. Queue capture, then the replacement
        // command. Regardless of I/O scheduling, the final publication follows it.
        let (entered, started) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let gate = state
            .control
            .submit(move || {
                entered.send(()).unwrap();
                wait.recv().unwrap();
                Ok(())
            })
            .unwrap();
        started.recv().unwrap();
        let reply = services
            .assets()
            .current_lyrics(
                CurrentLyricsRequest {
                    song_id: None,
                    lyric_dirs: vec![],
                    options: LyricResolutionOptions::default(),
                },
                LyricsRequestControl::default(),
            )
            .unwrap();
        let replacement = state
            .control
            .submit(move || {
                shared.next_load_generation();
                shared.test_track_identity().current_path = Some("replacement.wav".into());
                Ok(())
            })
            .unwrap();
        release.send(()).unwrap();
        gate.blocking_result().unwrap();
        replacement.blocking_result().unwrap();
        assert!(matches!(
            reply.blocking_result(),
            Err(AppError::Conflict(_))
        ));
        drop(state);
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}
