use super::data::{Action, Snapshot, perform};
use anyhow::{Context, Result};
use futures_lite::future::{block_on, yield_now};
use std::{
    fs,
    future::Future,
    path::{Path, PathBuf},
    time::Duration,
};
use sumi_application::{
    app_database::{AppDatabase, LibraryRootRecord, LibraryRootScanStatus, LibraryRootSourceKind},
    application::{
        AppError, AppOptions, AppRuntime, AppServices,
        analysis::tasks::{
            LibraryScanProgress, LoudnessResult, TaskKind, TaskRecord, TaskResult, TaskStatus,
        },
    },
};

fn directory(label: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "sumi-native-roots-{label}-{}",
        rand::random::<u64>()
    ));
    assert!(
        !directory.exists(),
        "Refuse to overwrite existing test data"
    );
    fs::create_dir(&directory).unwrap();
    directory
}

fn write_wave(path: &Path) {
    // Untagged clips shorter than 30 seconds are deliberately excluded by the scanner.
    let sample_rate = 44_100_u32;
    let pcm_bytes = sample_rate * 40 * 2;
    let mut wave = Vec::with_capacity(44 + pcm_bytes as usize);
    wave.extend_from_slice(b"RIFF");
    wave.extend_from_slice(&(36 + pcm_bytes).to_le_bytes());
    wave.extend_from_slice(b"WAVEfmt ");
    wave.extend_from_slice(&16_u32.to_le_bytes());
    wave.extend_from_slice(&1_u16.to_le_bytes());
    wave.extend_from_slice(&1_u16.to_le_bytes());
    wave.extend_from_slice(&sample_rate.to_le_bytes());
    wave.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wave.extend_from_slice(&2_u16.to_le_bytes());
    wave.extend_from_slice(&16_u16.to_le_bytes());
    wave.extend_from_slice(b"data");
    wave.extend_from_slice(&pcm_bytes.to_le_bytes());
    wave.resize(44 + pcm_bytes as usize, 0);
    fs::write(path, wave).unwrap();
}

fn bounded<T>(future: impl Future<Output = T>) -> T {
    // The timer driver runs independently; service futures still use the native block_on seam.
    let timer = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .unwrap();
    let _entered = timer.enter();
    block_on(async {
        tokio::time::timeout(Duration::from_secs(30), future)
            .await
            .expect("root-manager contract exceeded 30 seconds")
    })
}

async fn completed_scan(app: &AppServices, task_id: u64) -> Result<Snapshot> {
    // Register before reading: completion between the read and changed() cannot be missed.
    let mut changes = app.subscribe()?;
    let snapshot = loop {
        let snapshot = perform(app, None).await?;
        let task = snapshot
            .tasks
            .iter()
            .find(|task| task.task_id == task_id)
            .context("admitted library scan disappeared")?;
        if task.status.is_terminal() {
            assert_eq!(task.status, TaskStatus::Success, "{task:?}");
            break snapshot;
        }
        changes.changed().await?;
    };
    // Terminal publication precedes the worker's permit drop; do not race the next admission.
    while app
        .diagnostics()
        .snapshot()?
        .result()
        .await?
        .analysis
        .library_scan_in_use_permits
        != 0
    {
        yield_now().await;
    }
    Ok(snapshot)
}

async fn after_scan_exit(app: &AppServices, action: impl Fn() -> Action) -> Result<Snapshot> {
    loop {
        match perform(app, Some(action())).await {
            // The permit can drop just before TaskOwner releases its root. These two
            // pre-mutation guards are the only failures that are safe to retry.
            Err(error)
                if matches!(error.downcast_ref::<AppError>(), Some(AppError::Conflict(message))
                    if message == "Library root already has an active scan"
                        || message == "Library root cannot be deleted while a scan is in progress") =>
            {
                yield_now().await;
            }
            result => return result,
        }
    }
}

fn task_ids(snapshot: &Snapshot) -> Vec<u64> {
    snapshot.tasks.iter().map(|task| task.task_id).collect()
}

#[test]
fn add_refresh_rescan_and_remove_use_real_scanner_without_deleting_audio() {
    let directory = directory("scan");
    let music = directory.join("music");
    fs::create_dir(&music).unwrap();
    let original = music.join("first.wav");
    write_wave(&original);
    let options = AppOptions::in_directory(directory.join("data"));
    disable_automatic(&options);
    let (owner, app) = AppRuntime::start(options.clone()).unwrap();

    let (root_id, first_task_id) = bounded(async {
        let empty = perform(&app, None).await.unwrap();
        assert!(empty.roots.is_empty() && empty.tasks.is_empty());
        let admitted = perform(
            &app,
            Some(Action::Add(vec![music.to_string_lossy().into_owned()])),
        )
        .await
        .unwrap();
        assert_eq!(admitted.roots.len(), 1);
        assert_eq!(admitted.tasks.len(), 1);
        let root_id = admitted.roots[0].root_id;
        let task = admitted.task(root_id).expect("typed admitted scan");
        let first_task_id = task.task_id;
        assert_eq!(task.task_type, TaskKind::LibraryScan);
        let finished = completed_scan(&app, first_task_id).await.unwrap();
        let root = &finished.roots[0];
        assert_eq!(root.root_id, root_id);
        assert_eq!(root.scan_status, LibraryRootScanStatus::Completed);
        assert_eq!(root.track_count, 1);
        assert!(root.last_scan_started_at_epoch_secs.is_some());
        assert!(root.last_scan_finished_at_epoch_secs.is_some());
        let Some(TaskResult::Library(progress)) = &finished.task(root_id).unwrap().result else {
            panic!("scan completion must retain its typed root identity");
        };
        assert_eq!((progress.scanned_files, progress.indexed_files), (1, 1));
        assert_eq!(progress.scan_status.as_deref(), Some("completed"));
        let catalog = app.library().catalog().unwrap().result().await.unwrap();
        assert_eq!(catalog.tracks.len(), 1);
        assert_eq!(catalog.tracks[0].file_name, "first.wav");
        assert_eq!(catalog.tracks[0].codec.as_deref(), Some("pcm_s16le"));
        (root_id, first_task_id)
    });

    let second = music.join("second.wav");
    fs::copy(&original, &second).unwrap();
    let retained_task_ids = bounded(async {
        // A catalog refresh must not accidentally turn into a filesystem rescan.
        let refreshed = perform(&app, None).await.unwrap();
        assert_eq!(task_ids(&refreshed), vec![first_task_id]);
        assert_eq!(refreshed.roots[0].track_count, 1);
        assert_eq!(
            app.library()
                .catalog()
                .unwrap()
                .result()
                .await
                .unwrap()
                .tracks
                .len(),
            1
        );
        let rescanned = after_scan_exit(&app, || Action::Rescan(root_id, Default::default()))
            .await
            .unwrap();
        assert_eq!(rescanned.roots.len(), 1);
        assert_eq!(rescanned.tasks.len(), 2);
        let second_task_id = rescanned.task(root_id).unwrap().task_id;
        assert!(second_task_id > first_task_id);
        let finished = completed_scan(&app, second_task_id).await.unwrap();
        assert_eq!(finished.roots[0].root_id, root_id);
        assert_eq!(finished.roots[0].track_count, 2);
        assert_eq!(
            finished.roots[0].display_name,
            refreshed.roots[0].display_name
        );
        let catalog = app.library().catalog().unwrap().result().await.unwrap();
        assert_eq!(catalog.tracks.len(), 2);
        assert!(
            catalog
                .tracks
                .iter()
                .any(|track| track.file_name == "second.wav")
        );
        let ids = task_ids(&finished);
        let removed = after_scan_exit(&app, || Action::Remove(root_id))
            .await
            .unwrap();
        assert!(removed.roots.is_empty());
        assert_eq!(task_ids(&removed), ids);
        assert!(
            app.library()
                .catalog()
                .unwrap()
                .result()
                .await
                .unwrap()
                .tracks
                .is_empty()
        );
        for action in [
            Action::Rescan(root_id, Default::default()),
            Action::Remove(root_id),
            Action::Cancel(root_id),
        ] {
            assert!(
                perform(&app, Some(action)).await.is_err(),
                "deleted root ID must be rejected"
            );
        }
        assert_eq!(task_ids(&perform(&app, None).await.unwrap()), ids);
        ids
    });
    assert!(original.is_file() && second.is_file());
    assert_eq!(fs::metadata(&original).unwrap().len(), 44 + 44_100 * 40 * 2);
    owner.shutdown().unwrap();

    disable_automatic(&options);
    let (owner, app) = AppRuntime::start(options).unwrap();
    bounded(async {
        let reopened = perform(&app, None).await.unwrap();
        assert!(reopened.roots.is_empty());
        assert_eq!(task_ids(&reopened), retained_task_ids);
        assert!(
            app.library()
                .catalog()
                .unwrap()
                .result()
                .await
                .unwrap()
                .tracks
                .is_empty()
        );
    });
    owner.shutdown().unwrap();
    assert!(original.is_file() && second.is_file());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn removing_overlapping_parent_preserves_child_membership_and_persists_it() {
    let directory = directory("overlap");
    let music = directory.join("music");
    let child = music.join("child");
    fs::create_dir_all(&child).unwrap();
    let exclusive = music.join("exclusive.wav");
    let shared = child.join("shared.wav");
    write_wave(&exclusive);
    fs::copy(&exclusive, &shared).unwrap();
    let options = AppOptions::in_directory(directory.join("data"));
    disable_automatic(&options);
    let (owner, app) = AppRuntime::start(options.clone()).unwrap();
    let child_id = bounded(async {
        let parent = perform(
            &app,
            Some(Action::Add(vec![music.to_string_lossy().into_owned()])),
        )
        .await
        .unwrap();
        let parent_id = parent.roots[0].root_id;
        let parent = completed_scan(&app, parent.task(parent_id).unwrap().task_id)
            .await
            .unwrap();
        assert_eq!(parent.roots[0].track_count, 2);
        let added = perform(
            &app,
            Some(Action::Add(vec![child.to_string_lossy().into_owned()])),
        )
        .await
        .unwrap();
        assert_eq!(added.roots.len(), 2);
        let child_id = added
            .roots
            .iter()
            .find(|root| root.root_id != parent_id)
            .unwrap()
            .root_id;
        let child = completed_scan(&app, added.task(child_id).unwrap().task_id)
            .await
            .unwrap();
        assert_eq!(
            child
                .roots
                .iter()
                .find(|root| root.root_id == child_id)
                .unwrap()
                .track_count,
            1
        );
        assert_eq!(
            app.library()
                .catalog()
                .unwrap()
                .result()
                .await
                .unwrap()
                .tracks
                .len(),
            2
        );
        let removed = after_scan_exit(&app, || Action::Remove(parent_id))
            .await
            .unwrap();
        assert_eq!(removed.roots.len(), 1);
        assert_eq!(removed.roots[0].root_id, child_id);
        assert_eq!(removed.roots[0].track_count, 1);
        let catalog = app.library().catalog().unwrap().result().await.unwrap();
        assert_eq!(catalog.tracks.len(), 1);
        assert_eq!(catalog.tracks[0].file_name, "shared.wav");
        child_id
    });
    owner.shutdown().unwrap();
    assert!(exclusive.is_file() && shared.is_file());

    disable_automatic(&options);
    let (owner, app) = AppRuntime::start(options).unwrap();
    bounded(async {
        let reopened = perform(&app, None).await.unwrap();
        assert_eq!(reopened.roots.len(), 1);
        assert_eq!(reopened.roots[0].root_id, child_id);
        assert_eq!(reopened.roots[0].track_count, 1);
        let catalog = app.library().catalog().unwrap().result().await.unwrap();
        assert_eq!(catalog.tracks.len(), 1);
        assert_eq!(catalog.tracks[0].file_name, "shared.wav");
        assert!(
            perform(&app, Some(Action::Remove(child_id)))
                .await
                .unwrap()
                .roots
                .is_empty()
        );
        assert!(
            app.library()
                .catalog()
                .unwrap()
                .result()
                .await
                .unwrap()
                .tracks
                .is_empty()
        );
    });
    owner.shutdown().unwrap();
    assert!(exclusive.is_file() && shared.is_file());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn root_manager_keeps_remote_identity_and_rejects_unconfigured_rescan() {
    let directory = directory("identity");
    let music = directory.join("music");
    fs::create_dir(&music).unwrap();
    let options = AppOptions::in_directory(directory.join("data"));
    // Seed persisted identities before startup, without creating any remote request or scan.
    let database = AppDatabase::open(&options.paths.app_db_path).unwrap();
    let local_id = database
        .upsert_library_root(
            None,
            &music.canonicalize().unwrap().to_string_lossy(),
            LibraryRootSourceKind::Local,
            "Custom local name",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let remote_id = database
        .upsert_library_root(
            Some("fixture-source"),
            "https://fixture.invalid/music",
            LibraryRootSourceKind::WebDav,
            "Not a local root",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    drop(database);
    disable_automatic(&options);
    let (owner, app) = AppRuntime::start(options).unwrap();
    bounded(async {
        let initial = perform(&app, None).await.unwrap();
        assert_eq!(initial.roots.len(), 2);
        assert!(initial.roots.iter().any(|root| root.root_id == local_id));
        assert!(initial.tasks.is_empty());
        assert!(
            perform(&app, Some(Action::Rescan(remote_id, Default::default())))
                .await
                .is_err()
        );
        for id in [i64::MAX] {
            for action in [
                Action::Rescan(id, Default::default()),
                Action::Remove(id),
                Action::Cancel(id),
            ] {
                assert!(perform(&app, Some(action)).await.is_err());
            }
        }
        for path in ["", "   ", "https://fixture.invalid/music"] {
            assert_eq!(
                perform(&app, Some(Action::Add(vec![path.into()])))
                    .await
                    .unwrap()
                    .failures
                    .len(),
                1
            );
        }
        assert!(perform(&app, Some(Action::Cancel(local_id))).await.is_err());
        let unchanged = perform(&app, None).await.unwrap();
        assert!(unchanged.tasks.is_empty());
        assert_eq!(unchanged.roots.len(), 2);
        assert_eq!(
            unchanged
                .roots
                .iter()
                .find(|r| r.root_id == local_id)
                .unwrap()
                .display_name,
            "Custom local name"
        );
        let all = app.library().roots().unwrap().result().await.unwrap();
        assert_eq!(all.len(), 2);
        let remote = all.iter().find(|root| root.root_id == remote_id).unwrap();
        assert_eq!(remote.source_kind, LibraryRootSourceKind::WebDav);
        assert_eq!(remote.source_key.as_deref(), Some("fixture-source"));
        assert_eq!(remote.display_name, "Not a local root");

        let admitted = perform(&app, Some(Action::Rescan(local_id, Default::default())))
            .await
            .unwrap();
        let finished = completed_scan(&app, admitted.task(local_id).unwrap().task_id)
            .await
            .unwrap();
        assert_eq!(
            finished
                .roots
                .iter()
                .find(|r| r.root_id == local_id)
                .unwrap()
                .display_name,
            "Custom local name"
        );
        let task = finished.task(local_id).unwrap();
        assert_eq!(task.status, TaskStatus::Success);
        assert!(perform(&app, Some(Action::Cancel(local_id))).await.is_err());
        let unchanged = perform(&app, None).await.unwrap();
        assert_eq!(task_ids(&unchanged), task_ids(&finished));
        assert_eq!(
            unchanged.task(local_id).unwrap().status,
            TaskStatus::Success
        );
    });
    owner.shutdown().unwrap();
    fs::remove_dir_all(directory).unwrap();
}

fn library_task(task_id: u64, root_id: i64) -> TaskRecord {
    TaskRecord {
        task_id,
        task_type: TaskKind::LibraryScan,
        source_path: "same-display-path".into(),
        store_result: true,
        status: TaskStatus::Success,
        created_at_epoch_secs: 1,
        updated_at_epoch_secs: 1,
        result: Some(TaskResult::Library(LibraryScanProgress {
            root_id,
            source_kind: "local".into(),
            source_key: None,
            display_name: "same-display-name".into(),
            scanned_files: 1,
            indexed_files: 1,
            removed_files: 0,
            scan_status: Some("completed".into()),
            partial_reason: None,
        })),
        error: None,
    }
}

#[test]
fn snapshot_task_matches_typed_root_identity_and_latest_task_id_not_row_order() {
    let mut old = library_task(2, 42);
    old.updated_at_epoch_secs = 100;
    let mut newest = library_task(9, 42);
    newest.source_path = "different-display-path".into();
    newest.status = TaskStatus::Error;
    newest.error = Some("newer scan failed".into());
    let mut missing_result = library_task(100, 42);
    missing_result.result = None;
    let mut wrong_kind = library_task(101, 42);
    wrong_kind.task_type = TaskKind::ScanLoudness;
    let mut wrong_result = library_task(102, 42);
    wrong_result.result = Some(TaskResult::Loudness(LoudnessResult {
        track_id: "42".into(),
        file_path: "same-display-path".into(),
        integrated_lufs: -14.,
        true_peak_dbtp: -1.,
        loudness_range: None,
        track_gain_db: 0.,
    }));
    let snapshot = Snapshot {
        roots: Vec::new(),
        tasks: vec![
            old,
            library_task(40, 43),
            missing_result,
            newest,
            wrong_kind,
            wrong_result,
        ],
        ..Default::default()
    };
    let task = snapshot.task(42).unwrap();
    assert_eq!(task.task_id, 9);
    assert_eq!(task.status, TaskStatus::Error);
    assert_eq!(task.error.as_deref(), Some("newer scan failed"));
    assert_eq!(snapshot.task(43).unwrap().task_id, 40);
    assert!(snapshot.task(44).is_none());
    assert!(Snapshot::default().task(42).is_none());
}

fn root(root_id: i64, scan_status: LibraryRootScanStatus) -> LibraryRootRecord {
    LibraryRootRecord {
        root_id,
        source_key: None,
        source_path: format!("D:/music/{root_id}"),
        source_kind: LibraryRootSourceKind::Local,
        display_name: format!("music-{root_id}"),
        scan_status,
        track_count: 3,
        last_scan_started_at_epoch_secs: None,
        last_scan_finished_at_epoch_secs: None,
        updated_at_epoch_secs: 0,
        cue_encoding: "auto".into(),
    }
}

#[test]
fn scanning_lock_requires_the_owner_to_exit_not_just_a_terminal_task() {
    let mut cancelled = library_task(5, 7);
    cancelled.status = TaskStatus::Canceled;
    // Cancelling is only a request: the root and its membership stay locked until
    // the application actually releases the scan owner.
    assert!(
        Snapshot {
            roots: Vec::new(),
            tasks: vec![cancelled],
            ..Default::default()
        }
        .scanning(&root(7, LibraryRootScanStatus::Scanning))
    );

    let mut running = library_task(5, 7);
    running.status = TaskStatus::Scanning;
    let live = Snapshot {
        roots: Vec::new(),
        tasks: vec![running],
        ..Default::default()
    };
    assert!(live.scanning(&root(7, LibraryRootScanStatus::Scanning)));
    assert_eq!(live.progress(7).map(|progress| progress.root_id), Some(7));
    let mut live = live;
    let mut pending = library_task(6, 7);
    pending.status = TaskStatus::Canceled;
    live.tasks.push(pending);
    assert!(
        live.cancellable(7),
        "a canceled rerun must not hide its running predecessor"
    );
    assert!(!live.cancellable(8));

    // A settled root with only a terminal record is free for rescan or removal.
    let settled = Snapshot {
        roots: Vec::new(),
        tasks: vec![library_task(5, 7)],
        ..Default::default()
    };
    assert!(!settled.scanning(&root(7, LibraryRootScanStatus::Completed)));
    assert!(!settled.cancellable(7));
    assert!(!Snapshot::default().scanning(&root(8, LibraryRootScanStatus::Completed)));
}

fn disable_automatic(options: &AppOptions) {
    fs::create_dir_all(&options.paths.app_data_dir).unwrap();
    fs::write(
        options.paths.app_data_dir.join("library-scan.json"),
        br#"{"scan_on_startup":false,"watch_folders":false}"#,
    )
    .unwrap();
}

#[test]
fn batch_add_reports_each_failure_and_keeps_valid_directories() {
    let directory = directory("batch");
    let options = AppOptions::in_directory(directory.join("data"));
    disable_automatic(&options);
    let (owner, app) = AppRuntime::start(options).unwrap();
    let a = directory.join("a");
    let b = directory.join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    bounded(async {
        let snapshot = perform(
            &app,
            Some(Action::Add(vec![
                a.to_string_lossy().into_owned(),
                "https://invalid.test".into(),
                directory.join("absent").to_string_lossy().into_owned(),
                b.to_string_lossy().into_owned(),
            ])),
        )
        .await
        .unwrap();
        assert_eq!(snapshot.failures.len(), 2);
        assert_eq!(snapshot.roots.len(), 2);
        for task in snapshot.tasks {
            completed_scan(&app, task.task_id).await.unwrap();
        }
    });
    owner.shutdown().unwrap();
    fs::remove_dir_all(directory).unwrap();
}
