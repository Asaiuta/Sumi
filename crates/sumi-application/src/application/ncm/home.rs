//! Only the four sections displayed by the native home page are fetched here.
use super::{
    AppError, RequestContext,
    native_operations::{checked, require_user},
    parsers::*,
    types::*,
};
use sumi_ncm_api::{NcmApiError, NcmApiResponse, NcmQuery, NcmRequestOptions};

const RADAR_IDS: [i64; 7] = [
    3136952023, 8402996200, 5320167908, 5327906368, 5362359247, 5300458264, 5341776086,
];
const CARD_LIMIT: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Recommended(bool),
    Radar(i64),
    Albums,
    Artists,
}

pub(super) async fn get_ncm_home_feed(
    data: &RequestContext,
    request: HomeFeedRequest,
) -> Result<NcmHomeFeed, AppError> {
    feed_with(data, request, |section, query| async move {
        match section {
            Section::Recommended(true) => data.client.recommend_resource(&query).await,
            Section::Recommended(false) => data.client.personalized(&query).await,
            // The SDK's playlist_detail hardcodes n=100000. Home needs metadata
            // only; retain its transport/auth handling without requesting tracks.
            Section::Radar(id) => {
                data.client
                    .request(
                        "/api/v6/playlist/detail",
                        serde_json::json!({"id": id.to_string(), "n": 0, "s": 0}),
                        NcmRequestOptions {
                            cookie: query.cookie,
                            ..Default::default()
                        },
                    )
                    .await
            }
            Section::Albums => data.client.album_new(&query).await,
            Section::Artists => data.client.top_artists(&query).await,
        }
    })
    .await
}

async fn feed_with<F, Fut>(
    data: &RequestContext,
    request: HomeFeedRequest,
    send: F,
) -> Result<NcmHomeFeed, AppError>
where
    F: Fn(Section, NcmQuery) -> Fut + Sync,
    Fut: std::future::Future<Output = Result<NcmApiResponse, NcmApiError>> + Send,
{
    if request.user_id != data.user_id || request.account_revision != data.revision {
        return Err(AppError::Conflict("Home feed account changed".into()));
    }
    if let Some(user) = request.user_id {
        require_user(data, u64::try_from(user).unwrap_or_default())?;
    }
    data.commit(|_| Ok(())).await?;
    let authenticated = request.user_id.is_some();
    let fetch = |section| fetch_section(data, section, &send);
    let radar = async {
        if !authenticated {
            return Vec::new();
        }
        // Seven fixed requests, no spawned tasks or unbounded fan-out.
        let results = tokio::join!(
            fetch(Section::Radar(RADAR_IDS[0])),
            fetch(Section::Radar(RADAR_IDS[1])),
            fetch(Section::Radar(RADAR_IDS[2])),
            fetch(Section::Radar(RADAR_IDS[3])),
            fetch(Section::Radar(RADAR_IDS[4])),
            fetch(Section::Radar(RADAR_IDS[5])),
            fetch(Section::Radar(RADAR_IDS[6])),
        );
        vec![
            results.0, results.1, results.2, results.3, results.4, results.5, results.6,
        ]
    };
    let (recommended, radar, albums, artists) = tokio::join!(
        fetch(Section::Recommended(authenticated)),
        radar,
        fetch(Section::Albums),
        fetch(Section::Artists),
    );
    let mut feed = NcmHomeFeed::default();
    feed.recommended_playlists =
        section_result("recommended_playlists", recommended, &mut feed.errors);
    feed.new_albums = section_result("new_albums", albums, &mut feed.errors);
    feed.featured_artists = section_result("featured_artists", artists, &mut feed.errors);
    for result in radar {
        feed.radar_playlists
            .extend(section_result("radar_playlists", result, &mut feed.errors));
    }
    Ok(feed)
}

async fn fetch_section<F, Fut>(
    data: &RequestContext,
    section: Section,
    send: &F,
) -> Result<Vec<NcmHomeFeedCard>, AppError>
where
    F: Fn(Section, NcmQuery) -> Fut + Sync,
    Fut: std::future::Future<Output = Result<NcmApiResponse, NcmApiError>> + Send,
{
    let mut query = NcmQuery::new();
    query.cookie = data.cookie.clone();
    query = match section {
        Section::Recommended(false) => query.param("limit", "20"),
        Section::Artists | Section::Albums => query.param("limit", &CARD_LIMIT.to_string()),
        _ => query,
    };
    let body = checked(send(section, query).await?)?;
    let mut cards = match section {
        Section::Recommended(true) => read_recommend_resource_cards(&body),
        Section::Recommended(false) => read_personalized_playlist_cards(&body),
        Section::Radar(_) => read_radar_playlist_card(&body).into_iter().collect(),
        Section::Albums => read_newest_album_cards(&body),
        Section::Artists => read_top_artist_cards(&body),
    };
    if matches!(section, Section::Recommended(_)) {
        cards.retain(|card| !card.title.contains("雷达"));
    }
    cards.truncate(CARD_LIMIT);
    Ok(cards)
}

fn section_result(
    section: &str,
    result: Result<Vec<NcmHomeFeedCard>, AppError>,
    errors: &mut Vec<NcmHomeFeedError>,
) -> Vec<NcmHomeFeedCard> {
    match result {
        Ok(cards) => cards,
        Err(error) => {
            errors.push(NcmHomeFeedError {
                section: section.into(),
                message: error.to_string(),
            });
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests;
