//! Folder and physical-asset aggregation; all inputs are already-visible catalog facts.
use super::path::{split_source_path_for_library, stable_key_for_text};
use super::{LibraryFolderSummaryRecord, LibrarySummaryStatsRecord, LibraryTrackSummaryRecord};
use std::collections::{HashMap, HashSet};

#[derive(Clone)]
pub(crate) struct CatalogSummary {
    pub stats: LibrarySummaryStatsRecord,
    pub folders: Vec<LibraryFolderSummaryRecord>,
}

#[derive(Default)]
pub(crate) struct SummaryAccumulator {
    folder_counts: HashMap<String, LibraryFolderSummaryRecord>,
    assets: HashSet<String>,
    total_count: u64,
    total_size_bytes: u64,
}

impl SummaryAccumulator {
    pub(crate) fn observe(&mut self, source_path: &str, size_bytes: Option<u64>, asset_id: String) {
        self.total_count += 1;
        if self.assets.insert(asset_id) {
            self.total_size_bytes += size_bytes.unwrap_or(0);
        }
        let (folder_path, folder_label, _) = split_source_path_for_library(source_path);
        add_library_folder_summary(
            &mut self.folder_counts,
            &stable_key_for_text(&folder_path),
            &folder_path,
            &folder_label,
            1,
        );
    }

    pub(crate) fn finish(self, revision: String) -> CatalogSummary {
        CatalogSummary {
            stats: LibrarySummaryStatsRecord {
                total_count: self.total_count,
                total_size_bytes: self.total_size_bytes,
                revision,
            },
            folders: finish_library_folder_summaries(self.folder_counts),
        }
    }
}

fn add_library_folder_summary(
    folders: &mut HashMap<String, LibraryFolderSummaryRecord>,
    key: &str,
    path: &str,
    label: &str,
    track_count: u64,
) {
    let folder = folders
        .entry(key.to_owned())
        .or_insert_with(|| LibraryFolderSummaryRecord {
            key: key.to_owned(),
            label: if label.is_empty() {
                path.to_owned()
            } else {
                label.to_owned()
            },
            path: path.to_owned(),
            count: 0,
        });
    folder.count += track_count;
}

fn finish_library_folder_summaries(
    folders: HashMap<String, LibraryFolderSummaryRecord>,
) -> Vec<LibraryFolderSummaryRecord> {
    let mut folders = folders.into_values().collect::<Vec<_>>();
    folders.sort_by(|left, right| {
        left.label
            .to_lowercase()
            .cmp(&right.label.to_lowercase())
            .then_with(|| left.path.to_lowercase().cmp(&right.path.to_lowercase()))
    });
    folders
}

pub(crate) fn folders_for_tracks<'a>(
    tracks: impl IntoIterator<Item = &'a LibraryTrackSummaryRecord>,
) -> Vec<LibraryFolderSummaryRecord> {
    let mut folders = HashMap::new();
    for track in tracks {
        add_library_folder_summary(
            &mut folders,
            &track.folder_key,
            &track.folder_path,
            &track.folder_label,
            1,
        );
    }
    finish_library_folder_summaries(folders)
}

pub(super) fn unique_media_size_bytes<'a>(
    tracks: impl IntoIterator<Item = &'a LibraryTrackSummaryRecord>,
) -> u64 {
    let mut assets = HashSet::new();
    tracks
        .into_iter()
        .filter_map(|track| {
            // Stored media IDs already normalize path prefixes, separators and case.
            let asset_id = track
                .media_id
                .split_once(crate::cue_sheet::VIRTUAL_SOURCE_MARKER)
                .map_or(track.media_id.as_str(), |(physical, _)| physical);
            assets
                .insert(asset_id)
                .then_some(track.size_bytes.unwrap_or(0))
        })
        .sum()
}

/// Derive counts and revision from the same materialized catalog read.
pub(crate) fn stats_for_tracks(
    tracks: &[LibraryTrackSummaryRecord],
    revision: String,
) -> LibrarySummaryStatsRecord {
    let total_count = tracks.len() as u64;
    let total_size_bytes = unique_media_size_bytes(tracks);
    LibrarySummaryStatsRecord {
        total_count,
        total_size_bytes,
        revision,
    }
}
