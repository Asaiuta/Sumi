use crate::ncm::{Entry, Kind};
use anyhow::Result;
use lyne_app::application::AppServices;
// Order must mirror `lyne_app::application::ncm::favorites_page::KINDS`: the
// backend pages these kinds in that order, and the tab strip walks them in step.
pub const KINDS: [Kind; 3] = [Kind::Playlist, Kind::Album, Kind::Artist];
pub struct Page {
    pub items: Vec<Entry>,
    pub consumed: usize,
    pub more: bool,
}
pub async fn load(app: &AppServices, user: u64, kind: Kind, offset: usize) -> Result<Page> {
    let page = app
        .ncm()
        .favorites_page(user, kind.into(), offset)?
        .result()
        .await?;
    Ok(Page {
        items: page.items.into_iter().map(Into::into).collect(),
        consumed: page.consumed,
        more: page.more,
    })
}
