use super::CatalogError;
use crate::TrackId;

const MAX_COLLECTION_ID_BYTES: usize = 256;
pub(crate) const MAX_NORMALIZED_PAGE_SIZE: usize = 50;
pub(crate) const MAX_KUGOU_TRACK_PAGE_SIZE: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CollectionId {
    provider: Provider,
    kind: CollectionKind,
    native_id: String,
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

#[derive(Clone, Debug, PartialEq)]
pub struct CatalogTrack {
    pub id: TrackId,
    pub title: String,
    pub artists: Vec<CollectionReference>,
    pub album: Option<CollectionReference>,
    pub artwork_url: Option<String>,
    pub duration_secs: Option<f64>,
    pub quality_label: Option<String>,
    pub provider_metadata: ProviderTrackMetadata,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CollectionReference {
    pub id: Option<CollectionId>,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum ProviderTrackMetadata {
    #[default]
    Ncm,
    Qq {
        numeric_song_id: Option<String>,
        media_mid: Option<String>,
    },
    Kugou {
        album_audio_id: Option<String>,
        album_id: Option<String>,
        quality_hashes: Vec<KugouQualityHash>,
    },
}

impl ProviderTrackMetadata {
    pub fn for_track(track_id: TrackId) -> Self {
        match track_id {
            TrackId::Ncm(_) => Self::Ncm,
            TrackId::Qq(_) => Self::Qq {
                numeric_song_id: None,
                media_mid: None,
            },
            TrackId::Kugou(_) => Self::Kugou {
                album_audio_id: None,
                album_id: None,
                quality_hashes: Vec::new(),
            },
        }
    }

    pub fn matches_track(&self, track_id: TrackId) -> bool {
        matches!(
            (track_id, self),
            (TrackId::Ncm(_), Self::Ncm)
                | (TrackId::Qq(_), Self::Qq { .. })
                | (TrackId::Kugou(_), Self::Kugou { .. })
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KugouQuality {
    K128,
    K320,
    Flac,
    Flac24,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct KugouQualityHash {
    pub quality: KugouQuality,
    pub hash: [u8; 16],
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
