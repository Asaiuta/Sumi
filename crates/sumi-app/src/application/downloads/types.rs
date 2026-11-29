use super::DownloadSettings;
use crate::application::catalog::ProviderTrackMetadata;
use crate::TrackId;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const MAX_BATCH: usize = 200;
pub const MAX_PENDING: usize = 1000;
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DownloadTrack {
    pub track_id: TrackId,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_url: Option<String>,
    pub duration_secs: Option<f64>,
    #[serde(default)]
    pub download_max_level: Option<String>,
    #[serde(default)]
    pub provider_metadata: ProviderTrackMetadata,
}

impl DownloadTrack {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if !self.provider_metadata.matches_track(self.track_id) {
            return Err("Download provider metadata does not match the track identity".into());
        }
        if [&self.title, &self.artist, &self.album]
            .iter()
            .any(|v| v.len() > 4096 || v.contains('\0'))
            || self.cover_url.as_ref().is_some_and(|v| v.len() > 8192)
            || self.duration_secs.is_some_and(|v| !v.is_finite() || v < 0.)
        {
            return Err("Invalid download track metadata".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    Downloading,
    Paused,
    Done,
    Failed,
    Cancelled,
}
impl Status {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Downloading => "downloading",
            Self::Paused => "paused",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
    pub fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Downloading | Self::Paused)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DownloadJob {
    pub id: i64,
    pub track: DownloadTrack,
    pub quality: String,
    pub actual_quality: Option<String>,
    pub status: Status,
    pub user_id: Option<i64>,
    pub received: u64,
    pub total: Option<u64>,
    pub file_path: Option<PathBuf>,
    pub error: Option<String>,
    pub warning: Option<String>,
    pub(crate) generation: u64,
    pub(crate) settings: DownloadSettings,
    pub(crate) validator: Option<String>,
    pub(crate) extension: Option<String>,
    /// Only files created or replaced by this job may be removed with it.
    pub(crate) owned_files: Vec<super::files::OwnedFile>,
    pub(crate) root_id: Option<i64>,
    #[serde(default)]
    pub(crate) publication: Option<super::files::Publication>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filter {
    Pending,
    Errors,
    Done,
}
impl Filter {
    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Pending => "status IN ('queued','downloading','paused')",
            Self::Errors => "status IN ('failed','cancelled')",
            Self::Done => "status='done'",
        }
    }
}

#[derive(Serialize)]
pub struct DownloadPage {
    pub jobs: Vec<DownloadJob>,
    pub total: usize,
    pub active: usize,
    pub completed: usize,
}
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Pause,
    Resume,
    Cancel,
    Retry,
    Remove,
}
#[derive(Default, Debug, Serialize)]
pub struct Enqueued {
    pub added: usize,
    pub existing: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub job_id: i64,
    pub received: u64,
    pub total: u64,
}
