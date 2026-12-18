//! Motion artwork uses a separate, explicitly selected provider. Static artwork never calls this service.
use super::{AssetService, remote};
use crate::TrackId;
use crate::application::{
    AppError,
    cache::MOTION_COVER_DIRECTORY,
    jobs::{Cancellation, Ticket},
    ncm::types::ResolveNcmTrackSupplementRequest,
    state::AppState,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};

pub(crate) mod apple;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionCoverSource {
    #[default]
    Off,
    Ncm,
    AppleMusic,
    AppleMusicFirst,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MotionTrack {
    pub id: Option<TrackId>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: u32,
}
pub const MAX_CLIP_BYTES: usize = 20 * 1024 * 1024;

impl AssetService {
    pub fn motion_cover(
        &self,
        source: MotionCoverSource,
        track: MotionTrack,
        cancel: Cancellation,
    ) -> Result<Ticket<Option<Arc<[u8]>>>, AppError> {
        let state = self.0.state()?;
        let services = self.0.clone();
        let cache = state.runtime_paths.cache_dir.join(MOTION_COVER_DIRECTORY);
        let epoch = state.online.motion_cache_epoch.load(Ordering::Acquire);
        let jobs = state.clone();
        let clients = state.network.clients.load_full();
        state.online.jobs.spawn(async move {
            let resolve = async {
                match source {
                    MotionCoverSource::Off => Ok(None),
                    MotionCoverSource::Ncm => {
                        ncm(
                            &services,
                            &clients.artwork,
                            track.id,
                            &cache,
                            jobs,
                            epoch,
                            &cancel,
                        )
                        .await
                    }
                    MotionCoverSource::AppleMusic => {
                        apple::resolve(&track, &cache, &cancel, jobs, epoch, clients.motion.clone())
                            .await
                    }
                    MotionCoverSource::AppleMusicFirst => {
                        if let Some(bytes) = apple::cached(&apple::cache_path(&track, &cache)).await {
                            return Ok(Some(bytes));
                        }
                        let id = track.id;
                        let token = cancel.clone();
                        let owner = jobs.clone();
                        let apple_cache = cache.clone();
                        let client = clients.motion.clone();
                        let pending = jobs.online.jobs.spawn(async move {
                            tokio::select! {
                                biased;
                                _ = token.cancelled() => Err(AppError::Cancelled),
                                result = apple::resolve(&track, &apple_cache, &token, owner, epoch, client) => result,
                            }
                        })?;
                        match ncm(
                            &services,
                            &clients.artwork,
                            id,
                            &cache,
                            jobs,
                            epoch,
                            &cancel,
                        )
                        .await
                        {
                            Ok(Some(clip)) => Ok(Some(clip)),
                            _ => pending.result().await,
                        }
                    }
                }
            };
            tokio::select! { biased; _ = cancel.cancelled() => Err(AppError::Cancelled), result = resolve => result }
        })
    }
}

fn ncm_cache_path(id: TrackId, dir: &Path) -> PathBuf {
    let identity =
        serde_json::to_vec(&("ncm-motion-v1", id.to_string())).expect("track id serializes");
    dir.join(format!("{:x}.mp4", Sha256::digest(identity)))
}

async fn ncm(
    services: &crate::application::AppServices,
    client: &reqwest::Client,
    id: Option<TrackId>,
    dir: &Path,
    state: Arc<AppState>,
    epoch: u64,
    cancel: &Cancellation,
) -> Result<Option<Arc<[u8]>>, AppError> {
    let Some(id @ TrackId::Ncm(_)) = id else {
        return Ok(None);
    };
    let file = ncm_cache_path(id, dir);
    if let Some(bytes) = apple::cached(&file).await {
        return Ok(Some(bytes));
    }
    let result = services
        .ncm()
        .track_supplement_with_cancellation(
            ResolveNcmTrackSupplementRequest {
                song_id: id,
                dynamic_cover: Some(true),
            },
            cancel.clone(),
        )?
        .result()
        .await?;
    let Some(url) = result.dynamic_cover_url else {
        return Ok(None);
    };
    let Some(bytes) = remote::fetch(client, &url, MAX_CLIP_BYTES, cancel)
        .await?
        .map(|asset| asset.bytes)
    else {
        return Ok(None);
    };
    if bytes.get(4..8) == Some(b"ftyp")
        && let Err(error) = apple::save(&file, &bytes, state, epoch, cancel.clone()).await
    {
        log::warn!("NCM motion cover cache write: {error}");
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ncm_motion_cache_path_matches_managed_scheme_and_is_distinct_from_apple() {
        let dir = Path::new("motion-cover");
        let id = TrackId::Ncm(42);
        let ncm_path = ncm_cache_path(id, dir);
        let stem = ncm_path.file_stem().and_then(|s| s.to_str()).unwrap();
        assert_eq!(stem.len(), 64);
        assert!(stem.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(ncm_path.extension().and_then(|e| e.to_str()), Some("mp4"));

        let track = MotionTrack {
            id: Some(id),
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_secs: 200,
        };
        assert_ne!(ncm_path, apple::cache_path(&track, dir));
    }

    #[test]
    fn ncm_motion_cover_hits_disk_cache_without_network_and_respects_clear_epoch() {
        let root =
            std::env::temp_dir().join(format!("sumi-ncm-motion-cache-{}", rand::random::<u64>()));
        let (owner, services) = crate::application::AppRuntime::start(
            crate::application::AppOptions::in_directory(root.join("data")),
        )
        .unwrap();
        let state = services.state().unwrap();
        let dir = state.runtime_paths.cache_dir.join(MOTION_COVER_DIRECTORY);
        let id = TrackId::Ncm(12345);
        let file = ncm_cache_path(id, &dir);
        let mp4: Arc<[u8]> = Arc::from(b"\x00\x00\x00\x18ftypmp42motion-clip".as_slice());

        // Stale epoch write must be ignored.
        state.online.motion_cache_epoch.store(3, Ordering::Release);
        state
            .online
            .jobs
            .spawn({
                let file = file.clone();
                let mp4 = mp4.clone();
                let state = state.clone();
                async move { apple::save(&file, &mp4, state, 2, Cancellation::default()).await }
            })
            .unwrap()
            .blocking_result()
            .unwrap();
        assert!(!file.exists());

        // Current epoch write succeeds, is counted in CacheUsage, and hits disk without network.
        state
            .online
            .jobs
            .spawn({
                let file = file.clone();
                let mp4 = mp4.clone();
                let state = state.clone();
                async move { apple::save(&file, &mp4, state, 3, Cancellation::default()).await }
            })
            .unwrap()
            .blocking_result()
            .unwrap();
        let usage = services.cache().usage().unwrap().blocking_result().unwrap();
        assert_eq!(usage.motion_cover_bytes, mp4.len() as u64);

        let loaded = services
            .assets()
            .motion_cover(
                MotionCoverSource::Ncm,
                MotionTrack {
                    id: Some(id),
                    title: "Song".into(),
                    artist: "Artist".into(),
                    album: "Album".into(),
                    duration_secs: 200,
                },
                Cancellation::default(),
            )
            .unwrap()
            .blocking_result()
            .unwrap()
            .expect("cached NCM motion cover should return from disk");
        assert_eq!(&*loaded, &*mp4);

        // Clearing MotionCovers removes the NCM clip too.
        let cleared = services
            .cache()
            .clear(crate::application::cache::ClearCache::MotionCovers)
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_eq!(cleared.motion_cover_bytes, 0);
        assert!(!file.exists());

        owner.shutdown().unwrap();
        let _ = std::fs::remove_dir_all(root);
    }
}
