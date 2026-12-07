//! Binary assets and lyrics consumed directly by native clients.
use super::{AppError, AppServices, changes::Domain, jobs::Ticket, lyrics::LyricLine};
use std::sync::Arc;
pub const MAX_LOCAL_LYRIC_DIRECTORIES: usize = 16;
pub(crate) mod library;
pub(in crate::application) mod local_cover;

mod local;
mod lyrics;
pub mod motion;
pub use super::lyrics::OnlineLyricFormat;
pub use lyrics::{LyricsRequestControl, LyricsUpdate};
pub(crate) mod remote;

#[derive(Clone, Debug)]
pub struct CoverArt {
    pub id: String,
    pub mime_type: String,
    pub bytes: Arc<[u8]>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LyricResolutionOptions {
    /// Upgrade an existing lyric only when an exact-ID online candidate has a
    /// strictly higher-ranked supported format.
    pub prefer_online: bool,
    /// Highest-priority online payload format first.
    pub format_order: Vec<OnlineLyricFormat>,
}

impl Default for LyricResolutionOptions {
    fn default() -> Self {
        Self {
            prefer_online: true,
            format_order: OnlineLyricFormat::default_order(),
        }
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
    pub lyrics: Vec<LyricLine>,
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

    /// Fetches a public remote image under the application's artwork limits.
    pub fn remote_cover(&self, url: String) -> Result<Ticket<Option<CoverArt>>, AppError> {
        let state = self.0.state()?;
        let cancellation = state.online.jobs.cancellation();
        state.online.jobs.spawn(async move {
            remote::fetch(&url, remote::MAX_ARTWORK_BYTES, &cancellation).await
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
