use super::*;
use crate::{
    TrackId,
    app_database::{LibraryRootScanStatus, LibraryRootSourceKind},
    download::{DownloadSettings, DownloadTrack},
};

fn persist_intent(state: &Arc<AppState>, root: i64, id: u64) {
    crate::application::downloads::enqueue_downloads(
        &state.app_db,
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
    let mut job = state.app_db.claim_download(None).unwrap().unwrap();
    job.root_id = Some(root);
    job.complete();
    assert!(state.app_db.store_download(&job).unwrap().is_some());
}

#[tokio::test]
async fn scan_retry_is_fair_deduplicated_and_has_only_one_waiter() {
    let directory = std::env::temp_dir().join(format!(
        "sumi-download-scan-drain-{}",
        rand::random::<u64>()
    ));
    let state = crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
    // Missing WebDAV credentials fail through the real rescan admission path.
    let unavailable = state
        .app_db
        .upsert_library_root(
            None,
            "/unconfigured",
            LibraryRootSourceKind::WebDav,
            "Unconfigured",
            LibraryRootScanStatus::Idle,
        )
        .unwrap();
    let removed = unavailable + 1000;
    persist_intent(&state, unavailable, 1);
    persist_intent(&state, unavailable, 2);
    persist_intent(&state, removed, 3);
    assert_eq!(
        state.app_db.download_scan_roots().unwrap(),
        vec![unavailable, removed]
    );
    let mut drain = ScanDrain::default();
    drain.admit(&state).await.unwrap();
    drain.admit(&state).await.unwrap();
    assert_eq!(drain.after_root, Some(unavailable));
    assert!(drain.current.is_some());
    assert!(matches!(
        drain.completed().await,
        Err(AppError::InvalidInput(_))
    ));
    drain.release();
    assert!(
        state
            .app_db
            .download_scan_roots()
            .unwrap()
            .contains(&unavailable)
    );
    drain.admit(&state).await.unwrap();
    assert_eq!(drain.after_root, Some(removed));
    drain.completed().await.unwrap();
    drain.release();
    assert_eq!(
        state.app_db.download_scan_roots().unwrap(),
        vec![unavailable]
    );
    drain.admit(&state).await.unwrap();
    assert!(drain.current.is_none());
    assert!(drain.retry_at >= Instant::now() + Duration::from_secs(59));
    drain.admit(&state).await.unwrap();
    assert!(drain.current.is_none());
    // Advance only the owner's retry deadline; no wall-clock sleep in the test.
    drain.retry_at = Instant::now();
    drain.admit(&state).await.unwrap();
    assert_eq!(drain.after_root, Some(unavailable));
    assert!(matches!(
        drain.completed().await,
        Err(AppError::InvalidInput(_))
    ));
    drain.release();
    state.closing.cancel();
    drop(state);
    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn an_empty_scan_queue_does_not_delay_new_downloads() {
    let directory =
        std::env::temp_dir().join(format!("sumi-download-scan-idle-{}", rand::random::<u64>()));
    let state = crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
    let mut drain = ScanDrain::default();
    drain.admit(&state).await.unwrap();
    assert!(drain.current.is_none());

    // These roots have been removed, so each waiter can discharge the intent
    // without a filesystem scan. An empty queue before or after a round may
    // accept newly published work immediately.
    for (root, track) in [(100, 1), (101, 2)] {
        persist_intent(&state, root, track);
        drain.admit(&state).await.unwrap();
        assert_eq!(drain.after_root, Some(root));
        assert!(drain.current.is_some());
        drain.completed().await.unwrap();
        drain.release();
        drain.admit(&state).await.unwrap();
        assert!(drain.current.is_none());
    }

    state.closing.cancel();
    drop(state);
    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn completed_scan_retains_changes_published_while_it_was_running() {
    let directory = std::env::temp_dir().join(format!(
        "sumi-download-scan-generation-{}",
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(directory.join("music")).unwrap();
    let state = crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
    let root = state
        .app_db
        .upsert_library_root(
            None,
            &directory.join("music").to_string_lossy(),
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Idle,
        )
        .unwrap();
    persist_intent(&state, root, 1);
    let mut drain = ScanDrain::default();
    drain.admit(&state).await.unwrap();
    // The waiter captures the file mutation generation when admitted.
    persist_intent(&state, root, 2);
    state.downloads.files.invalidate([TrackId::Ncm(2)]);
    tokio::time::timeout(Duration::from_secs(5), drain.completed())
        .await
        .unwrap()
        .unwrap();
    drain.release();
    assert_eq!(state.app_db.download_scan_roots().unwrap(), vec![root]);
    // The next round, with no intervening mutation, may discharge the intent.
    drain.after_root = None;
    drain.admit(&state).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), drain.completed())
        .await
        .unwrap()
        .unwrap();
    drain.release();
    assert!(state.app_db.download_scan_roots().unwrap().is_empty());
    state.closing.cancel();
    state.library_scans.close();
    state.library_scans.drain().await.unwrap();
    drop(state);
    let _ = std::fs::remove_dir_all(directory);
}
