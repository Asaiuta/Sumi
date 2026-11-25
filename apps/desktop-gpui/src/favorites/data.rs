use crate::ncm::Kind;
use anyhow::Result;
use sumi_app::application::{AppServices, ncm::favorites_page};

pub use favorites_page::{KINDS, Page};

pub async fn load(app: &AppServices, user: u64, kind: Kind, offset: usize) -> Result<Page> {
    let page = app
        .ncm()
        .favorites_page(user, kind, offset)?
        .result()
        .await?;
    Ok(page)
}
