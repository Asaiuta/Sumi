use super::{
    cue, discovery,
    probe::{
        local_scan_source_path, normalize_metadata, now_epoch_secs, CoverPolicy, ProbeContext,
        ProbeResult,
    },
    writer, LibraryScanMode,
};

use crate::app_database::{
    LibraryRootScanStatus, LibraryRootSourceKind, LibraryScanSnapshotRecord,
};
use crate::application::analysis::AnalysisCancelToken;
use crate::application::AppError;

use crossbeam::channel::bounded;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

fn unique_temp_dir(name: &str) -> std::path::PathBuf {
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "audio_player_library_scan_{}_{}_{}",
        name,
        std::process::id(),
        suffix
    ))
}

#[test]
fn unchanged_local_scan_marks_seen_when_file_backed_cover_exists() {
    let temp_dir = unique_temp_dir("cover_seen");
    fs::create_dir_all(&temp_dir).unwrap();
    let track_path = temp_dir.join("song.flac");
    fs::write(&track_path, vec![0_u8; 2048]).unwrap();
    let cover_path = temp_dir.join("cover.jpg");
    fs::write(&cover_path, [1_u8, 2, 3]).unwrap();
    let canonical_path = track_path
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let metadata = fs::metadata(&track_path).unwrap();
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as f64)
        .unwrap_or(0.0);
    let mut snapshot = HashMap::new();
    snapshot.insert(
        canonical_path.clone(),
        LibraryScanSnapshotRecord {
            media_id: "stored-legacy-media-id".to_string(),
            mtime: Some(mtime),
            size_bytes: Some(metadata.len()),
            cover_file_path: Some(cover_path.to_string_lossy().to_string()),
        },
    );

    let token = AnalysisCancelToken::new();
    let probe = ProbeContext {
        snapshot,
        probe_failures: HashMap::new(),
        mode: LibraryScanMode::Incremental,
        covers: CoverPolicy {
            max_bytes: 1024,
            cache_dir: temp_dir.join("cache"),
        },
    };
    let result = probe.probe(&track_path, &token).unwrap();

    assert!(
        matches!(result, Some(ProbeResult::Seen(media_id)) if media_id == "stored-legacy-media-id")
    );
    let _ = fs::remove_dir_all(temp_dir);
}

#[test]
fn local_scan_source_path_skips_canonicalize_for_empty_snapshot() {
    let path = Path::new("D:/Music/Artist/Track.flac");
    let snapshot = HashMap::new();

    assert_eq!(
        local_scan_source_path(path, &snapshot),
        path.to_string_lossy()
    );
}

#[test]
fn local_scan_source_path_falls_back_to_snapshot_canonical_identity() {
    let temp_dir = unique_temp_dir("canonical_fallback");
    fs::create_dir_all(&temp_dir).unwrap();
    let track_path = temp_dir.join("song.flac");
    fs::write(&track_path, vec![0_u8; 2048]).unwrap();
    let canonical_path = track_path
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let mut snapshot = HashMap::new();
    snapshot.insert(
        canonical_path.clone(),
        LibraryScanSnapshotRecord {
            media_id: "stored-media-id".to_string(),
            mtime: Some(0.0),
            size_bytes: Some(2048),
            cover_file_path: None,
        },
    );

    assert_eq!(
        local_scan_source_path(&track_path, &snapshot),
        canonical_path
    );

    let _ = fs::remove_dir_all(temp_dir);
}

#[test]
fn queued_parse_cannot_overwrite_a_changed_file() {
    let directory = unique_temp_dir("stale_parse");
    fs::create_dir_all(&directory).unwrap();
    let audio = directory.join("song.wav");
    crate::application::test_support::write_wave(&audio, 31);
    let cancel = AnalysisCancelToken::new();
    let probe = ProbeContext {
        snapshot: HashMap::new(),
        probe_failures: HashMap::new(),
        mode: LibraryScanMode::Full,
        covers: CoverPolicy {
            max_bytes: 1024,
            cache_dir: directory.join("cache"),
        },
    };
    let parsed = probe.probe(&audio, &cancel).unwrap().unwrap();
    crate::application::test_support::write_wave(&audio, 32);
    let database = std::sync::Arc::new(crate::app_database::AppDatabase::in_memory().unwrap());
    database.begin_library_scan_seen_set(1).unwrap();
    let root_id = database
        .upsert_library_root(
            None,
            directory.to_str().unwrap(),
            LibraryRootSourceKind::Local,
            "test",
            LibraryRootScanStatus::Scanning,
        )
        .unwrap();
    let result = writer::commit_batch(
        &database,
        writer::ScanIdentity {
            task_id: 1,
            root_id,
        },
        &[parsed],
        &cancel,
    );
    assert!(result
        .err()
        .unwrap()
        .to_string()
        .contains("Media changed during scan"));
    assert!(database.list_media_items().unwrap().is_empty());
    drop(database);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn metadata_refresh_failure_preserves_existing_library_membership() {
    let temp_dir = unique_temp_dir("cover_missing");
    fs::create_dir_all(&temp_dir).unwrap();
    let track_path = temp_dir.join("song.flac");
    fs::write(&track_path, vec![0_u8; 2048]).unwrap();
    let canonical_path = track_path
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let metadata = fs::metadata(&track_path).unwrap();
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as f64)
        .unwrap_or(0.0);
    let mut snapshot = HashMap::new();
    snapshot.insert(
        canonical_path,
        LibraryScanSnapshotRecord {
            media_id: "stored-media-id".to_string(),
            mtime: Some(mtime),
            size_bytes: Some(metadata.len()),
            cover_file_path: Some(temp_dir.join("missing.jpg").to_string_lossy().to_string()),
        },
    );

    let token = AnalysisCancelToken::new();
    let probe = ProbeContext {
        snapshot,
        probe_failures: HashMap::new(),
        mode: LibraryScanMode::Incremental,
        covers: CoverPolicy {
            max_bytes: 1024,
            cache_dir: temp_dir.join("cache"),
        },
    };
    let result = probe.probe(&track_path, &token).unwrap();

    assert!(
        matches!(result, Some(ProbeResult::Failed { existing_media_id: Some(media_id), .. }) if media_id == "stored-media-id")
    );
    let _ = fs::remove_dir_all(temp_dir);
}

#[test]
fn failed_probe_preserves_only_this_roots_existing_memberships() {
    let database = std::sync::Arc::new(crate::app_database::AppDatabase::in_memory().unwrap());
    let root_id = database
        .upsert_library_root(
            None,
            "D:/music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Scanning,
        )
        .unwrap();
    let existing_path = "D:/music/existing.flac";
    let unrelated_path = "D:/music/other-root.flac";
    let existing_id = database.record_media_stub(existing_path).unwrap();
    let unrelated_id = database.record_media_stub(unrelated_path).unwrap();
    database.begin_library_scan_seen_set(72).unwrap();
    database
        .mark_library_scan_seen_media_ids(72, std::slice::from_ref(&existing_id))
        .unwrap();
    database.finalize_library_root_scan(root_id, 72, 1).unwrap();

    database.begin_library_scan_seen_set(73).unwrap();
    let now = now_epoch_secs();
    let existing_failure = crate::app_database::LocalMetadataProbeFailure::next_attempt(
        existing_path.into(),
        10.0,
        2048,
        None,
        now,
    );
    let unassociated_failure = crate::app_database::LocalMetadataProbeFailure::next_attempt(
        unrelated_path.into(),
        20.0,
        2048,
        None,
        now,
    );
    let token = AnalysisCancelToken::new();
    let batch = [
        ProbeResult::Failed {
            existing_media_id: Some(existing_id.clone()),
            failure: existing_failure,
        },
        ProbeResult::Failed {
            existing_media_id: None,
            failure: unassociated_failure,
        },
    ];
    writer::commit_batch(
        &database,
        writer::ScanIdentity {
            task_id: 73,
            root_id,
        },
        &batch,
        &token,
    )
    .unwrap();
    database
        .finalize_library_root_scan(root_id, 73, now)
        .unwrap();

    let snapshot = database.load_library_scan_snapshot(root_id).unwrap();
    assert_eq!(snapshot.len(), 1);
    assert!(snapshot
        .values()
        .any(|record| record.media_id == existing_id));
    assert!(!snapshot
        .values()
        .any(|record| record.media_id == unrelated_id));
    assert_eq!(
        database
            .load_local_metadata_probe_failures(root_id)
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn local_scan_walker_skips_symlink_directories() {
    let temp_dir = unique_temp_dir("walk");
    let nested_dir = temp_dir.join("nested");
    fs::create_dir_all(&nested_dir).unwrap();
    let track_path = nested_dir.join("song.flac");
    let text_path = nested_dir.join("notes.txt");
    fs::write(&track_path, b"fake audio").unwrap();
    fs::write(&text_path, b"not audio").unwrap();

    let linked_dir = temp_dir.join("linked");
    create_dir_symlink(&nested_dir, &linked_dir);

    let (tx, rx) = bounded(8);
    let token = AnalysisCancelToken::new();
    discovery::discover(temp_dir.to_str().unwrap(), &token, |path| {
        tx.send(path).unwrap();
        Ok(())
    })
    .unwrap();
    drop(tx);
    let mut paths = rx.iter().collect::<Vec<_>>();
    paths.sort();

    assert_eq!(paths, vec![track_path]);

    let _ = fs::remove_dir_all(temp_dir);
}

#[test]
fn local_scan_walker_skips_hidden_directories() {
    let temp_dir = unique_temp_dir("hidden_walk");
    let visible_dir = temp_dir.join("visible");
    let hidden_dir = temp_dir.join(".hidden");
    fs::create_dir_all(&visible_dir).unwrap();
    fs::create_dir_all(&hidden_dir).unwrap();
    let visible_track = visible_dir.join("song.flac");
    fs::write(&visible_track, b"fake audio").unwrap();
    fs::write(hidden_dir.join("hidden.flac"), b"fake audio").unwrap();

    let (tx, rx) = bounded(8);
    let token = AnalysisCancelToken::new();
    discovery::discover(temp_dir.to_str().unwrap(), &token, |path| {
        tx.send(path).unwrap();
        Ok(())
    })
    .unwrap();
    drop(tx);
    let paths = rx.iter().collect::<Vec<_>>();

    assert_eq!(paths, vec![visible_track]);

    let _ = fs::remove_dir_all(temp_dir);
}

#[test]
fn local_scan_walker_respects_cancellation() {
    let temp_dir = unique_temp_dir("cancel");
    fs::create_dir_all(&temp_dir).unwrap();
    fs::write(temp_dir.join("song.flac"), b"fake audio").unwrap();

    let (tx, rx) = bounded(8);
    let token = AnalysisCancelToken::new();
    token.cancel();
    let result = discovery::discover(temp_dir.to_str().unwrap(), &token, |path| {
        tx.send(path).unwrap();
        Ok(())
    });

    assert!(matches!(result, Err(AppError::Cancelled)));
    assert!(rx.is_empty());

    let _ = fs::remove_dir_all(temp_dir);
}

#[test]
fn missing_library_metadata_keeps_artist_and_album_empty() {
    let track_path = Path::new("D:/music/Example Song.flac");
    let mut metadata = crate::decoder::TrackMetadata::default();

    normalize_metadata(track_path, &mut metadata);

    assert_eq!(metadata.title.as_deref(), Some("Example Song"));
    assert_eq!(metadata.artist, None);
    assert_eq!(metadata.album, None);
}

#[test]
fn cue_preparation_is_read_only_and_commit_rejects_changed_audio() {
    let directory = unique_temp_dir("cue_stages");
    fs::create_dir_all(&directory).unwrap();
    let audio = directory.join("album.wav");
    crate::application::test_support::write_wave(&audio, 31);
    let cue_path = directory.join("album.cue");
    fs::write(
        &cue_path,
        "FILE \"album.wav\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"First\"\n    INDEX 01 00:00:00\n",
    )
    .unwrap();
    let database = crate::app_database::AppDatabase::in_memory().unwrap();
    database.begin_library_scan_seen_set(1).unwrap();
    let cancel = AnalysisCancelToken::new();
    let prepared = cue::prepare(
        &database,
        &directory,
        &cue_path,
        crate::cue_sheet::CueTextEncoding::Auto,
        &cancel,
    )
    .unwrap();
    assert_eq!(prepared.audio.len(), 1);
    assert!(database.list_media_items().unwrap().is_empty());

    crate::application::test_support::write_wave(&audio, 32);
    let error = writer::commit_cue(&database, 1, &prepared, &cancel).unwrap_err();
    assert!(error.to_string().contains("CUE audio file changed"));
    assert!(database.list_media_items().unwrap().is_empty());

    let prepared = cue::prepare(
        &database,
        &directory,
        &cue_path,
        crate::cue_sheet::CueTextEncoding::Auto,
        &cancel,
    )
    .unwrap();
    writer::commit_cue(&database, 1, &prepared, &cancel).unwrap();
    assert!(!database.list_media_items().unwrap().is_empty());
    drop(database);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn failed_worker_does_not_release_other_workers_before_join() {
    let (release, wait) = std::sync::mpsc::channel();
    let failed = std::thread::spawn(|| Err(AppError::Failed("probe failed".into())));
    let held = std::thread::spawn(move || {
        wait.recv().unwrap();
        Ok(())
    });
    let (completed, result) = std::sync::mpsc::channel();
    let owner = std::thread::spawn(move || {
        completed
            .send(super::join_local_scan_workers(vec![failed, held]))
            .unwrap();
    });
    let premature = result.recv_timeout(std::time::Duration::from_millis(50));
    release.send(()).unwrap();
    owner.join().unwrap();
    assert!(matches!(
        premature,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    assert!(
        matches!(result.recv().unwrap(), Err(AppError::Failed(message)) if message == "probe failed")
    );
}

#[cfg(unix)]
fn create_dir_symlink(target: &Path, link: &Path) {
    let _ = std::os::unix::fs::symlink(target, link);
}

#[cfg(windows)]
fn create_dir_symlink(target: &Path, link: &Path) {
    let _ = std::os::windows::fs::symlink_dir(target, link);
}
