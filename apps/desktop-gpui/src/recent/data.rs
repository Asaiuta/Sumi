//! Recent tracks keep provider identity even when a signed playback URL expires.
use crate::service_adapter::state::Playback;
use serde::Deserialize;
use sumi_application::application::{
    catalog::{CatalogTrack, CollectionReference},
    queue::{QueueItem, QueueSource},
};

#[derive(Clone, Debug, Deserialize)]
pub struct Track {
    #[serde(skip)]
    pub quality: Option<&'static str>,
    pub id: u64,
    pub media_id: Option<String>,
    pub track_id: Option<sumi_application::TrackId>,
    pub source_path: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub has_cover_art: bool,
    pub external_artwork_url: Option<String>,
}
impl From<sumi_application::app_database::PlaybackHistoryEntry> for Track {
    fn from(t: sumi_application::app_database::PlaybackHistoryEntry) -> Self {
        Self {
            quality: None,
            id: t.id as u64,
            media_id: t.media_id,
            track_id: t.track_id,
            source_path: t.source_path,
            title: t.title,
            artist: t.artist,
            album: t.album,
            duration_secs: t.duration_secs,
            has_cover_art: t.has_cover_art,
            external_artwork_url: t.external_artwork_url,
        }
    }
}
impl Track {
    pub fn title(&self) -> &str {
        self.title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                self.source_path
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(crate::tr!("home.unknown_track"))
            })
    }
    pub fn current(&self, playback: &Playback) -> bool {
        if let Some(id) = self.track_id {
            playback.track_id == Some(id)
        } else {
            self.media_id
                .as_ref()
                .is_some_and(|id| playback.media_id.as_ref() == Some(id))
                || playback.file_path.as_deref() == Some(&self.source_path)
        }
    }
    pub fn artwork_key(&self) -> Option<&str> {
        self.external_artwork_url.as_deref().or_else(|| {
            self.has_cover_art
                .then_some(self.media_id.as_deref())
                .flatten()
        })
    }
    pub fn catalog_track(&self) -> Option<CatalogTrack> {
        let mut track = CatalogTrack::unresolved(self.track_id?);
        if let Some(title) = self.title.as_ref().filter(|title| !title.is_empty()) {
            track.title = title.clone();
        }
        let reference = |name: &String| CollectionReference {
            id: None,
            name: name.clone(),
        };
        track.artists = self.artist.iter().map(reference).collect();
        track.album = self.album.as_ref().map(reference);
        track.duration_secs = self.duration_secs;
        track.artwork_url = self.external_artwork_url.clone();
        Some(track)
    }

    pub fn queue_item(&self) -> QueueItem {
        match self.catalog_track() {
            Some(track) => QueueItem::Online(Box::new(track.into_queue_track())),
            None => QueueItem::Source(QueueSource {
                path: self.source_path.clone(),
                source_key: None,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_queue_uses_the_provider_identity_instead_of_the_expired_url() {
        let track: Track = serde_json::from_value(serde_json::json!({
            "id": 1, "track_id": "qq:003ABCD1234567", "source_path": "https://example.invalid/expired",
            "artist": "Singer", "album": "Album", "duration_secs": 60.0, "has_cover_art": false
        })).unwrap();
        let QueueItem::Online(online) = track.queue_item() else {
            panic!("expected a provider track");
        };
        assert_eq!(Some(online.id), track.track_id);
        assert_eq!(online.artist, "Singer");
        assert_eq!(online.album, "Album");
        assert_eq!(online.duration_secs, 60.0);
        assert!(!online.title.contains("expired"));
    }

    #[test]
    fn provider_identity_survives_url_rotation_and_filter_uses_all_terms() {
        let track: Track = serde_json::from_value(serde_json::json!({
            "id": 1, "media_id": "old-media", "track_id": "ncm:42",
            "source_path": "https://example.invalid/expired", "title": "Night Sky",
            "artist": "Singer", "album": "Moon", "duration_secs": 60.0, "has_cover_art": false
        }))
        .unwrap();
        let playback = Playback {
            track_id: Some(sumi_application::TrackId::Ncm(42)),
            media_id: Some("new-media".into()),
            ..Default::default()
        };
        assert!(track.current(&playback));
        let index = crate::track_filter::SearchIndex::build(
            [(
                0,
                [
                    track.title(),
                    track.artist.as_deref().unwrap(),
                    track.album.as_deref().unwrap(),
                ],
            )]
            .into_iter(),
        )
        .all_words();
        assert_eq!(index.matching("night moon"), [0]);
        assert!(index.matching("night sun").is_empty());
        assert!(index.matching("skySinger").is_empty());
    }
}
