//! Account capture and stream resolution for NetEase queue sources.
use super::{AppError, RequestContext, resolution, types::NcmAccountIdentity};
use crate::{
    app_database::OnlineQueueTrack,
    application::state::{AppState, PlaybackIntentToken},
};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

pub(crate) struct QueueSession(RequestContext);

impl QueueSession {
    /// Called on the control lane, only for operations containing NetEase tracks.
    pub(in crate::application) fn capture(
        state: &Arc<AppState>,
        expected: Option<NcmAccountIdentity>,
        owner: Option<u64>,
        intent: Option<PlaybackIntentToken>,
        deadline: Instant,
    ) -> Result<Self, AppError> {
        let mut context = RequestContext::capture_account(state.clone(), deadline, false)?;
        let identity = NcmAccountIdentity {
            user_id: context.user_id.and_then(|user| u64::try_from(user).ok()),
            revision: context.revision,
        };
        if expected.is_some_and(|expected| expected != identity)
            || owner.is_some_and(|owner| Some(owner) != identity.user_id)
        {
            return Err(AppError::Conflict(
                "The playback account has changed".into(),
            ));
        }
        context.playback_intent = intent;
        Ok(Self(context))
    }

    pub(crate) fn check_current(&self) -> Result<(), AppError> {
        if self.0.state.online.account_revision.load(Ordering::Acquire) != self.0.revision {
            return Err(AppError::Conflict(
                "The playback account has changed".into(),
            ));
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

pub(in crate::application) async fn resolve_catalog_track(
    context: &RequestContext,
    entry: &crate::application::catalog::CatalogTrack,
) -> Result<super::types::ResolvedNcmTrack, AppError> {
    let song_id = entry.id;
    super::ncm_id(song_id)?;
    resolution::resolve(
        context,
        super::types::ResolveNcmTrackRequest {
            song_id,
            level: None,
            failed_source: None,
            source_page_url: format!("https://music.163.com/song?id={}", song_id.local()),
            title: Some(entry.title.clone()),
            artist: Some(entry.artist_names()),
            album: Some(entry.album_name().to_owned()),
            duration_secs: entry.duration_secs,
            artwork_url: entry.artwork_url.clone(),
        },
        false,
    )
    .await
}
