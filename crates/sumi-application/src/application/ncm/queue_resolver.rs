//! Account capture and stream resolution for NetEase queue sources.
use super::{resolution, types::NcmAccountIdentity, AppError, RequestContext};
use crate::{app_database::OnlineQueueTrack, application::state::AppState};
use std::{
    sync::{atomic::Ordering, Arc},
    time::Instant,
};

pub(crate) struct QueueSession(RequestContext);

impl QueueSession {
    /// Called on the control lane, only for operations containing NetEase tracks.
    pub(crate) fn capture(
        state: &Arc<AppState>,
        expected: Option<NcmAccountIdentity>,
        owner: Option<u64>,
        intent: Option<u64>,
        deadline: Instant,
    ) -> Result<Self, AppError> {
        let account = state
            .app_db
            .active_ncm_account()
            .map_err(AppError::Failed)?;
        let user_id = account.as_ref().map(|account| account.user_id);
        let identity = NcmAccountIdentity {
            user_id: user_id.and_then(|user| u64::try_from(user).ok()),
            revision: state.online.account_revision.load(Ordering::Acquire),
        };
        if expected.is_some_and(|expected| expected != identity)
            || owner.is_some_and(|owner| Some(owner) != identity.user_id)
        {
            return Err(AppError::Conflict("播放账号已变更".into()));
        }
        Ok(Self(RequestContext {
            state: state.clone(),
            client: state.online.ncm_client.clone(),
            cookie: account
                .map(|account| account.cookie)
                .filter(|cookie| !cookie.trim().is_empty()),
            user_id,
            revision: identity.revision,
            playback_intent: intent,
            deadline,
        }))
    }

    pub(crate) fn check_current(&self) -> Result<(), AppError> {
        if self.0.state.online.account_revision.load(Ordering::Acquire) != self.0.revision {
            return Err(AppError::Conflict("播放账号已变更".into()));
        }
        Ok(())
    }

    pub(crate) async fn resolve(&self, track: &OnlineQueueTrack) -> Result<String, AppError> {
        Ok(resolution::resolve(&self.0, request(track), false)
            .await?
            .stream_url)
    }
}

pub(super) fn request(track: &OnlineQueueTrack) -> super::types::ResolveNcmTrackRequest {
    super::types::ResolveNcmTrackRequest {
        song_id: track.track_id,
        failed_source: None,
        level: None,
        source_page_url: format!("https://music.163.com/song?id={}", track.track_id.local()),
        title: Some(track.title.clone()),
        artist: Some(track.artist.clone()),
        album: Some(track.album.clone()),
        duration_secs: Some(track.duration_secs),
        artwork_url: track.artwork_url.clone(),
    }
}
