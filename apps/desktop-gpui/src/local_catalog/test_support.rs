use super::{Library, Track};
use sumi_application::app_database::{
    LibraryRootRecord, LibraryRootScanStatus, LibraryRootSourceKind,
};
use sumi_application::library_catalog::LibraryFolderSummaryRecord;

pub(crate) fn track(track_key: i64, media_id: &str, file_name: &str) -> Track {
    sumi_application::library_catalog::LibraryTrackSummaryRecord {
        track_key,
        media_id: media_id.into(),
        source_path: String::new(),
        modified_at: None,
        created_at: None,
        title: None,
        artist: None,
        album: None,
        track_number: None,
        disc_number: None,
        file_name: file_name.into(),
        codec: None,
        folder_key: String::new(),
        folder_path: String::new(),
        folder_label: String::new(),
        duration_secs: None,
        sample_rate: None,
        bitrate_bps: None,
        bits_per_sample: None,
        has_cover_art: false,
        external_artwork_url: None,
        size_bytes: None,
        added_at_epoch_secs: 0,
        updated_at_epoch_secs: 0,
    }
}

pub(crate) fn library(
    tracks: Vec<Track>,
    folders: Vec<LibraryFolderSummaryRecord>,
    roots: Vec<LibraryRootRecord>,
) -> Library {
    sumi_application::application::library::LibraryCatalogRecord {
        stats: sumi_application::library_catalog::LibrarySummaryStatsRecord {
            total_count: tracks.len() as u64,
            total_size_bytes: 0,
            revision: "test".into(),
        },
        tracks: tracks.into(),
        folders: folders.into(),
        roots: roots.into(),
    }
}

pub(crate) fn folder(key: &str, path: &str) -> LibraryFolderSummaryRecord {
    sumi_application::library_catalog::LibraryFolderSummaryRecord {
        key: key.into(),
        label: path.rsplit(['/', '\\']).next().unwrap_or(path).into(),
        path: path.into(),
        count: 0,
    }
}

pub(crate) fn root(source_kind: LibraryRootSourceKind, source_path: &str) -> LibraryRootRecord {
    sumi_application::app_database::LibraryRootRecord {
        root_id: 0,
        source_key: None,
        source_path: source_path.into(),
        source_kind,
        cue_encoding: String::new(),
        display_name: source_path.into(),
        scan_status: LibraryRootScanStatus::Idle,
        track_count: 0,
        last_scan_started_at_epoch_secs: None,
        last_scan_finished_at_epoch_secs: None,
        updated_at_epoch_secs: 0,
    }
}
