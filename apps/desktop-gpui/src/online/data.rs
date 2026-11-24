use anyhow::Result;
use sumi_app::application::{AppServices, ncm::collection};

pub use collection::{CollectionKind, Detail, DetailRoute, Page, PageRequest};

pub async fn load(app: &AppServices, route: DetailRoute) -> Result<Detail> {
    Ok(app.ncm().collection(route)?.result().await?)
}

pub async fn toggle_subscription(app: &AppServices, route: DetailRoute) -> Result<bool> {
    let user = app
        .accounts()
        .snapshot()?
        .result()
        .await?
        .active_user_id
        .ok_or_else(|| {
            anyhow::anyhow!(crate::tm!("actions.sign_in_to_your_music_service_first"))
        })?;
    Ok(app
        .ncm()
        .toggle_collection_subscription(user as u64, route)?
        .result()
        .await?)
}

pub async fn page(app: &AppServices, route: DetailRoute, request: &PageRequest) -> Result<Page> {
    Ok(app
        .ncm()
        .collection_page(route, request.clone())?
        .result()
        .await?)
}
