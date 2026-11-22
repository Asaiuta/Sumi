//! Homepage DTOs; unavailable statistics remain unavailable instead of becoming zero.
use anyhow::Result;
use lyne_app::application::AppServices;
use serde::Deserialize;

#[derive(Default, Deserialize)]
pub struct Summary {
    pub week_listened_ms: u64,
    pub streak_days: u64,
    #[serde(default)]
    pub week_favorite_adds: Option<u64>,
}

#[derive(Deserialize)]
pub struct Track {
    pub media_id: String,
    pub track_id: Option<lyne_app::TrackId>,
    pub source_path: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub external_artwork_url: Option<String>,
    pub has_cover_art: bool,
    pub play_count: u64,
}

#[derive(Deserialize)]
pub struct Card {
    pub id: u64,
    pub title: String,
    pub subtitle: Option<String>,
    pub cover_url: Option<String>,
}

#[derive(Default, Deserialize)]
pub struct Feed {
    pub authenticated: bool,
    pub radar_playlists: Vec<Card>,
    pub recommended_playlists: Vec<Card>,
    pub featured_artists: Vec<Card>,
    pub new_albums: Vec<Card>,
    #[serde(default)]
    pub errors: Vec<FeedError>,
}

#[derive(Deserialize)]
pub struct FeedError {
    pub section: String,
    pub message: String,
}

pub async fn listening(app: &AppServices) -> Result<(Summary, Vec<Track>)> {
    let summary = app.library().listening_summary()?.result().await?;
    let tracks = app.library().top_tracks(6)?.result().await?;
    Ok((
        Summary {
            week_listened_ms: summary.week_listened_ms,
            streak_days: summary.streak_days,
            week_favorite_adds: None,
        },
        tracks
            .into_iter()
            .map(|t| Track {
                media_id: t.media_id,
                track_id: t.track_id,
                source_path: t.source_path,
                title: t.title,
                artist: t.artist,
                external_artwork_url: t.external_artwork_url,
                has_cover_art: t.has_cover_art,
                play_count: t.play_count,
            })
            .collect(),
    ))
}
pub async fn feed(app: &AppServices) -> Result<Feed> {
    let account = app.accounts().snapshot()?.result().await?;
    let value = app
        .ncm()
        .home_feed(lyne_app::application::ncm::types::HomeFeedRequest {
            user_id: account.active_user_id,
            account_revision: account.revision,
        })?
        .result()
        .await?;
    let cards = |items: Vec<lyne_app::application::ncm::types::NcmHomeFeedCard>| {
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
