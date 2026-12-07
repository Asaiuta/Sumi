use super::*;
use crate::application::{
    AppOptions, AppRuntime, AppServices,
    analysis::{
        LibraryScanRequest,
        tasks::{CancelResult, TaskRecord},
    },
};
use std::{path::PathBuf, sync::mpsc, time::Duration};

struct Fixture {
    owner: Option<AppRuntime>,
    app: AppServices,
    state: Arc<AppState>,
    // Declared last: remove only after the retained database has been dropped.
    directory: TestDirectory,
}

struct TestDirectory(PathBuf);

impl std::ops::Deref for TestDirectory {
    type Target = std::path::Path;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

impl Fixture {
    fn new(concurrency: usize) -> Self {
        let directory =
            std::env::temp_dir().join(format!("sumi-scan-queue-{}", rand::random::<u64>()));
        let mut options = AppOptions::in_directory(directory.join("data"));
        options.limits.library_scan_max_concurrency = concurrency;
        std::fs::create_dir_all(&options.paths.app_data_dir).unwrap();
        std::fs::write(
            options.paths.app_data_dir.join("library-scan.json"),
            br#"{"scan_on_startup":false,"watch_folders":false}"#,
        )
        .unwrap();
        let (owner, app) = AppRuntime::start(options).unwrap();
        let state = app.state().unwrap();
        Self {
            directory: TestDirectory(directory),
            owner: Some(owner),
            app,
            state,
        }
    }

    fn request(&self, name: &str) -> LibraryScanRequest {
        let path = self.directory.join(name);
        std::fs::create_dir_all(&path).unwrap();
        LibraryScanRequest {
            path: path.to_string_lossy().into_owned(),
            display_name: None,
            source_key: None,
            mode: Default::default(),
        }
    }

    fn scan(&self, name: &str) -> StartedTask {
        self.app
            .analysis()
            .scan_library(self.request(name))
            .unwrap()
            .blocking_result()
            .unwrap()
    }

    fn task(&self, id: u64) -> TaskRecord {
        self.app
            .analysis()
            .task(id, TaskKind::LibraryScan)
            .unwrap()
            .blocking_result()
            .unwrap()
    }

    fn wait(&self, id: u64) -> TaskRecord {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(15), async {
                let mut subscription = self.app.subscribe().unwrap();
                loop {
                    let task = self
                        .app
                        .analysis()
                        .task(id, TaskKind::LibraryScan)
                        .unwrap()
                        .result()
                        .await
                        .unwrap();
                    // Observe actual exit, not only the task's terminal publication.
                    if task.status.is_terminal() && !self.state.analysis_tasks.token(id).is_some() {
                        return task;
                    }
                    subscription.changed().await.unwrap();
                }
            })
            .await
            .expect("scan did not exit")
        })
    }

    fn hold_next(&self) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered, started) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        self.state.library_scans.scheduler.lock().before_scan = Some(Box::new(move || {
            entered.send(()).unwrap();
            // Dropping the sender also releases the worker if a test assertion fails.
            let _ = wait.recv_timeout(Duration::from_secs(20));
        }));
        (started, release)
    }

    fn cancel(&self, id: u64) {
        assert_eq!(
            self.app
                .analysis()
                .cancel(id, TaskKind::LibraryScan)
                .unwrap()
                .blocking_result()
                .unwrap(),
            CancelResult::Canceled
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.take() {
            owner.shutdown().unwrap();
        }
    }
}

#[test]
fn full_rescan_reparses_unchanged_audio_and_pending_promotion_cannot_downgrade() {
    let fixture = Fixture::new(1);
    let request = fixture.request("music");
    let path = fixture.directory.join("music/tone.wav");
    crate::application::test_support::write_wave(&path, 31);
    let first = fixture.scan("music");
    assert_eq!(fixture.wait(first.task_id).status, TaskStatus::Success);
    let media = fixture.state.app_db.list_media_items().unwrap().remove(0);
    fixture
        .state
        .app_db
        .record_media_metadata(
            &media.source_path,
            &crate::decoder::TrackMetadata {
                title: Some("cached title".into()),
                ..Default::default()
            },
            media.duration_secs,
            media.sample_rate,
            media.channels.map(|v| v as usize),
        )
        .unwrap();
    let incremental = fixture.scan("music");
    assert_eq!(
        fixture.wait(incremental.task_id).status,
        TaskStatus::Success
    );
    assert_eq!(
        fixture.state.app_db.list_media_items().unwrap()[0]
            .title
            .as_deref(),
        Some("cached title")
    );
    let (entered, release) = fixture.hold_next();
    let blocker = fixture.scan("blocker");
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    let pending = fixture.scan("music");
    let promoted = fixture
        .app
        .analysis()
        .scan_library(LibraryScanRequest {
            mode: LibraryScanMode::Full,
            ..request
        })
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(promoted.task_id, pending.task_id);
    assert_eq!(fixture.scan("music").task_id, pending.task_id);
    release.send(()).unwrap();
    assert_eq!(fixture.wait(blocker.task_id).status, TaskStatus::Success);
    assert_eq!(fixture.wait(pending.task_id).status, TaskStatus::Success);
    let reread = fixture.state.app_db.list_media_items().unwrap();
    assert_eq!(reread.len(), 1);
    assert_eq!(reread[0].media_id, media.media_id);
    assert_eq!(reread[0].title.as_deref(), Some("tone"));
    let roots = fixture.state.app_db.list_library_roots().unwrap();
    assert_eq!(
        roots
            .iter()
            .find(|r| Some(r.root_id) == first.root_id)
            .unwrap()
            .track_count,
        1
    );
}

#[test]
fn queued_scans_are_bounded_and_duplicate_pending_requests_share_one_task() {
    let fixture = Fixture::new(1);
    let (entered, release) = fixture.hold_next();
    let first = fixture.scan("active");
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    let mut pending = Vec::new();
    for index in 0..MAX_PENDING_SCANS {
        let name = format!("pending-{index}");
        let task = fixture.scan(&name);
        assert_eq!(fixture.task(task.task_id).status, TaskStatus::Queued);
        assert_eq!(fixture.scan(&name).task_id, task.task_id);
        pending.push(task);
    }
    assert_eq!(
        fixture.state.library_scans.scheduler.lock().pending.len(),
        MAX_PENDING_SCANS
    );
    assert!(matches!(
        fixture
            .app
            .analysis()
            .scan_library(fixture.request("overflow"))
            .unwrap()
            .blocking_result(),
        Err(AppError::Busy)
    ));
    assert_eq!(
        fixture
            .app
            .library()
            .roots()
            .unwrap()
            .blocking_result()
            .unwrap()
            .len(),
        MAX_PENDING_SCANS + 1
    );
    for task in pending {
        fixture.cancel(task.task_id);
    }
    release.send(()).unwrap();
    assert_eq!(fixture.wait(first.task_id).status, TaskStatus::Success);
}

#[test]
fn same_root_rerun_waits_for_exit_and_preserves_fifo_between_eligible_roots() {
    let fixture = Fixture::new(1);
    let (entered, release) = fixture.hold_next();
    let first = fixture.scan("a");
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    let second = fixture.scan("b");
    let rerun = fixture.scan("a");
    assert_ne!(first.task_id, rerun.task_id);
    assert_eq!(fixture.scan("a").task_id, rerun.task_id);
    let (next_entered, next_release) = fixture.hold_next();
    release.send(()).unwrap();
    next_entered.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        fixture
            .state
            .library_scans
            .scheduler
            .lock()
            .running(second.root_id.unwrap())
    );
    assert_eq!(fixture.task(rerun.task_id).status, TaskStatus::Queued);
    next_release.send(()).unwrap();
    assert_eq!(fixture.wait(second.task_id).status, TaskStatus::Success);
    assert_eq!(fixture.wait(rerun.task_id).status, TaskStatus::Success);
}

#[test]
fn blocked_rerun_does_not_idle_an_available_slot() {
    let fixture = Fixture::new(2);
    let (entered, release) = fixture.hold_next();
    let first = fixture.scan("a");
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    let rerun = fixture.scan("a");
    let independent = fixture.scan("b");
    assert_eq!(
        fixture.wait(independent.task_id).status,
        TaskStatus::Success
    );
    assert_eq!(fixture.task(rerun.task_id).status, TaskStatus::Queued);
    release.send(()).unwrap();
    assert_eq!(fixture.wait(first.task_id).status, TaskStatus::Success);
    assert_eq!(fixture.wait(rerun.task_id).status, TaskStatus::Success);
}

#[test]
fn pending_cancel_and_root_removal_never_start_a_worker_or_delete_files() {
    let fixture = Fixture::new(1);
    let (entered, release) = fixture.hold_next();
    let active = fixture.scan("active");
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    let canceled = fixture.scan("canceled");
    fixture.cancel(canceled.task_id);
    assert_eq!(fixture.wait(canceled.task_id).status, TaskStatus::Canceled);
    let removed = fixture.scan("removed");
    let marker = fixture.directory.join("removed/keep.txt");
    std::fs::write(&marker, b"preserved").unwrap();
    fixture
        .app
        .library()
        .delete_root(removed.root_id.unwrap())
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(fixture.wait(removed.task_id).status, TaskStatus::Canceled);
    assert_eq!(std::fs::read(marker).unwrap(), b"preserved");
    assert!(
        fixture
            .state
            .library_scans
            .scheduler
            .lock()
            .pending
            .is_empty()
    );
    let roots = fixture
        .app
        .library()
        .roots()
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(
        !roots
            .iter()
            .any(|root| Some(root.root_id) == removed.root_id)
    );
    assert!(
        roots
            .iter()
            .find(|root| Some(root.root_id) == canceled.root_id)
            .unwrap()
            .last_scan_started_at_epoch_secs
            .is_none()
    );
    release.send(()).unwrap();
    assert_eq!(fixture.wait(active.task_id).status, TaskStatus::Success);
}

#[test]
fn running_cancellation_keeps_root_reserved_until_worker_exit() {
    let fixture = Fixture::new(1);
    let (entered, release) = fixture.hold_next();
    let first = fixture.scan("a");
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    fixture.cancel(first.task_id);
    assert!(matches!(
        fixture
            .app
            .library()
            .delete_root(first.root_id.unwrap())
            .unwrap()
            .blocking_result(),
        Err(AppError::Conflict(_))
    ));
    let rerun = fixture.scan("a");
    assert_eq!(fixture.task(rerun.task_id).status, TaskStatus::Queued);
    let roots = fixture
        .app
        .library()
        .roots()
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(
        roots[0].scan_status,
        crate::app_database::LibraryRootScanStatus::Scanning
    );
    release.send(()).unwrap();
    assert_eq!(fixture.wait(first.task_id).status, TaskStatus::Canceled);
    assert_eq!(fixture.wait(rerun.task_id).status, TaskStatus::Success);
}

#[test]
fn shutdown_cancels_pending_and_joins_the_running_worker() {
    let mut fixture = Fixture::new(1);
    let (entered, release) = fixture.hold_next();
    let first = fixture.scan("a");
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    let second = fixture.scan("b");
    let owner = fixture.owner.take().unwrap();
    let (finished, done) = mpsc::channel();
    let closing = fixture.state.closing.clone();
    let shutdown = std::thread::spawn(move || {
        owner.shutdown().unwrap();
        finished.send(()).unwrap();
    });
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(10), closing.cancelled())
                .await
                .unwrap();
        });
    assert!(
        done.try_recv().is_err(),
        "shutdown detached the held worker"
    );
    release.send(()).unwrap();
    done.recv_timeout(Duration::from_secs(15)).unwrap();
    shutdown.join().unwrap();
    for id in [first.task_id, second.task_id] {
        assert_eq!(
            fixture
                .state
                .analysis_tasks
                .read(id, TaskKind::LibraryScan)
                .unwrap()
                .status,
            TaskStatus::Canceled
        );
    }
    assert!(fixture.state.analysis_tasks.stats().active == 0);
    assert!(
        fixture
            .state
            .library_scans
            .scheduler
            .lock()
            .pending
            .is_empty()
    );
    assert!(
        fixture
            .state
            .library_scans
            .scheduler
            .lock()
            .running
            .is_empty()
    );
    assert!(
        fixture
            .state
            .app_db
            .list_library_roots()
            .unwrap()
            .iter()
            .all(|root| root.scan_status == crate::app_database::LibraryRootScanStatus::Canceled)
    );
}

#[test]
fn worker_panic_releases_capacity_and_runs_the_next_scan() {
    let fixture = Fixture::new(1);
    let (entered, started) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    fixture.state.library_scans.scheduler.lock().before_scan = Some(Box::new(move || {
        entered.send(()).unwrap();
        let _ = wait.recv_timeout(Duration::from_secs(20));
        panic!("injected scan panic");
    }));
    let first = fixture.scan("a");
    started.recv_timeout(Duration::from_secs(10)).unwrap();
    let next = fixture.scan("b");
    release.send(()).unwrap();
    assert_eq!(fixture.wait(first.task_id).status, TaskStatus::Error);
    assert_eq!(fixture.wait(next.task_id).status, TaskStatus::Success);
}

#[test]
fn rejected_supervisor_leaves_no_queued_task_or_owned_root() {
    let fixture = Fixture::new(1);
    fixture.state.library_scans.jobs.close();
    assert!(matches!(
        fixture
            .app
            .analysis()
            .scan_library(fixture.request("a"))
            .unwrap()
            .blocking_result(),
        Err(AppError::Closing)
    ));
    let tasks = fixture
        .app
        .analysis()
        .tasks(Some(TaskKind::LibraryScan), 10)
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].status, TaskStatus::Error);
    assert!(fixture.state.analysis_tasks.stats().active == 0);
    assert_eq!(
        fixture
            .app
            .library()
            .roots()
            .unwrap()
            .blocking_result()
            .unwrap()[0]
            .scan_status,
        crate::app_database::LibraryRootScanStatus::Error
    );
}

#[test]
fn scan_intent_merges_cover_directories_and_promotes_bounded_overflow() {
    let mut intent = ScanIntent::from(LibraryScanMode::Incremental);
    intent.force_cover_dir(std::path::Path::new("D:/Music/Album"));
    let mut rerun = ScanIntent::from(LibraryScanMode::Incremental);
    rerun.force_cover_dir(std::path::Path::new("D:/Music/Other"));
    intent.merge(rerun);
    assert!(intent.forces_cover(std::path::Path::new("D:/Music/Album/song.flac")));
    assert!(intent.forces_cover(std::path::Path::new("D:/Music/Other/song.flac")));
    assert_eq!(intent.mode, LibraryScanMode::Incremental);

    let mut full = ScanIntent::from(LibraryScanMode::Full);
    full.merge(intent);
    assert_eq!(full.mode, LibraryScanMode::Full);
    assert!(!full.forces_cover(std::path::Path::new("D:/Music/Album/song.flac")));

    let mut bounded = ScanIntent::from(LibraryScanMode::Incremental);
    for index in 0..=256 {
        bounded.force_cover_dir(std::path::Path::new(&format!("D:/Music/{index}")));
    }
    assert_eq!(bounded.mode, LibraryScanMode::Full);
}

#[test]
fn webdav_sources_with_same_path_remain_independent() {
    let fixture = Fixture::new(1);
    let root_id = fixture
        .state
        .app_db
        .upsert_library_root(
            Some("first"),
            "/music",
            crate::app_database::LibraryRootSourceKind::WebDav,
            "First",
            crate::app_database::LibraryRootScanStatus::Completed,
        )
        .unwrap();
    fixture
        .state
        .app_db
        .upsert_webdav_source(
            "second",
            "Second",
            &crate::webdav::WebDavConfig {
                base_url: "https://example.invalid/dav/".into(),
                username: None,
                password: None,
            },
            false,
        )
        .unwrap();
    let (entered, release) = fixture.hold_next();
    let blocker = fixture.scan("local");
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    let result = fixture
        .app
        .analysis()
        .scan_library(LibraryScanRequest {
            path: "/music".into(),
            display_name: None,
            source_key: Some("second".into()),
            mode: Default::default(),
        })
        .unwrap()
        .blocking_result();
    let second = result.unwrap();
    assert_ne!(second.root_id, Some(root_id));
    assert!(matches!(
        fixture
            .app
            .webdav()
            .save(crate::application::webdav::SaveSource {
                source_key: "second".into(),
                display_name: None,
                base_url: "https://example.invalid/changed".into(),
                username: None,
                password: None,
                make_default: false,
            })
            .unwrap()
            .blocking_result(),
        Err(AppError::Conflict(_))
    ));
    assert!(matches!(
        fixture
            .app
            .webdav()
            .delete("second".into())
            .unwrap()
            .blocking_result(),
        Err(AppError::Conflict(_))
    ));
    let root = fixture
        .state
        .app_db
        .library_root_by_identity(
            crate::app_database::LibraryRootSourceKind::WebDav,
            Some("first"),
            "/music",
        )
        .unwrap()
        .unwrap();
    assert_eq!(root.root_id, root_id);
    assert_eq!(root.source_key.as_deref(), Some("first"));
    assert_eq!(
        root.scan_status,
        crate::app_database::LibraryRootScanStatus::Completed
    );
    fixture.cancel(second.task_id);
    fixture.wait(second.task_id);
    fixture
        .app
        .library()
        .delete_root(second.root_id.unwrap())
        .unwrap()
        .blocking_result()
        .unwrap();
    let legacy = fixture
        .state
        .app_db
        .upsert_library_root(
            Some("second"),
            "legacy/",
            crate::app_database::LibraryRootSourceKind::WebDav,
            "Legacy",
            crate::app_database::LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let rescan = fixture
        .app
        .analysis()
        .rescan_library(legacy, LibraryScanMode::Full)
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(
        rescan.root_id,
        Some(legacy),
        "rescan must retain stored root identity"
    );
    fixture.cancel(rescan.task_id);
    fixture.wait(rescan.task_id);
    fixture
        .app
        .library()
        .delete_root(legacy)
        .unwrap()
        .blocking_result()
        .unwrap();
    fixture
        .app
        .webdav()
        .delete("second".into())
        .unwrap()
        .blocking_result()
        .unwrap();
    release.send(()).unwrap();
    fixture.wait(blocker.task_id);
}
