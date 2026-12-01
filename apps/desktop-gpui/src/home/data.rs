//! Homepage service loading and presentation data.
use anyhow::Result;
use sumi_application::app_database::{ListeningSummary, ListeningTopTrack};
use sumi_application::application::AppServices;

pub struct Card {
    pub id: u64,
    pub title: String,
    pub subtitle: Option<String>,
    pub cover_url: Option<String>,
}

#[derive(Default)]
pub struct Feed {
    pub authenticated: bool,
    pub radar_playlists: Vec<Card>,
    pub recommended_playlists: Vec<Card>,
    pub featured_artists: Vec<Card>,
    pub new_albums: Vec<Card>,
    pub errors: Vec<FeedError>,
}

pub struct FeedError {
    pub section: String,
    pub message: String,
}

pub async fn listening(app: &AppServices) -> Result<(ListeningSummary, Vec<ListeningTopTrack>)> {
    let summary = app.library().listening_summary()?.result().await?;
    let tracks = app.library().top_tracks(6)?.result().await?;
    Ok((summary, tracks))
}
pub async fn feed(app: &AppServices) -> Result<Feed> {
    let account = app.accounts().snapshot()?.result().await?;
    let value = app
        .ncm_catalog()
        .home_feed(sumi_application::application::ncm::types::HomeFeedRequest {
            user_id: account.active_user_id,
            account_revision: account.revision,
        })?
        .result()
        .await?;
    let cards = |items: Vec<sumi_application::application::ncm::types::NcmHomeFeedCard>| {
        items
            .into_iter()
            .map(|c| Card {
                id: c.id as u64,
                title: c.title,
                subtitle: c.subtitle,
                cover_url: c.cover_url,
            })
            .collect()
    };
    Ok(Feed {
        authenticated: account.active_user_id.is_some(),
        radar_playlists: cards(value.radar_playlists),
        recommended_playlists: cards(value.recommended_playlists),
        featured_artists: cards(value.featured_artists),
        new_albums: cards(value.new_albums),
        errors: value
            .errors
            .into_iter()
            .map(|e| FeedError {
                section: match e.section.as_str() {
                    "recommended_playlists" => crate::tr!("home.recommended_playlists"),
                    "radar_playlists" => crate::tr!("home.radar"),
                    "featured_artists" => crate::tr!("home.artists"),
                    "new_albums" => crate::tr!("home.new_releases"),
                    _ => crate::tr!("home.recommendations"),
                }
                .into(),
                message: e.message,
            })
            .collect(),
    })
}

pub fn greeting(hour: u32) -> &'static str {
    match hour {
        0..6 => crate::tr!("home.late_night"),
        6..12 => crate::tr!("home.good_morning"),
        12..14 => crate::tr!("home.good_afternoon"),
        14..18 => crate::tr!("home.good_afternoon_229"),
        _ => crate::tr!("home.good_evening"),
    }
}
