//! Probe files and prepare artwork from immutable scan snapshots without catalog writes.
use super::super::{library::LibraryScanMode, library_scheduler::ScanIntent};
use super::{AnalysisCancelToken, AppError, estimated_metadata_bytes};
use crate::application::assets::local_cover::{
    LocalCoverArtFile, cached_cover_file_is_available, scan_cover_art_file_reference,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

const UNKNOWN_SONG_TITLE: &str = "Unknown Song";

pub(super) struct CoverPolicy {
    pub(super) max_bytes: u64,
    pub(super) cache_dir: PathBuf,
}

pub(super) struct ProbeContext {
    pub(super) snapshot: HashMap<String, ProbeSnapshotEntry>,
    pub(super) has_media_snapshot: bool,
    pub(super) intent: ScanIntent,
    pub(super) covers: CoverPolicy,
}

#[derive(Default)]
pub(super) struct ProbeSnapshotEntry {
    pub(super) media: Option<crate::app_database::LibraryScanSnapshotRecord>,
    pub(super) failure: Option<PreviousFailureState>,
}

#[derive(Clone, Copy)]
pub(super) struct PreviousFailureState {
    pub(super) mtime: f64,
    pub(super) size_bytes: u64,
    pub(super) attempts: u32,
    pub(super) retry_after_epoch_secs: u64,
}

impl PreviousFailureState {
    fn into_failure(self, source_path: String) -> crate::app_database::LocalMetadataProbeFailure {
        crate::app_database::LocalMetadataProbeFailure {
            source_path,
            mtime: self.mtime,
            size_bytes: self.size_bytes,
            attempts: self.attempts,
            retry_after_epoch_secs: self.retry_after_epoch_secs,
        }
    }
}

pub(super) struct ParsedTrack {
    pub(super) source_path: String,
    pub(super) codec: Option<String>,
    pub(super) probe_failure: Option<crate::app_database::LocalMetadataProbeFailure>,
    pub(super) clears_previous_failure: bool,

    pub(super) metadata: crate::decoder::TrackMetadata,
    pub(super) cover_art_file: Option<LocalCoverArtFile>,
    pub(super) duration_secs: Option<f64>,
    pub(super) sample_rate: Option<u32>,
    pub(super) channels: Option<usize>,
    pub(super) bitrate_bps: Option<f64>,
    pub(super) bits_per_sample: Option<u32>,
    pub(super) mtime: f64,
    pub(super) modified: Option<std::time::SystemTime>,
    pub(super) created_at: Option<f64>,
    pub(super) size: u64,
}

pub(super) enum ProbeResult {
    Seen(String),
    Failed {
        existing_media_id: Option<String>,
        failure: crate::app_database::LocalMetadataProbeFailure,
    },
    ResolvedIgnored {
        source_path: String,
        existing_media_id: Option<String>,
    },
    Parsed(Box<ParsedTrack>),
}

impl ParsedTrack {
    pub(super) fn estimated_batch_bytes(&self) -> usize {
        self.source_path.len()
            + self.codec.as_ref().map_or(0, String::len)
            + self
                .probe_failure
                .as_ref()
                .map_or(0, |failure| failure.source_path.len())
            + estimated_metadata_bytes(&self.metadata)
            + self.cover_art_file.as_ref().map_or(0, |cover| {
                cover.path.len()
                    + cover.mime_type.as_ref().map_or(0, String::len)
                    + std::mem::size_of::<LocalCoverArtFile>()
            })
            + std::mem::size_of::<Self>()
    }
}

impl ProbeResult {
    pub(super) fn estimated_batch_bytes(&self) -> usize {
        match self {
            ProbeResult::Seen(media_id) => media_id.len() + std::mem::size_of::<String>(),
            ProbeResult::Failed {
                failure,
                existing_media_id,
            } => {
                failure.source_path.len()
                    + existing_media_id.as_ref().map_or(0, String::len)
                    + std::mem::size_of::<Self>()
            }
            ProbeResult::ResolvedIgnored {
                source_path,
                existing_media_id,
            } => {
                source_path.len()
                    + existing_media_id.as_ref().map_or(0, String::len)
                    + std::mem::size_of::<Self>()
            }
            ProbeResult::Parsed(track) => track.estimated_batch_bytes(),
        }
    }
}

impl ProbeContext {
    pub(super) fn probe(
        &self,
        path: &Path,
        cancel_token: &AnalysisCancelToken,
    ) -> Result<Option<ProbeResult>, AppError> {
        cancel_token.check()?;
        let snapshot = &self.snapshot;
        let mode = self.intent.mode;
        let force_cover = self.intent.forces_cover(path);

        let source_path =
            local_scan_source_path_with_media(path, snapshot, self.has_media_snapshot);
        let previous_failure = snapshot.get(&source_path).and_then(|entry| entry.failure);
        let existing_media_id = || {
            snapshot
                .get(&source_path)
                .and_then(|entry| entry.media.as_ref())
                .map(|row| row.media_id.clone())
        };
        let resolved_ignored = || ProbeResult::ResolvedIgnored {
            source_path: source_path.clone(),
            existing_media_id: existing_media_id(),
        };
        let keep_failed = |failure| ProbeResult::Failed {
            existing_media_id: existing_media_id(),
            failure,
        };
        let keep_existing = || {
            previous_failure
                .map(|failure| keep_failed(failure.into_failure(source_path.clone())))
                .or_else(|| existing_scan_media(&source_path, snapshot))
        };

        let file_meta = match std::fs::metadata(path) {
            Ok(value) => value,
            Err(e) => {
                log::warn!(
                    "Skipping media file '{}' because metadata could not be read: {}",
                    source_path,
                    e
                );
                return Ok(keep_existing());
            }
        };
        let size = file_meta.len();
        let mtime = file_meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as f64)
            .unwrap_or(0.0);
        if size < 1024 {
            if previous_failure.is_some() {
                return Ok(Some(resolved_ignored()));
            }
            return Ok(existing_scan_media(&source_path, snapshot));
        }
        let now = now_epoch_secs();
        if let Some(failure) = previous_failure.filter(|failure| {
            mode == LibraryScanMode::Incremental
                && !force_cover
                && (failure.mtime - mtime).abs() < 1.0
                && failure.size_bytes == size
                && failure.retry_after_epoch_secs > now
        }) {
            return Ok(Some(keep_failed(failure.into_failure(source_path.clone()))));
        }
        let new_failure = || {
            crate::app_database::LocalMetadataProbeFailure::next_attempt(
                source_path.clone(),
                mtime,
                size,
                previous_failure
                    .map(|failure| (failure.mtime, failure.size_bytes, failure.attempts)),
                now,
            )
        };

        if let Some(existing) = snapshot
            .get(&source_path)
            .and_then(|entry| entry.media.as_ref())
        {
            let mtime_unchanged = existing.mtime.is_some_and(|old| (old - mtime).abs() < 1.0);
            let size_unchanged = existing.size_bytes == Some(size);
            if mode == LibraryScanMode::Incremental
                && !force_cover
                && mtime_unchanged
                && size_unchanged
                && previous_failure.is_none()
                && cached_cover_file_is_available(existing.cover_file_path.as_deref())
            {
                return Ok(Some(ProbeResult::Seen(existing.media_id.clone())));
            }
        }

        let local_metadata = match crate::metadata::read_local_metadata(&source_path) {
            Ok(value) => value,
            Err(error) => {
                log::warn!("Skipping media file '{}': {}", source_path, error);
                return Ok(Some(keep_failed(new_failure())));
            }
        };
        let probe_failed = local_metadata.probe_failed;
        let has_title = local_metadata
            .metadata
            .title
            .as_deref()
            .is_some_and(|title| !title.trim().is_empty());
        let duration_secs = local_metadata.duration_secs;
        let sample_rate = local_metadata.sample_rate;
        let channels = local_metadata.channels;
        let bitrate_bps = local_metadata.bitrate_bps;
        let bits_per_sample = local_metadata.bits_per_sample;

        if !has_title && duration_secs.is_some_and(|duration| duration < 30.0) {
            if probe_failed {
                return Ok(Some(keep_failed(new_failure())));
            }
            if previous_failure.is_some() {
                return Ok(Some(resolved_ignored()));
            }
            return Ok(None);
        }

        cancel_token.check()?;
        let mut metadata = local_metadata.metadata;
        let cover_art_file = scan_cover_art_file_reference(
            path,
            &source_path,
            &mut metadata,
            self.covers.max_bytes,
            &self.covers.cache_dir,
        );
        cancel_token.check()?;

        normalize_metadata(path, &mut metadata);

        let probe_failure = probe_failed.then(new_failure);
        Ok(Some(ProbeResult::Parsed(Box::new(ParsedTrack {
            codec: crate::metadata::read_local_codec(&source_path),
            probe_failure,
            clears_previous_failure: !probe_failed && previous_failure.is_some(),
            source_path,
            metadata,
            cover_art_file,
            duration_secs,
            sample_rate,
            channels,
            bitrate_bps,
            bits_per_sample,
            mtime,
            modified: file_meta.modified().ok(),
            created_at: file_meta
                .created()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs_f64()),
            size,
        }))))
    }
}

pub(super) fn normalize_metadata(path: &Path, metadata: &mut crate::decoder::TrackMetadata) {
    // Local catalog persistence has no lyric column. Keep lyrics in their asset owner.
    metadata.lyrics = None;
    let file_stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(UNKNOWN_SONG_TITLE);
    if metadata
        .title
        .as_deref()
        .is_none_or(|title| title.trim().is_empty())
    {
        metadata.title = Some(file_stem.to_string());
    }
    if metadata
        .artist
        .as_deref()
        .is_none_or(|artist| artist.trim().is_empty())
    {
        metadata.artist = None;
    }
    if metadata
        .album
        .as_deref()
        .is_none_or(|album| album.trim().is_empty())
    {
        metadata.album = None;
    }
}

pub(super) fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn existing_scan_media(
    source_path: &str,
    snapshot: &HashMap<String, ProbeSnapshotEntry>,
) -> Option<ProbeResult> {
    snapshot
        .get(source_path)
        .and_then(|entry| entry.media.as_ref())
        .map(|existing| ProbeResult::Seen(existing.media_id.clone()))
}

#[cfg(test)]
pub(super) fn local_scan_source_path(
    path: &Path,
    snapshot: &HashMap<String, ProbeSnapshotEntry>,
) -> String {
    let has_media_snapshot = snapshot.values().any(|entry| entry.media.is_some());
    local_scan_source_path_with_media(path, snapshot, has_media_snapshot)
}

fn local_scan_source_path_with_media(
    path: &Path,
    snapshot: &HashMap<String, ProbeSnapshotEntry>,
    has_media_snapshot: bool,
) -> String {
    let source_path = path.to_string_lossy().to_string();
    let has_media = |path: &str| {
        snapshot
            .get(path)
            .is_some_and(|entry| entry.media.is_some())
    };
    if !has_media_snapshot || has_media(&source_path) {
        return source_path;
    }

    match path.canonicalize() {
        Ok(value) => {
            let canonical_path = value.to_string_lossy().to_string();
            if has_media(&canonical_path) {
                canonical_path
            } else {
                source_path
            }
        }
        Err(_) => source_path,
    }
}
