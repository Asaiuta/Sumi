use super::*;
use crate::{
    app_database::{LibraryRootScanStatus, LibraryRootSourceKind},
    application::{AppOptions, AppRuntime, AppServices, playback::LoadTrack},
    decoder::TrackMetadata,
};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

struct Fixture {
    dir: PathBuf,
    owner: Option<AppRuntime>,
    app: AppServices,
    ids: Vec<String>,
    files: Vec<PathBuf>,
}
impl Fixture {
    fn new() -> Self {
        let dir =
            std::env::temp_dir().join(format!("sumi-tag-service-{:016x}", rand::random::<u64>()));
        let music = dir.join("music");
        fs::create_dir_all(&music).unwrap();
        let options = AppOptions::in_directory(dir.join("data"));
        fs::create_dir_all(&options.paths.app_data_dir).unwrap();
        // This fixture owns scan publication. A startup scan must not replace
        // its memberships while files and the seen set are still being seeded.
        fs::write(
            options.paths.app_data_dir.join("library-scan.json"),
            br#"{"scan_on_startup":false,"watch_folders":false}"#,
        )
        .unwrap();
        let (owner, app) = AppRuntime::start(options).unwrap();
        let state = app.state().unwrap();
        let root = state
            .app_db
            .upsert_library_root(
                None,
                &music.to_string_lossy(),
                LibraryRootSourceKind::Local,
                "tags",
                LibraryRootScanStatus::Idle,
            )
            .unwrap();
        let mut ids = Vec::new();
        let mut files = Vec::new();
        for index in 0..2 {
            let file = music.join(format!("music-{index}.wav"));
            crate::application::test_support::write_wave(&file, 31);
            ids.push(
                state
                    .app_db
                    .record_media_metadata(
                        &file.to_string_lossy(),
                        &TrackMetadata {
                            title: Some("old".into()),
                            ..Default::default()
                        },
                        Some(31.),
                        Some(48000),
                        Some(1),
                    )
                    .unwrap(),
            );
            files.push(file);
        }
        state.app_db.begin_library_scan_seen_set(501).unwrap();
        state
            .app_db
            .mark_library_scan_seen_media_ids(501, &ids)
            .unwrap();
        state
            .app_db
            .finalize_library_root_scan(root, 501, 1)
            .unwrap();
        Self {
            dir,
            owner: Some(owner),
            app,
            ids,
            files,
        }
    }
    fn edit(&self, index: usize, title: &str) -> Edit {
        let snapshot = self
            .app
            .library()
            .read_tags(self.ids[index].clone())
            .unwrap()
            .blocking_result()
            .unwrap();
        let mut patch = Patch::default();
        patch.fields[0] = Some(title.into());
        Edit {
            media_id: snapshot.media_id,
            version: snapshot.version,
            patch,
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.take() {
            owner.shutdown().unwrap();
        }
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

#[test]
fn batch_preserves_identity_rejects_conflict_and_authoritatively_clears_database() {
    let fixture = Fixture::new();
    let first = fixture.edit(0, "新标题");
    let stale = fixture.edit(1, "must not save");
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(&fixture.files[1])
        .unwrap()
        .write_all(b"external change")
        .unwrap();
    let second_before = fs::read(&fixture.files[1]).unwrap();
    let results = fixture
        .app
        .library()
        .save_tags(vec![first, stale], Cancellation::default())
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(
        matches!(results[0].state, SaveState::Saved),
        "{:?}",
        results[0]
    );
    assert!(matches!(results[1].state, SaveState::Failed(_)));
    assert_eq!(fs::read(&fixture.files[1]).unwrap(), second_before);
    let media = fixture
        .app
        .library()
        .media(None)
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(
        media
            .iter()
            .find(|m| m.media_id == fixture.ids[0])
            .unwrap()
            .title
            .as_deref(),
        Some("新标题")
    );
    let clear = fixture.edit(0, "");
    let results = fixture
        .app
        .library()
        .save_tags(vec![clear], Cancellation::default())
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(matches!(results[0].state, SaveState::Saved));
    let media = fixture
        .app
        .library()
        .media(None)
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(
        media
            .iter()
            .find(|m| m.media_id == fixture.ids[0])
            .unwrap()
            .title
            .is_none()
    );
    assert!(
        fixture
            .app
            .library()
            .read_tags("unknown".into())
            .unwrap()
            .blocking_result()
            .is_err()
    );
    assert_eq!(
        fs::read_dir(fixture.files[0].parent().unwrap())
            .unwrap()
            .count(),
        2
    );
}

#[test]
fn duplicate_and_cancelled_batches_never_touch_files() {
    let fixture = Fixture::new();
    let edit = fixture.edit(0, "new");
    let before = fs::read(&fixture.files[0]).unwrap();
    assert!(
        fixture
            .app
            .library()
            .save_tags(vec![edit.clone(), edit.clone()], Cancellation::default())
            .is_err()
    );
    let cancel = Cancellation::default();
    cancel.cancel();
    let results = fixture
        .app
        .library()
        .save_tags(vec![edit], cancel)
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(matches!(results[0].state, SaveState::Failed(_)));
    assert_eq!(fs::read(&fixture.files[0]).unwrap(), before);
}

#[test]
fn canonical_paths_work_but_revoked_and_outside_roots_never_write() {
    let fixture = Fixture::new();
    let state = fixture.app.state().unwrap();
    let connection = rusqlite::Connection::open(&state.runtime_paths.app_db_path).unwrap();
    connection
        .create_collation("MEDIA_PATH", |left, right| {
            crate::app_database::media_id_for_path(left)
                .cmp(&crate::app_database::media_id_for_path(right))
        })
        .unwrap();
    let canonical = fixture.files[0].canonicalize().unwrap();
    connection
        .execute(
            "UPDATE media_items SET source_path = ?2 WHERE media_id = ?1",
            rusqlite::params![fixture.ids[0], canonical.to_string_lossy()],
        )
        .unwrap();
    let edit = fixture.edit(0, "must stay unchanged");
    let before = fs::read(&fixture.files[0]).unwrap();
    // Membership alone cannot authorize a source outside the recorded root.
    connection
        .execute(
            "UPDATE library_roots SET source_path = ?1",
            [fixture.dir.join("data").to_string_lossy()],
        )
        .unwrap();
    assert!(
        fixture
            .app
            .library()
            .read_tags(fixture.ids[0].clone())
            .unwrap()
            .blocking_result()
            .is_err()
    );
    connection
        .execute("DELETE FROM library_root_memberships", [])
        .unwrap();
    let results = fixture
        .app
        .library()
        .save_tags(vec![edit], Cancellation::default())
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(matches!(results[0].state, SaveState::Failed(_)));
    assert_eq!(fs::read(&fixture.files[0]).unwrap(), before);
}

#[test]
fn file_saved_index_failure_is_explicit_and_repair_never_rewrites_audio() {
    let fixture = Fixture::new();
    let state = fixture.app.state().unwrap();
    let revisions = || fixture.app.subscribe().unwrap().initial;
    let before_edit = revisions();
    let connection = rusqlite::Connection::open(&state.runtime_paths.app_db_path).unwrap();
    connection.execute_batch("CREATE TRIGGER fail_tag_index BEFORE UPDATE ON media_items BEGIN SELECT RAISE(FAIL, 'injected index failure'); END;").unwrap();
    let results = fixture
        .app
        .library()
        .save_tags(
            vec![fixture.edit(0, "saved on disk")],
            Cancellation::default(),
        )
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(
        matches!(results[0].state, SaveState::FileSavedIndexPending(_)),
        "{:?}",
        results[0]
    );
    let pending = revisions();
    assert_eq!(pending.history, before_edit.history);
    assert_eq!(pending.listening, before_edit.listening);
    let snapshot = fixture
        .app
        .library()
        .read_tags(fixture.ids[0].clone())
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(snapshot.fields.title, "saved on disk");
    let before = fs::read(&fixture.files[0]).unwrap();
    connection
        .execute_batch("DROP TRIGGER fail_tag_index;")
        .unwrap();
    let version = snapshot.version.clone();
    fixture
        .app
        .library()
        .refresh_tag_index(snapshot.media_id.clone())
        .unwrap()
        .blocking_result()
        .unwrap();
    let repaired = revisions();
    assert!(repaired.history > pending.history);
    assert!(repaired.listening > pending.listening);
    assert_eq!(fs::read(&fixture.files[0]).unwrap(), before);
    assert_eq!(Version::read(&fixture.files[0]).unwrap(), version);
    assert_eq!(
        fixture
            .app
            .library()
            .media(None)
            .unwrap()
            .blocking_result()
            .unwrap()
            .iter()
            .find(|m| m.media_id == snapshot.media_id)
            .unwrap()
            .title
            .as_deref(),
        Some("saved on disk")
    );
}

#[test]
#[ignore = "opens the real audio output device; run serially with local fixture"]
fn playing_and_paused_tracks_resume_position_after_file_replacement() {
    let fixture = Fixture::new();
    let playback = fixture.app.playback();
    playback
        .load(LoadTrack {
            path: fixture.files[0].to_string_lossy().into_owned(),
            source_key: None,
            autoplay: true,
        })
        .unwrap()
        .blocking_result()
        .unwrap();
    wait(&playback, |p| !p.is_loading && p.is_playing);
    for paused in [false, true] {
        playback.seek(8.).unwrap().blocking_result().unwrap();
        wait(&playback, |p| p.current_time >= 7.8);
        if paused {
            playback.pause().unwrap().blocking_result().unwrap();
        }
        let before = playback.snapshot().unwrap().blocking_result().unwrap();
        let results = fixture
            .app
            .library()
            .save_tags(
                vec![fixture.edit(
                    0,
                    if paused {
                        "paused edit"
                    } else {
                        "playing edit"
                    },
                )],
                Cancellation::default(),
            )
            .unwrap()
            .blocking_result()
            .unwrap();
        assert!(
            matches!(results[0].state, SaveState::Saved),
            "{:?}",
            results[0]
        );
        assert!(results[0].playback_error.is_none(), "{:?}", results[0]);
        let after = wait(&playback, |p| {
            !p.is_loading && (p.current_time - before.current_time).abs() < 1.
        });
        assert_eq!(after.is_playing, before.is_playing);
        assert_eq!(after.is_paused, before.is_paused);
    }

    // Windows sharing failures happen after suspension and must restore pause
    // state and position without replacing even one byte of the source.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&fixture.files[0])
            .unwrap();
        let before_file = fs::read(&fixture.files[0]).unwrap();
        let before = playback.snapshot().unwrap().blocking_result().unwrap();
        let results = fixture
            .app
            .library()
            .save_tags(vec![fixture.edit(0, "blocked")], Cancellation::default())
            .unwrap()
            .blocking_result()
            .unwrap();
        assert!(
            matches!(results[0].state, SaveState::Failed(_)),
            "{:?}",
            results[0]
        );
        assert!(results[0].playback_error.is_none(), "{:?}", results[0]);
        assert_eq!(fs::read(&fixture.files[0]).unwrap(), before_file);
        let after = wait(&playback, |p| {
            !p.is_loading && (p.current_time - before.current_time).abs() < 1.
        });
        assert_eq!(after.is_paused, before.is_paused);
        drop(held);
    }

    let state = fixture.app.state().unwrap();
    let worker = state.clone();
    let id = fixture.ids[0].clone();
    let resume = state
        .tag_jobs
        .spawn(async move { tag_edit::suspend(&worker, id).await })
        .unwrap()
        .blocking_result()
        .unwrap()
        .unwrap();
    playback
        .load(LoadTrack {
            path: fixture.files[1].to_string_lossy().into_owned(),
            source_key: None,
            autoplay: false,
        })
        .unwrap()
        .blocking_result()
        .unwrap();
    wait(&playback, |p| !p.is_loading);
    let worker = state.clone();
    state
        .tag_jobs
        .spawn(async move { tag_edit::restore(&worker, resume).await })
        .unwrap()
        .blocking_result()
        .unwrap();
    let after = playback.snapshot().unwrap().blocking_result().unwrap();
    assert!(
        crate::application::playback::source_access::same_media_identity(
            after.file_path.as_deref().unwrap(),
            &fixture.ids[1]
        )
    );
}

fn wait(
    service: &crate::application::playback::PlaybackService,
    accept: impl Fn(&crate::application::playback::PlaybackSnapshot) -> bool,
) -> crate::application::playback::PlaybackSnapshot {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let snapshot = service.snapshot().unwrap().blocking_result().unwrap();
        if accept(&snapshot) {
            return snapshot;
        }
        assert!(
            Instant::now() < deadline,
            "playback did not reach expected state: {snapshot:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
