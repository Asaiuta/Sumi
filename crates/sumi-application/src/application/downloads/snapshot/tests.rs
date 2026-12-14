use super::*;
use crate::{
    download::{DownloadJob, DownloadSettings, DownloadTrack, OwnedFile, Published},
    stream_quality::{NcmQuality, StreamQuality},
};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("sumi-download-snapshot-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn claim_download(database: &AppDatabase, id: u64) -> DownloadJob {
    super::super::enqueue_downloads(
        database,
        vec![DownloadTrack {
            track_id: TrackId::Ncm(id),
            title: format!("Song {id}"),
            artist: "Artist".into(),
            album: "Album".into(),
            cover_url: None,
            duration_secs: None,
            download_max_level: None,
            provider_metadata: crate::track_metadata::ProviderTrackMetadata::Ncm,
        }],
        DownloadSettings::default(),
        None,
    )
    .unwrap();
    database.claim_download(None).unwrap().unwrap()
}

fn seed_file(database: &AppDatabase, directory: &Path, id: u64) -> DownloadJob {
    let mut job = claim_download(database, id);
    let path = directory.join(format!("{id}.mp3"));
    job.owned_files = vec![write_owned_file(path.clone(), b"ID3fixture")];
    job.file_path = Some(path);
    job.actual_quality = Some(StreamQuality::Ncm(NcmQuality::Lossless));
    job.complete();
    assert!(database.store_download(&job).unwrap().is_some());
    job
}

fn write_owned_file(path: PathBuf, contents: &[u8]) -> OwnedFile {
    std::fs::write(&path, contents).unwrap();
    let metadata = std::fs::metadata(&path).unwrap();
    OwnedFile {
        path,
        size: metadata.len(),
        modified: metadata.modified().unwrap(),
    }
}

#[test]
fn replacing_an_owned_path_revalidates_both_tracks() {
    let directory = Directory::new();
    let database = AppDatabase::in_memory().unwrap();
    let old = seed_file(&database, &directory.0, 1);
    let path = old.file_path.unwrap();
    let owner = FileSnapshot::default();
    let cancel = Cancellation::default();
    let initial = owner.read(&database, false, &cancel, &cancel).unwrap();
    assert_eq!(*initial.ids, HashSet::from([TrackId::Ncm(1)]));

    let mut replacement = claim_download(&database, 2);
    replacement.actual_quality = Some(StreamQuality::Ncm(NcmQuality::Lossless));
    let published = Published {
        owned: vec![write_owned_file(path.clone(), b"ID3replacement fixture")],
        path,
        warning: None,
    };
    super::super::completion::complete_publication(&database, &owner, &mut replacement, published)
        .unwrap();

    let incremental = owner.read(&database, false, &cancel, &cancel).unwrap();
    assert!(incremental.revision > initial.revision);
    assert_eq!(*incremental.ids, HashSet::from([TrackId::Ncm(2)]));
    let verified = owner.read(&database, true, &cancel, &cancel).unwrap();
    assert_eq!(incremental.ids, verified.ids);
}

#[tokio::test]
async fn task_notifications_reuse_service_snapshot_and_explicit_refresh_observes_disk() {
    let directory = Directory::new();
    let state = crate::application::test_support::test_app_state_for_analysis(&directory.0, 30, 1);
    let job = seed_file(&state.app_db, &directory.0, 1);
    let app = crate::application::AppServices::from_state(&state);
    let first = app
        .downloads()
        .downloaded_snapshot(false, Cancellation::default())
        .unwrap()
        .result()
        .await
        .unwrap();
    assert!(first.ids.contains(&TrackId::Ncm(1)));
    std::fs::remove_file(job.file_path.unwrap()).unwrap();
    for _ in 0..16 {
        state
            .changes
            .publish(&[crate::application::changes::Domain::Downloads]);
        let next = app
            .downloads()
            .downloaded_snapshot(false, Cancellation::default())
            .unwrap()
            .result()
            .await
            .unwrap();
        assert_eq!(first.revision, next.revision);
        assert!(Arc::ptr_eq(&first.ids, &next.ids));
    }
    // Explicit public lookup forces current fingerprints; ordinary revisions
    // do not masquerade as the time at which files were validated.
    assert!(
        app.downloads()
            .downloaded_ids()
            .unwrap()
            .result()
            .await
            .unwrap()
            .is_empty()
    );
    let refreshed = app
        .downloads()
        .downloaded_snapshot(false, Cancellation::default())
        .unwrap()
        .result()
        .await
        .unwrap();
    assert!(refreshed.ids.is_empty());
    assert!(refreshed.revision > first.revision);
    state.closing.cancel();
}

#[test]
fn full_refresh_verifies_download_records_in_bounded_pages() {
    let directory = Directory::new();
    let database = AppDatabase::in_memory().unwrap();
    seed_file(&database, &directory.0, 1);
    seed_file(&database, &directory.0, 2);
    seed_file(&database, &directory.0, 3);

    let ids =
        downloaded_files::available_ids_checked_with_page_size(&database, &|| Ok(()), 1).unwrap();

    assert_eq!(
        ids,
        HashSet::from([TrackId::Ncm(1), TrackId::Ncm(2), TrackId::Ncm(3)])
    );
}

#[test]
fn incremental_snapshot_revalidates_added_and_removed_tracks_only() {
    let directory = Directory::new();
    let database = AppDatabase::in_memory().unwrap();
    let owner = FileSnapshot::default();
    let cancel = Cancellation::default();
    let first = seed_file(&database, &directory.0, 1);
    owner.read(&database, false, &cancel, &cancel).unwrap();
    std::fs::remove_file(first.file_path.unwrap()).unwrap();
    let second = seed_file(&database, &directory.0, 2);
    owner.invalidate([TrackId::Ncm(2)]);
    let added = owner.read(&database, false, &cancel, &cancel).unwrap();
    assert_eq!(added.ids.len(), 2);
    std::fs::remove_file(second.file_path.unwrap()).unwrap();
    database.remove_download_record(second.id).unwrap();
    owner.invalidate([TrackId::Ncm(2)]);
    let removed = owner.read(&database, false, &cancel, &cancel).unwrap();
    assert_eq!(*removed.ids, HashSet::from([TrackId::Ncm(1)]));
    assert!(
        owner
            .read(&database, true, &cancel, &cancel)
            .unwrap()
            .ids
            .is_empty()
    );
}

#[test]
fn full_refresh_cannot_publish_over_a_concurrent_file_change() {
    let directory = Directory::new();
    let database = Arc::new(AppDatabase::in_memory().unwrap());
    let job = seed_file(&database, &directory.0, 1);
    let owner = Arc::new(FileSnapshot::default());
    let changed = owner.clone();
    let changed_database = database.clone();
    let changed_directory = directory.0.clone();
    *owner.before_publish.lock() = Some(Box::new(move || {
        std::fs::remove_file(job.file_path.unwrap()).unwrap();
        seed_file(&changed_database, &changed_directory, 2);
        changed.invalidate([TrackId::Ncm(1), TrackId::Ncm(2)]);
    }));
    let cancel = Cancellation::default();
    let result = owner.read(&database, true, &cancel, &cancel).unwrap();
    assert_eq!(*result.ids, HashSet::from([TrackId::Ncm(2)]));
    assert!(owner.state.lock().dirty.is_empty());
}

#[test]
fn cancelled_refresh_and_waiter_never_publish_partial_facts() {
    let directory = Directory::new();
    let database = AppDatabase::in_memory().unwrap();
    seed_file(&database, &directory.0, 1);
    seed_file(&database, &directory.0, 2);
    let checks = AtomicUsize::new(0);
    let result = downloaded_files::available_files_checked(&database, &|| {
        if checks.fetch_add(1, Ordering::Relaxed) == 2 {
            Err(AppError::Cancelled)
        } else {
            Ok(())
        }
    });
    assert!(matches!(result, Err(AppError::Cancelled)));
    assert_eq!(checks.load(Ordering::Relaxed), 3);
    let owner = Arc::new(FileSnapshot::default());
    let cancelled = Cancellation::default();
    let token = cancelled.clone();
    *owner.before_publish.lock() = Some(Box::new(move || token.cancel()));
    assert!(matches!(
        owner.read(&database, true, &cancelled, &Cancellation::default()),
        Err(AppError::Cancelled)
    ));
    assert!(owner.state.lock().verified.is_none());
    // A cancelled reader must not be stranded behind the verification owner.
    let _held = owner.verification.lock();
    assert!(matches!(
        owner.read(&database, true, &cancelled, &Cancellation::default()),
        Err(AppError::Cancelled)
    ));
}

#[test]
fn explicit_refresh_rejects_replaced_fingerprint() {
    let directory = Directory::new();
    let database = AppDatabase::in_memory().unwrap();
    let job = seed_file(&database, &directory.0, 1);
    let owner = FileSnapshot::default();
    let cancel = Cancellation::default();
    assert_eq!(
        owner
            .read(&database, false, &cancel, &cancel)
            .unwrap()
            .ids
            .len(),
        1
    );
    std::fs::write(job.file_path.unwrap(), b"a different replacement").unwrap();
    assert!(
        owner
            .read(&database, true, &cancel, &cancel)
            .unwrap()
            .ids
            .is_empty()
    );
}
