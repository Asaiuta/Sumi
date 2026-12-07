use super::CatalogError;
use crate::{TrackId, track_metadata::ProviderTrackMetadata};
use serde::{Deserialize, Serialize};

const MAX_COLLECTION_ID_BYTES: usize = 256;
pub(crate) const MAX_NORMALIZED_PAGE_SIZE: usize = 50;
pub(crate) const MAX_KUGOU_TRACK_PAGE_SIZE: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Provider {
    Ncm,
    Qq,
    Kugou,
}

impl Provider {
    pub(crate) fn for_track(track_id: TrackId) -> Self {
        match track_id {
            TrackId::Ncm(_) => Self::Ncm,
            TrackId::Qq(_) => Self::Qq,
            TrackId::Kugou(_) => Self::Kugou,
        }
    }

    fn page_size_limit(self, kind: CatalogKind) -> usize {
        match (self, kind) {
            // QQ albums return business error at 50 items and succeed at 30.
            // QQ artist searches use the reference 30-item limit. Live results
            // vary by keyword, so an upstream business error remains visible.
            (Self::Qq, CatalogKind::Album | CatalogKind::Artist) => 30,
            // Kugou track groups can expand beyond the ordinary result budget.
            (Self::Kugou, CatalogKind::Track) => 30,
            _ => MAX_NORMALIZED_PAGE_SIZE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CatalogKind {
    Track,
    Album,
    Artist,
    Playlist,
}

impl CatalogKind {
    pub(crate) fn collection_kind(self) -> Option<CollectionKind> {
        match self {
            Self::Track => None,
            Self::Album => Some(CollectionKind::Album),
            Self::Artist => Some(CollectionKind::Artist),
            Self::Playlist => Some(CollectionKind::Playlist),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CollectionKind {
    Album,
    Artist,
    Playlist,
}

impl CollectionKind {
    pub(crate) fn catalog_kind(self) -> CatalogKind {
        match self {
            Self::Album => CatalogKind::Album,
            Self::Artist => CatalogKind::Artist,
            Self::Playlist => CatalogKind::Playlist,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "CollectionIdFields")]
pub struct CollectionId {
    provider: Provider,
    kind: CollectionKind,
    native_id: String,
}

#[derive(Deserialize)]
struct CollectionIdFields {
    provider: Provider,
    kind: CollectionKind,
    native_id: String,
}

impl TryFrom<CollectionIdFields> for CollectionId {
    type Error = CatalogError;

    fn try_from(value: CollectionIdFields) -> Result<Self, Self::Error> {
        Self::new(value.provider, value.kind, value.native_id)
    }
}

impl CollectionId {
    pub fn new(
        provider: Provider,
        kind: CollectionKind,
        native_id: impl Into<String>,
    ) -> Result<Self, CatalogError> {
        let native_id = native_id.into();
        if native_id.trim().is_empty()
            || native_id.len() > MAX_COLLECTION_ID_BYTES
            || native_id.chars().any(char::is_control)
        {
            return Err(CatalogError::InvalidCollectionId);
        }

        let native_id = if provider == Provider::Ncm {
            if !native_id.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(CatalogError::InvalidCollectionId);
            }
            native_id
                .parse::<u64>()
                .ok()
                .filter(|id| *id > 0)
                .ok_or(CatalogError::InvalidCollectionId)?
                .to_string()
        } else {
            native_id
        };

        Ok(Self {
            provider,
            kind,
            native_id,
        })
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }

    pub fn kind(&self) -> CollectionKind {
        self.kind
    }

    pub fn native_id(&self) -> &str {
        &self.native_id
    }
}

#[cfg(test)]
mod collection_id_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn deserialization_validates_and_normalizes_collection_identity() {
        for (provider, native_id) in [
            (Provider::Ncm, "0".to_owned()),
            (Provider::Ncm, "album".to_owned()),
            (Provider::Qq, " ".to_owned()),
            (Provider::Kugou, "a\nb".to_owned()),
            (Provider::Qq, "x".repeat(MAX_COLLECTION_ID_BYTES + 1)),
        ] {
            let value = json!({"provider":provider, "kind":"Album", "native_id":native_id});
            assert!(serde_json::from_value::<CollectionId>(value).is_err());
        }
        let normalized: CollectionId = serde_json::from_value(json!({
            "provider":"Ncm", "kind":"Album", "native_id":"0007"
        }))
        .unwrap();
        assert_eq!(normalized.native_id(), "7");
        assert_eq!(
            serde_json::from_value::<CollectionId>(serde_json::to_value(&normalized).unwrap())
                .unwrap(),
            normalized
        );
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CatalogEntry {
    Track(CatalogTrack),
    Collection(CatalogCollection),
}

impl CatalogEntry {
    pub fn id(&self) -> CatalogId {
        match self {
            Self::Track(track) => CatalogId::Track(track.id),
            Self::Collection(collection) => CatalogId::Collection(collection.id.clone()),
        }
    }

    pub fn kind(&self) -> CatalogKind {
        match self {
            Self::Track(_) => CatalogKind::Track,
            Self::Collection(collection) => collection.id.kind.catalog_kind(),
        }
    }

    pub fn provider(&self) -> Provider {
        match self {
            Self::Track(track) => Provider::for_track(track.id),
            Self::Collection(collection) => collection.id.provider,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CatalogId {
    Track(TrackId),
    Collection(CollectionId),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CatalogCollection {
    pub id: CollectionId,
    pub title: String,
    pub related_artists: Vec<CollectionReference>,
    pub artwork_url: Option<String>,
    pub track_count: Option<u64>,
    pub album_count: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CatalogTrack {
    pub id: TrackId,
    pub title: String,
    pub artists: Vec<CollectionReference>,
    pub album: Option<CollectionReference>,
    pub artwork_url: Option<String>,
    pub duration_secs: Option<f64>,
    pub quality_label: Option<String>,
    pub provider_metadata: ProviderTrackMetadata,
    pub ncm: Option<NcmTrackDetails>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NcmTrackDetails {
    pub download_max_level: Option<crate::stream_quality::NcmQuality>,
    pub vip: bool,
    pub cloud: bool,
    pub alias: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_quality_label: Option<String>,
}

impl CatalogTrack {
    /// Identity-only rows acquire metadata when their playback source is resolved.
    pub fn unresolved(id: TrackId) -> Self {
        Self {
            id,
            title: format!("歌曲 {}", id.local()),
            artists: Vec::new(),
            album: None,
            artwork_url: None,
            duration_secs: None,
            quality_label: None,
            provider_metadata: ProviderTrackMetadata::for_track(id),
            ncm: matches!(id, TrackId::Ncm(_)).then(NcmTrackDetails::default),
        }
    }

    pub fn artist_names(&self) -> String {
        self.artists
            .iter()
            .map(|artist| artist.name.as_str())
            .collect::<Vec<_>>()
            .join(" / ")
    }

    pub fn album_name(&self) -> &str {
        self.album.as_ref().map_or("", |album| album.name.as_str())
    }

    pub fn into_queue_track(self) -> crate::application::queue::QueueTrack {
        let artist = self.artist_names();
        let album = self.album_name().to_owned();
        crate::application::queue::QueueTrack {
            id: self.id,
            metadata: self.provider_metadata,
            title: self.title,
            artist,
            album,
            duration_secs: self.duration_secs.unwrap_or_default(),
            artwork_url: self.artwork_url,
            display: TrackDisplay {
                artists: self.artists,
                album: self.album,
                alias: self
                    .ncm
                    .as_ref()
                    .map(|details| details.alias.clone())
                    .filter(|alias| !alias.is_empty()),
                cloud: self.ncm.is_some_and(|details| details.cloud),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CollectionReference {
    pub id: Option<CollectionId>,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackDisplay {
    pub artists: Vec<CollectionReference>,
    pub album: Option<CollectionReference>,
    pub alias: Option<String>,
    pub cloud: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CatalogQuery {
    provider: Provider,
    kind: CatalogKind,
    keywords: String,
    page_size: usize,
    generation: u64,
    account_revision: Option<u64>,
}

impl CatalogQuery {
    pub fn new(
        provider: Provider,
        kind: CatalogKind,
        keywords: impl Into<String>,
        requested_page_size: usize,
        generation: u64,
        account_revision: Option<u64>,
    ) -> Result<Self, CatalogError> {
        if requested_page_size == 0 {
            return Err(CatalogError::InvalidPageSize);
        }

        let keywords = keywords.into();
        let keywords = keywords.split_whitespace().collect::<Vec<_>>().join(" ");
        if keywords.is_empty() {
            return Err(CatalogError::EmptyKeywords);
        }

        Ok(Self {
            provider,
            kind,
            keywords,
            page_size: requested_page_size.min(provider.page_size_limit(kind)),
            generation,
            account_revision,
        })
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }

    pub fn kind(&self) -> CatalogKind {
        self.kind
    }

    pub fn keywords(&self) -> &str {
        &self.keywords
    }

    pub fn page_size(&self) -> usize {
        self.page_size
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn account_revision(&self) -> Option<u64> {
        self.account_revision
    }

    pub(crate) fn normalized_page_size_limit(&self) -> usize {
        if self.provider == Provider::Kugou && self.kind == CatalogKind::Track {
            MAX_KUGOU_TRACK_PAGE_SIZE
        } else {
            MAX_NORMALIZED_PAGE_SIZE
        }
    }
}
