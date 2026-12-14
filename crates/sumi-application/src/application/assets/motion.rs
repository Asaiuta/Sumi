//! Motion artwork uses a separate, explicitly selected provider. Static artwork never calls this service.
use super::{AssetService, remote};
use crate::TrackId;
use crate::application::{
    AppError,
    cache::MOTION_COVER_DIRECTORY,
    jobs::{Cancellation, Ticket},
    ncm::types::ResolveNcmTrackSupplementRequest,
};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, atomic::Ordering};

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
                        ncm(&services, &clients.artwork, track.id, &cancel).await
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
                        let client = clients.motion.clone();
                        let pending = jobs.online.jobs.spawn(async move {
                            tokio::select! {
                                biased;
                                _ = token.cancelled() => Err(AppError::Cancelled),
                                result = apple::resolve(&track, &cache, &token, owner, epoch, client) => result,
                            }
                        })?;
                        match ncm(&services, &clients.artwork, id, &cancel).await {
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

async fn ncm(
    services: &crate::application::AppServices,
    client: &reqwest::Client,
    id: Option<TrackId>,
    cancel: &Cancellation,
) -> Result<Option<Arc<[u8]>>, AppError> {
    let Some(id @ TrackId::Ncm(_)) = id else {
        return Ok(None);
    };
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
    Ok(remote::fetch(client, &url, MAX_CLIP_BYTES, cancel)
        .await?
        .map(|asset| asset.bytes))
}
