use crate::client::Client;
use anyhow::{Result, ensure};
use lyne_app::application::{AppServices, ncm::types::ResolveNcmTrackRequest};
pub async fn resolve(client: &Client, ids: &[u64], generation: u64) -> Result<Option<Vec<String>>> {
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
    ensure!(!paths.is_empty(), "没有可播放的歌曲");
    Ok(Some(paths))
}

pub fn request(id: u64, failed_source: Option<&str>) -> ResolveNcmTrackRequest {
    ResolveNcmTrackRequest {
        song_id: id as i64,
        failed_source: failed_source.map(str::to_owned),
        level: None,
        source_page_url: format!("https://music.163.com/song?id={id}"),
        title: None,
        artist: None,
        album: None,
        duration_secs: None,
        artwork_url: None,
    }
}
pub async fn resolve_track(
    app: &AppServices,
    id: u64,
    failed_source: Option<&str>,
) -> Result<String> {
    Ok(app
        .ncm()
        .resolve_track(request(id, failed_source))?
        .result()
        .await?
        .stream_url)
}
