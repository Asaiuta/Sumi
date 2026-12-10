//! Typed playback data shared by the application and the NCM wire protocols.

use crate::NcmApiError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NcmScrobbleResourceKind {
    Song,
    Dj,
}

impl NcmScrobbleResourceKind {
    pub(crate) const fn wire_value(self) -> &'static str {
        match self {
            Self::Song => "song",
            Self::Dj => "dj",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NcmScrobbleSourceKind {
    Track,
    Playlist,
    Album,
    Artist,
    Radio,
}

impl NcmScrobbleSourceKind {
    pub(crate) const fn wire_value(self) -> &'static str {
        match self {
            Self::Track => "track",
            Self::Playlist => "list",
            Self::Album => "album",
            Self::Artist => "artist",
            Self::Radio => "djradio",
        }
    }
}

/// One settled listening report. Playback-session and account ownership stay
/// with the application; this value contains only the captured report data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NcmScrobbleReport {
    pub resource_id: u64,
    pub resource_kind: NcmScrobbleResourceKind,
    pub played_seconds: u64,
    pub total_seconds: u64,
    pub source_id: u64,
    pub source_kind: NcmScrobbleSourceKind,
    pub bitrate: u32,
    pub level: String,
    /// NCM fee code. Only 1, 4, and 8 are recognized by the current protocol.
    pub fee: u8,
}

impl NcmScrobbleReport {
    pub(crate) fn validate(&self) -> Result<(), NcmApiError> {
        if self.resource_id == 0 || self.played_seconds == 0 {
            return Err(NcmApiError::InvalidRequest(
                "scrobble resource id and play time must be positive".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn normalized(&self) -> Self {
        let total_seconds = if self.total_seconds == 0 {
            self.played_seconds
        } else {
            self.total_seconds
        };
        Self {
            resource_id: self.resource_id,
            resource_kind: self.resource_kind,
            played_seconds: self.played_seconds.min(total_seconds),
            total_seconds,
            source_id: if self.source_id == 0 {
                self.resource_id
            } else {
                self.source_id
            },
            source_kind: self.source_kind,
            bitrate: if self.bitrate == 0 { 320 } else { self.bitrate },
            level: if self.level.is_empty() {
                "exhigh".to_owned()
            } else {
                self.level.clone()
            },
            fee: if matches!(self.fee, 1 | 4 | 8) {
                self.fee
            } else {
                0
            },
        }
    }
}
