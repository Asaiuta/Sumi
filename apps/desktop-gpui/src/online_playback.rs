use crate::client::Client;
use anyhow::{Result, ensure};
pub use lyne_app::application::ncm::queue::QueueAction;
use lyne_app::{
    TrackId,
    application::{AppServices, ncm::types::ResolveNcmTrackRequest},
};

/// Reuse the application queue transaction; only the starting song resolves now.
pub async fn queue(
    client: &Client,
    tracks: Vec<lyne_app::application::ncm::browse::Entry>,
    generation: u64,
    identity: Option<(Option<u64>, u64)>,
    action: QueueAction,
) -> Result<Option<()>> {
    let account = client.services.accounts().snapshot()?.result().await?;
    if !client.online_preparation_current(generation) {
        return Ok(None);
    }
    let user = account.active_user_id.map(|user| user as u64);
    ensure!(
        identity.is_none_or(|expected| expected == (user, account.revision)),
        crate::tr!("online_playback.the_playback_account_changed")
    );
    client
        .services
        .ncm()
        .queue_tracks(user, account.revision, tracks, action)?
        .result()
        .await?;
    Ok(Some(()))
}
pub async fn resolve(
    client: &Client,
    ids: &[TrackId],
    generation: u64,
) -> Result<Option<Vec<String>>> {
    let mut paths = Vec::with_capacity(ids.len());
    for id in ids {
        if !client.online_preparation_current(generation) {
            return Ok(None);
        }
        let path = resolve_track(&client.services, *id, None).await?;
        if !client.online_preparation_current(generation) {
            return Ok(None);
        }
        paths.push(path);
    }
    ensure!(
        !paths.is_empty(),
        crate::tr!("online_playback.no_playable_tracks")
    );
    Ok(Some(paths))
}

pub fn request(id: TrackId, failed_source: Option<&str>) -> ResolveNcmTrackRequest {
    ResolveNcmTrackRequest {
        song_id: id,
        failed_source: failed_source.map(str::to_owned),
        level: None,
        source_page_url: format!("https://music.163.com/song?id={}", id.local()),
        title: None,
        artist: None,
        album: None,
        duration_secs: None,
        artwork_url: None,
    }
}
pub async fn resolve_track(
    app: &AppServices,
    id: TrackId,
    failed_source: Option<&str>,
) -> Result<String> {
    Ok(app
        .ncm()
        .resolve_track(request(id, failed_source))?
        .result()
        .await?
        .stream_url)
}
