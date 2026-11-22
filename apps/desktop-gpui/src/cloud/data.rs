use crate::ncm::Entry;
use anyhow::Result;
use lyne_app::application::AppServices;
pub async fn delete(app: &AppServices, user: u64, ids: &[lyne_app::TrackId]) -> Result<()> {
    Ok(app
        .ncm()
        .delete_cloud_tracks(user, ids.to_vec())?
        .result()
        .await?)
}
pub struct Page {
    pub tracks: Vec<Entry>,
    pub index: crate::track_filter::SearchIndex,
    pub consumed: usize,
    pub count: usize,
    pub used: u64,
    pub capacity: u64,
    pub more: bool,
}
pub async fn load(app: &AppServices, user: u64, offset: usize) -> Result<Page> {
    let page = app.ncm().cloud_page(user, offset)?.result().await?;
    let tracks: Vec<Entry> = page.tracks.into_iter().map(Into::into).collect();
    let index = crate::track_filter::SearchIndex::build(
        tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (i, [t.name.as_str(), t.artist.as_str(), t.album.as_str()])),
    )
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
