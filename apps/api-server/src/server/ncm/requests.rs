//! Wire request DTOs for the NCM HTTP routes.

use serde::Deserialize;
use sumi_application::application::ncm::types as application_ncm;
use sumi_application::TrackId;

#[derive(Deserialize)]
#[serde(untagged)]
enum ArtistInitial {
    Group(i64),
    Letter(String),
}

impl From<ArtistInitial> for application_ncm::ArtistInitial {
    fn from(initial: ArtistInitial) -> Self {
        match initial {
            ArtistInitial::Group(value) => Self::Group(value),
            ArtistInitial::Letter(value) => Self::Letter(value),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct HomeFeedRequest {
    user_id: Option<i64>,
    account_revision: u64,
}

impl From<HomeFeedRequest> for application_ncm::HomeFeedRequest {
    fn from(request: HomeFeedRequest) -> Self {
        Self {
            user_id: request.user_id,
            account_revision: request.account_revision,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct DiscoverPlaylistsRequest {
    cat: Option<String>,
    kind: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
    before: Option<i64>,
}

impl From<DiscoverPlaylistsRequest> for application_ncm::DiscoverPlaylistsRequest {
    fn from(request: DiscoverPlaylistsRequest) -> Self {
        Self {
            cat: request.cat,
            kind: request.kind,
            limit: request.limit,
            offset: request.offset,
            before: request.before,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct DiscoverAlbumsRequest {
    area: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

impl From<DiscoverAlbumsRequest> for application_ncm::DiscoverAlbumsRequest {
    fn from(request: DiscoverAlbumsRequest) -> Self {
        Self {
            area: request.area,
            limit: request.limit,
            offset: request.offset,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct DiscoverArtistsRequest {
    #[serde(rename = "type")]
    artist_type: Option<i64>,
    area: Option<i64>,
    initial: Option<ArtistInitial>,
    limit: Option<i64>,
    offset: Option<i64>,
}

impl From<DiscoverArtistsRequest> for application_ncm::DiscoverArtistsRequest {
    fn from(request: DiscoverArtistsRequest) -> Self {
        Self {
            artist_type: request.artist_type,
            area: request.area,
            initial: request.initial.map(Into::into),
            limit: request.limit,
            offset: request.offset,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct DiscoverSongsRequest {
    #[serde(rename = "type")]
    song_type: Option<i64>,
}

impl From<DiscoverSongsRequest> for application_ncm::DiscoverSongsRequest {
    fn from(request: DiscoverSongsRequest) -> Self {
        Self {
            song_type: request.song_type,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct UserPlaylistsRequest {
    uid: i64,
    limit: Option<i64>,
    offset: Option<i64>,
    mode: Option<String>,
}

impl From<UserPlaylistsRequest> for application_ncm::UserPlaylistsRequest {
    fn from(request: UserPlaylistsRequest) -> Self {
        Self {
            uid: request.uid,
            limit: request.limit,
            offset: request.offset,
            mode: request.mode,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct SearchTracksRequest {
    keywords: String,
    limit: Option<i64>,
    offset: Option<i64>,
}

impl From<SearchTracksRequest> for application_ncm::SearchTracksRequest {
    fn from(request: SearchTracksRequest) -> Self {
        Self {
            keywords: request.keywords,
            limit: request.limit,
            offset: request.offset,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct PlaylistTracksRequest {
    id: i64,
    limit: Option<i64>,
    offset: Option<i64>,
}

impl From<PlaylistTracksRequest> for application_ncm::PlaylistTracksRequest {
    fn from(request: PlaylistTracksRequest) -> Self {
        Self {
            id: request.id,
            limit: request.limit,
            offset: request.offset,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct PlaylistTrackUpdateRequest {
    playlist_id: i64,
    song_ids: Vec<TrackId>,
    op: Option<String>,
}

impl From<PlaylistTrackUpdateRequest> for application_ncm::PlaylistTrackUpdateRequest {
    fn from(request: PlaylistTrackUpdateRequest) -> Self {
        Self {
            playlist_id: request.playlist_id,
            song_ids: request.song_ids,
            op: request.op,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct PlaylistDetailRequest {
    id: i64,
}

impl From<PlaylistDetailRequest> for application_ncm::PlaylistDetailRequest {
    fn from(request: PlaylistDetailRequest) -> Self {
        Self { id: request.id }
    }
}

#[derive(Deserialize)]
pub(super) struct EntityTracksRequest {
    id: i64,
    limit: Option<i64>,
    offset: Option<i64>,
    order: Option<String>,
}

impl From<EntityTracksRequest> for application_ncm::EntityTracksRequest {
    fn from(request: EntityTracksRequest) -> Self {
        Self {
            id: request.id,
            limit: request.limit,
            offset: request.offset,
            order: request.order,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct PersonalFmTrashRequest {
    played_secs: Option<f64>,
    user_id: u64,
    song_id: TrackId,
}

impl From<PersonalFmTrashRequest> for application_ncm::PersonalFmTrashRequest {
    fn from(request: PersonalFmTrashRequest) -> Self {
        Self {
            played_secs: request.played_secs,
            user_id: request.user_id,
            song_id: request.song_id,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct HeartbeatTracksRequest {
    user_id: u64,
    song_id: TrackId,
    playlist_id: i64,
    start_song_id: Option<TrackId>,
    count: Option<i64>,
}

impl From<HeartbeatTracksRequest> for application_ncm::HeartbeatTracksRequest {
    fn from(request: HeartbeatTracksRequest) -> Self {
        Self {
            user_id: request.user_id,
            song_id: request.song_id,
            playlist_id: request.playlist_id,
            start_song_id: request.start_song_id,
            count: request.count,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct DailySongDislikeRequest {
    user_id: u64,
    song_id: TrackId,
}

impl From<DailySongDislikeRequest> for application_ncm::DailySongDislikeRequest {
    fn from(request: DailySongDislikeRequest) -> Self {
        Self {
            user_id: request.user_id,
            song_id: request.song_id,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct SongDetailTracksRequest {
    ids: Vec<TrackId>,
}

impl From<SongDetailTracksRequest> for application_ncm::SongDetailTracksRequest {
    fn from(request: SongDetailTracksRequest) -> Self {
        Self { ids: request.ids }
    }
}

#[derive(Deserialize)]
pub(super) struct LikelistRequest {
    uid: i64,
}

impl From<LikelistRequest> for application_ncm::LikelistRequest {
    fn from(request: LikelistRequest) -> Self {
        Self { uid: request.uid }
    }
}

#[derive(Deserialize)]
pub(super) struct CloudTracksRequest {
    limit: Option<i64>,
    offset: Option<i64>,
}

impl From<CloudTracksRequest> for application_ncm::CloudTracksRequest {
    fn from(request: CloudTracksRequest) -> Self {
        Self {
            limit: request.limit,
            offset: request.offset,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct CloudDeleteRequest {
    song_id: TrackId,
}

impl From<CloudDeleteRequest> for application_ncm::CloudDeleteRequest {
    fn from(request: CloudDeleteRequest) -> Self {
        Self {
            song_id: request.song_id,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct CloudMatchRequest {
    #[serde(default)]
    account_revision: Option<u64>,
    user_id: i64,
    song_id: TrackId,
    adjust_song_id: TrackId,
}

impl From<CloudMatchRequest> for application_ncm::CloudMatchRequest {
    fn from(request: CloudMatchRequest) -> Self {
        Self {
            account_revision: request.account_revision,
            user_id: request.user_id,
            song_id: request.song_id,
            adjust_song_id: request.adjust_song_id,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct ResolveNcmTrackRequest {
    song_id: TrackId,
    failed_source: Option<String>,
    level: Option<String>,
    source_page_url: String,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    duration_secs: Option<f64>,
    artwork_url: Option<String>,
}

impl From<ResolveNcmTrackRequest> for application_ncm::ResolveNcmTrackRequest {
    fn from(request: ResolveNcmTrackRequest) -> Self {
        Self {
            song_id: request.song_id,
            failed_source: request.failed_source,
            level: request.level,
            source_page_url: request.source_page_url,
            title: request.title,
            artist: request.artist,
            album: request.album,
            duration_secs: request.duration_secs,
            artwork_url: request.artwork_url,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct ResolveNcmTrackSupplementRequest {
    song_id: TrackId,
    dynamic_cover: Option<bool>,
}

impl From<ResolveNcmTrackSupplementRequest> for application_ncm::ResolveNcmTrackSupplementRequest {
    fn from(request: ResolveNcmTrackSupplementRequest) -> Self {
        Self {
            song_id: request.song_id,
            dynamic_cover: request.dynamic_cover,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct ResolveNcmTrackLyricsRequest {
    song_id: TrackId,
}

impl From<ResolveNcmTrackLyricsRequest> for application_ncm::ResolveNcmTrackLyricsRequest {
    fn from(request: ResolveNcmTrackLyricsRequest) -> Self {
        Self {
            song_id: request.song_id,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{application_ncm, ResolveNcmTrackRequest};

    #[test]
    fn resolve_retry_source_is_optional_and_requires_a_string() {
        let mut value = serde_json::json!({
            "song_id": "ncm:42",
            "source_page_url": "https://music.163.com/song?id=42"
        });
        let request: ResolveNcmTrackRequest = serde_json::from_value(value.clone()).unwrap();
        assert!(request.failed_source.is_none());

        value["failed_source"] = "expired.flac".into();
        let request: ResolveNcmTrackRequest = serde_json::from_value(value.clone()).unwrap();
        let application_request: application_ncm::ResolveNcmTrackRequest = request.into();
        assert_eq!(
            application_request.failed_source.as_deref(),
            Some("expired.flac")
        );

        value["failed_source"] = true.into();
        assert!(serde_json::from_value::<ResolveNcmTrackRequest>(value).is_err());
    }
}
