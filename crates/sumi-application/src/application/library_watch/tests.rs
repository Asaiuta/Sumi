use super::*;
use crate::application::{AppOptions, AppRuntime};
use notify::event::{AccessKind, CreateKind, ModifyKind};

#[test]
fn storms_coalesce_with_maximum_delay_and_overflow_promotes_every_root() {
    let mut inbox = Inbox {
        roots: vec![(1, PathBuf::from("/music")), (2, PathBuf::from("/other"))],
        ..Default::default()
    };
    let now = Instant::now();
    for index in 0..10_000 {
        inbox.mark(
            1,
            LibraryScanMode::Incremental,
            now + Duration::from_millis(index),
        );
    }
    assert_eq!(inbox.dirty.len(), 1);
    assert_eq!(inbox.dirty[&1].deadline(), now + MAX_DELAY);
    assert!(!inbox.event(
        Ok(Event::new(EventKind::Access(AccessKind::Read)).add_path("/music/song.wav".into())),
        Path::new("/data")
    ));
    assert!(
        !inbox.event(
            Ok(Event::new(EventKind::Create(CreateKind::File))
                .add_path("/music/.temporary.wav".into())),
            Path::new("/data")
        )
    );
    assert!(!inbox.event(
        Ok(Event::new(EventKind::Modify(ModifyKind::Any)).add_path("/data/cache/song.wav".into())),
        Path::new("/data")
    ));
    assert!(
        !inbox.event(
            Ok(Event::new(EventKind::Modify(ModifyKind::Name(
                notify::event::RenameMode::Both
            )))
            .add_path("/music/.tagging.wav".into())
            .add_path("/music/song.tmp".into())),
            Path::new("/data")
        )
    );
    assert!(
        inbox.event(
            Ok(Event::new(EventKind::Modify(ModifyKind::Name(
                notify::event::RenameMode::Both
            )))
            .add_path("/music/old.wav".into())
            .add_path("/music/new.wav".into())),
            Path::new("/data")
        )
    );
    assert!(!inbox.topology_changed);
    assert!(inbox.event(Err(notify::Error::generic("overflow")), Path::new("/data")));
    assert_eq!(inbox.dirty.len(), 2);
    assert!(
        inbox
            .dirty
            .values()
            .all(|d| d.intent.mode == LibraryScanMode::Full)
    );
    assert!(
        inbox.event(
            Ok(
                Event::new(EventKind::Remove(notify::event::RemoveKind::Any))
                    .add_path("/music/album.v2".into())
            ),
            Path::new("/data")
        )
    );
    inbox.roots.push((3, PathBuf::from("/.workspace/music")));
    assert!(
        inbox.event(
            Ok(Event::new(EventKind::Create(CreateKind::File))
                .add_path("/.workspace/music/song.wav".into())),
            Path::new("/data")
        )
    );
    assert!(inbox.dirty.contains_key(&3));
}

async fn ready(state: &AppState, after: u64) {
    let mut ready = state.library_watch.ready.subscribe();
    tokio::time::timeout(Duration::from_secs(10), async {
        while *ready.borrow_and_update() <= after {
            ready.changed().await.unwrap();
        }
    })
    .await
    .expect("watch configuration did not complete");
}

async fn catalog_count(app: &AppServices, expected: usize) {
    let mut changes = app.subscribe().unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let catalog = app.library().catalog().unwrap().result().await.unwrap();
            if catalog.tracks.len() == expected {
                break;
            }
            changes.changed().await.unwrap();
        }
    })
    .await
    .expect("filesystem change did not reach catalog");
}

#[test]
fn watcher_root_query_retries_after_a_database_read_failure() {
    let directory =
        std::env::temp_dir().join(format!("sumi-watch-retry-{}", rand::random::<u64>()));
    let music = directory.join("music");
    std::fs::create_dir_all(&music).unwrap();
    crate::application::test_support::write_wave(&music.join("track.wav"), 31);

    let options = AppOptions::in_directory(directory.join("data"));
    let (owner, app) = AppRuntime::start(options.clone()).unwrap();
    let state = app.state().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    executor.block_on(ready(&state, 0));

    state
        .app_db
        .upsert_library_root(
            None,
            &music.to_string_lossy(),
            crate::app_database::LibraryRootSourceKind::Local,
            "Music",
            crate::app_database::LibraryRootScanStatus::Completed,
        )
        .unwrap();
    state.library_watch.changed.notify_one();
    executor.block_on(ready(&state, 1));
    let ready_before_failure = *state.library_watch.ready.borrow();

    let connection = rusqlite::Connection::open(&options.paths.app_db_path).unwrap();
    connection
        .create_collation("MEDIA_PATH", |left, right| {
            crate::app_database::media_id_for_path(left)
                .cmp(&crate::app_database::media_id_for_path(right))
        })
        .unwrap();
    connection
        .execute_batch("ALTER TABLE library_roots RENAME TO broken_library_roots")
        .unwrap();
    state.library_watch.changed.notify_one();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        *state.library_watch.ready.borrow(),
        ready_before_failure,
        "a failed root read must leave reconfiguration pending"
    );

    connection
        .execute_batch("ALTER TABLE broken_library_roots RENAME TO library_roots")
        .unwrap();
    state.library_watch.changed.notify_one();
    executor.block_on(async {
        ready(&state, ready_before_failure).await;
        let scan = app
            .analysis()
            .scan_library(super::super::analysis::LibraryScanRequest {
                path: music.to_string_lossy().into_owned(),
                source_key: None,
                display_name: None,
                mode: Default::default(),
            })
            .unwrap();
        scan.result().await.unwrap();
        catalog_count(&app, 1).await;
    });

    owner.shutdown().unwrap();
    drop(app);
    drop(state);
    drop(connection);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn real_watcher_add_rename_remove_offline_recovery_shutdown_and_startup() {
    let directory = std::env::temp_dir().join(format!("sumi-watch-{}", rand::random::<u64>()));
    let music = directory.join("music");
    std::fs::create_dir_all(&music).unwrap();
    let options = AppOptions::in_directory(directory.join("data"));
    let (owner, app) = AppRuntime::start(options.clone()).unwrap();
    let state = app.state().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    executor.block_on(async {
        ready(&state, 0).await;
        let before = *state.library_watch.ready.borrow();
        let first = app
            .analysis()
            .scan_library(super::super::analysis::LibraryScanRequest {
                path: music.to_string_lossy().into_owned(),
                source_key: None,
                display_name: None,
                mode: Default::default(),
            })
            .unwrap()
            .result()
            .await
            .unwrap();
        ready(&state, before).await;
        let audio = music.join("original.wav");
        crate::application::test_support::write_wave(&audio, 31);
        catalog_count(&app, 1).await;
        let mut modified = app.subscribe().unwrap();
        crate::application::test_support::write_wave(&audio, 33);
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let catalog = app.library().catalog().unwrap().result().await.unwrap();
                if catalog.tracks.len() == 1
                    && catalog.tracks[0].duration_secs.is_some_and(|v| v > 32.5)
                {
                    break;
                }
                modified.changed().await.unwrap();
            }
        })
        .await
        .expect("file content change did not update metadata");
        let renamed = music.join("renamed.wav");
        std::fs::rename(&audio, &renamed).unwrap();
        let mut changes = app.subscribe().unwrap();
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let catalog = app.library().catalog().unwrap().result().await.unwrap();
                if catalog.tracks.len() == 1 && catalog.tracks[0].file_name == "renamed.wav" {
                    break;
                }
                changes.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        let offline = directory.join("offline");
        std::fs::rename(&music, &offline).unwrap();
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let roots = app.library().roots().unwrap().result().await.unwrap();
                if roots.iter().any(|r| {
                    Some(r.root_id) == first.root_id
                        && r.scan_status == crate::app_database::LibraryRootScanStatus::Error
                }) {
                    break;
                }
                changes.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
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
        std::fs::rename(&offline, &music).unwrap();
        std::fs::remove_file(&renamed).unwrap();
        catalog_count(&app, 0).await;
        let album = music.join("album.v2");
        std::fs::create_dir(&album).unwrap();
        crate::application::test_support::write_wave(&album.join("track.wav"), 31);
        catalog_count(&app, 1).await;
        std::fs::remove_dir_all(&album).unwrap();
        catalog_count(&app, 0).await;
        let before = *state.library_watch.ready.borrow();
        app.library()
            .save_scan_settings(LibraryScanSettings {
                scan_on_startup: true,
                watch_folders: false,
            })
            .unwrap()
            .result()
            .await
            .unwrap();
        ready(&state, before).await;
        assert!(
            !app.library()
                .scan_settings()
                .unwrap()
                .result()
                .await
                .unwrap()
                .watch_folders
        );
    });
    owner.shutdown().unwrap();
    drop(state);
    crate::application::test_support::write_wave(&music.join("startup.wav"), 31);
    let (owner, app) = AppRuntime::start(options).unwrap();
    executor.block_on(catalog_count(&app, 1));
    assert!(
        !app.library()
            .scan_settings()
            .unwrap()
            .blocking_result()
            .unwrap()
            .watch_folders
    );
    let root = app.library().roots().unwrap().blocking_result().unwrap()[0].root_id;
    app.library()
        .delete_root(root)
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(matches!(
        app.analysis()
            .rescan_library(root, LibraryScanMode::Incremental)
            .unwrap()
            .blocking_result(),
        Err(AppError::NotFound(_))
    ));
    assert!(music.join("startup.wav").is_file());
    assert!(
        app.library()
            .roots()
            .unwrap()
            .blocking_result()
            .unwrap()
            .is_empty()
    );
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn cue_and_cover_events_keep_incremental_intent_and_both_rename_parents() {
    let mut inbox = Inbox {
        roots: vec![(1, PathBuf::from("/music"))],
        ..Default::default()
    };
    assert!(inbox.event(
        Ok(Event::new(EventKind::Modify(ModifyKind::Any)).add_path("/music/album.cue".into())),
        Path::new("/data")
    ));
    assert_eq!(inbox.dirty[&1].intent.mode, LibraryScanMode::Incremental);
    assert!(
        !inbox.dirty[&1]
            .intent
            .forces_cover(Path::new("/music/song.wav"))
    );
    assert!(
        inbox.event(
            Ok(Event::new(EventKind::Modify(ModifyKind::Name(
                notify::event::RenameMode::Both
            )))
            .add_path("/music/old/cover.jpg".into())
            .add_path("/music/new/cover.jpg".into())),
            Path::new("/data")
        )
    );
    let intent = &inbox.dirty[&1].intent;
    assert_eq!(intent.mode, LibraryScanMode::Incremental);
    assert!(intent.forces_cover(Path::new("/music/old/song.wav")));
    assert!(intent.forces_cover(Path::new("/music/new/song.wav")));
    assert!(!intent.forces_cover(Path::new("/music/other/song.wav")));
    inbox.event(
        Ok(
            Event::new(EventKind::Remove(notify::event::RemoveKind::Any))
                .add_path("/music/removed/cover.png".into()),
        ),
        Path::new("/data"),
    );
    assert!(
        inbox.dirty[&1]
            .intent
            .forces_cover(Path::new("/music/removed/song.wav"))
    );
    for index in 0..257 {
        inbox.event(
            Ok(Event::new(EventKind::Create(CreateKind::File))
                .add_path(PathBuf::from(format!("/music/{index}/cover.jpg")))),
            Path::new("/data"),
        );
    }
    assert_eq!(inbox.dirty.len(), 1);
    assert_eq!(inbox.dirty[&1].intent.mode, LibraryScanMode::Full);
}
