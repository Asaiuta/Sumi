use crate::client::Client;
use anyhow::{Result, ensure};
use gpui_kit::{Context, Task};
pub use sumi_app::application::ncm::queue::QueueAction;
use sumi_app::{
    TrackId,
    application::{AppServices, ncm::types::ResolveNcmTrackRequest},
};

pub(crate) fn ncm_share_url(id: u64) -> String {
    format!("https://music.163.com/song?id={id}")
}

/// Reuse the application queue transaction; only the starting song resolves now.
pub async fn queue(
    client: &Client,
    tracks: Vec<sumi_app::application::ncm::browse::Entry>,
    generation: u64,
    identity: Option<(Option<u64>, u64)>,
    action: QueueAction,
) -> Result<Option<()>> {
    let catalog_only = !tracks.is_empty()
        && tracks.iter().all(|track| {
            track
                .id
                .track()
                .is_some_and(|track_id| track_id.ncm().is_none())
        });
    if catalog_only {
        if !client.online_preparation_current(generation) {
            return Ok(None);
        }
        client
            .services
            .ncm()
            .queue_tracks(None, 0, tracks, action)?
            .result()
            .await?;
        return Ok(Some(()));
    }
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

pub(crate) fn queue_task<T: 'static>(
    client: std::sync::Arc<Client>,
    tracks: Vec<sumi_app::application::ncm::browse::Entry>,
    identity: Option<(Option<u64>, u64)>,
    action: QueueAction,
    cx: &mut Context<T>,
    complete: impl FnOnce(&mut T, Result<Option<()>>, &mut Context<T>) + 'static,
) -> Option<Task<()>> {
    if tracks.is_empty() {
        return None;
    }
    let generation = client.begin_online_preparation();
    let work = cx
        .background_executor()
        .spawn(async move { queue(&client, tracks, generation, identity, action).await });
    Some(cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |this, cx| complete(this, result, cx));
    }))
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
        source_page_url: id.ncm().map(ncm_share_url).unwrap_or_default(),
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
    if id.ncm().is_none() {
        anyhow::ensure!(
            failed_source.is_none(),
            "Provider stream refresh requires its catalog metadata"
        );
        return Ok(app
            .catalog()
            .resolve_stream(
                id,
                None,
                None,
                sumi_app::application::jobs::Cancellation::default(),
            )?
            .result()
            .await?
            .url);
    }
    Ok(app
        .ncm()
        .resolve_track(request(id, failed_source))?
        .result()
        .await?
        .stream_url)
}
