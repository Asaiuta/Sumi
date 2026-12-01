//! Provider track metadata shared by storage, application services and adapters.
use crate::TrackId;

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

impl KugouQuality {
    pub fn rank(self) -> u8 {
        match self {
            Self::K128 => 0,
            Self::K320 => 1,
            Self::Flac => 2,
            Self::Flac24 => 3,
        }
    }
}
