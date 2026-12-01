use anyhow::Result;
use sumi_application::application::{AppServices, catalog::CatalogTrack};
pub async fn delete(app: &AppServices, user: u64, ids: &[sumi_application::TrackId]) -> Result<()> {
    Ok(app
        .ncm_cloud()
        .delete_cloud_tracks(user, ids.to_vec())?
        .result()
        .await?)
}
pub struct Page {
    pub tracks: Vec<CatalogTrack>,
    pub index: crate::track_filter::SearchIndex,
    pub consumed: usize,
    pub count: usize,
    pub used: u64,
    pub capacity: u64,
    pub more: bool,
}
pub async fn load(app: &AppServices, user: u64, offset: usize) -> Result<Page> {
    let page = app.ncm_cloud().cloud_page(user, offset)?.result().await?;
    let tracks = page.tracks;
    let index =
        crate::track_filter::SearchIndex::build(tracks.iter().enumerate().map(|(i, track)| {
            (
                i,
                [
                    track.title.clone(),
                    track.artist_names(),
                    track.album_name().to_owned(),
                ],
            )
        }))
        .with_values(|i| (&tracks[i]).into());
    Ok(Page {
        tracks,
        index,
        consumed: page.consumed,
        count: page.count,
        used: page.used,
        capacity: page.capacity,
        more: page.more,
    })
}
