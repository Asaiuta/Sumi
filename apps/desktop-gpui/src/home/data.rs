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
    pub ncm_song_id: Option<u64>,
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
                ncm_song_id: t.ncm_song_id.and_then(|id| u64::try_from(id).ok()),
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
    let value = app
        .ncm()
        .home_feed(lyne_app::application::ncm::types::HomeFeedRequest { user_id: None })?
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
        recommended_playlists: cards(value.recommended_playlists),
        featured_artists: cards(value.featured_artists),
        new_albums: cards(value.new_albums),
        errors: value
            .errors
            .into_iter()
            .map(|e| FeedError {
                section: e.section,
                message: e.message,
            })
            .collect(),
    })
}

pub fn greeting(hour: u32) -> &'static str {
    match hour {
        0..6 => "夜深了",
        6..12 => "早上好",
        12..14 => "中午好",
        14..18 => "下午好",
        _ => "晚上好",
    }
}
