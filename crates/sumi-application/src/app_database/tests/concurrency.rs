use super::*;
use std::{sync::mpsc, time::Duration};

fn fixture() -> (PathBuf, AppDatabase) {
    let root = std::env::temp_dir().join(format!("sumi-db-concurrency-{}", rand::random::<u64>()));
    fs::create_dir_all(&root).unwrap();
    let db = AppDatabase::open(root.join("app.db")).unwrap();
    (root, db)
}
fn input<'a>(path: &'a str, metadata: &'a TrackMetadata) -> MediaMetadataScanInput<'a> {
    MediaMetadataScanInput {
        source_path: path,
        metadata,
        codec: MediaCodecUpdate::Unchanged,
        duration_secs: None,
        sample_rate: None,
        channels: None,
        bitrate_bps: None,
        bits_per_sample: None,
        mtime: None,
        created_at: None,
        size_bytes: None,
        cover_art_file: None,
    }
}

#[test]
fn wal_reader_keeps_snapshot_without_blocking_writer() {
    let (root, db) = fixture();
    db.record_media_stub("first.wav").unwrap();
    let snapshot = db.read_snapshot("test WAL snapshot").unwrap();
    fn count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM media_items", [], |row| row.get(0))
            .unwrap()
    }
    assert_eq!(count(&snapshot), 1);
    std::thread::scope(|scope| {
        let (done, result) = mpsc::channel();
        let db_ref = &db;
        scope.spawn(move || {
            done.send(db_ref.record_media_stub("second.wav")).unwrap();
        });
        let completed = result.recv_timeout(Duration::from_secs(3));
        let observed = count(&snapshot);
        drop(snapshot);
        completed.unwrap().unwrap();
        assert_eq!(
            observed, 1,
            "multi-query readers must retain one committed snapshot"
        );
    });
    assert_eq!(db.list_media_items().unwrap().len(), 2);
    let writer = db.connection("held writer").unwrap();
    writer
        .execute_batch("BEGIN IMMEDIATE; DELETE FROM media_items")
        .unwrap();
    std::thread::scope(|scope| {
        let (done, result) = mpsc::channel();
        let db_ref = &db;
        scope.spawn(move || {
            done.send(db_ref.list_media_items()).unwrap();
        });
        let completed = result.recv_timeout(Duration::from_secs(3));
        writer.execute_batch("ROLLBACK").unwrap();
        drop(writer);
        assert_eq!(completed.unwrap().unwrap().len(), 2);
    });
    assert!(
        db.read_snapshot("read only")
            .unwrap()
            .execute("DELETE FROM media_items", [])
            .is_err()
    );
    drop(db);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn scan_filesystem_validation_leaves_database_available() {
    let (root, db) = fixture();
    std::thread::scope(|scope| {
        let (started, start) = mpsc::channel();
        let (release, proceed) = mpsc::channel();
        let db_ref = &db;
        let scan = scope.spawn(move || {
            let metadata = TrackMetadata::default();
            db_ref.record_local_scan_metadata_batch_checked_with_cover_cleanup(
                &[input("scanned.wav", &metadata)],
                &[],
                || {
                    started.send(()).unwrap();
                    proceed.recv_timeout(Duration::from_secs(3)).unwrap();
                    Ok(())
                },
            )
        });
        start.recv_timeout(Duration::from_secs(3)).unwrap();
        let (done, result) = mpsc::channel();
        scope.spawn(move || {
            db_ref.record_media_stub("unrelated.wav").unwrap();
            done.send(db_ref.list_media_items().unwrap().len()).unwrap();
        });
        let completed = result.recv_timeout(Duration::from_secs(2));
        release.send(()).unwrap();
        assert_eq!(completed.unwrap(), 1);
        scan.join().unwrap().unwrap();
    });
    assert_eq!(db.list_media_items().unwrap().len(), 2);
    drop(db);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn scan_cannot_publish_old_tags_after_file_saved_but_index_failed() {
    use crate::metadata::editor::{Fields, Snapshot, Version};
    let (root, db) = fixture();
    let path = root.join("edited.wav");
    fs::write(&path, b"old").unwrap();
    let source = path.to_string_lossy().into_owned();
    let metadata = TrackMetadata {
        title: Some("old".into()),
        ..Default::default()
    };
    let id = db
        .record_media_metadata(&source, &metadata, None, None, None)
        .unwrap();
    let root_id = db
        .upsert_library_root(
            None,
            &root.to_string_lossy(),
            LibraryRootSourceKind::Local,
            "test",
            LibraryRootScanStatus::Idle,
        )
        .unwrap();
    add_library_membership(&db, root_id, &id);
    let original = Snapshot {
        media_id: id.clone(),
        path: path.clone(),
        version: Version::read(&path).unwrap(),
        format: "wav".into(),
        fields: Fields::default(),
        cover: None,
    };
    db.connection("failure fixture").unwrap().execute_batch("CREATE TRIGGER fail_edit BEFORE UPDATE OF title ON media_items BEGIN SELECT RAISE(ABORT, 'index failed'); END;").unwrap();
    std::thread::scope(|scope| {
        let (started, start) = mpsc::channel();
        let (release, proceed) = mpsc::channel();
        let db_ref = &db;
        let path_ref = &path;
        let original_ref = &original;
        let edit = scope.spawn(move || {
            db_ref.commit_tag_edit(
                original_ref,
                &TrackMetadata {
                    title: Some("new".into()),
                    ..Default::default()
                },
                |_| {
                    started.send(()).unwrap();
                    proceed.recv_timeout(Duration::from_secs(3)).unwrap();
                    fs::write(path_ref, b"new file tags").unwrap();
                    Ok(())
                },
            )
        });
        start.recv_timeout(Duration::from_secs(3)).unwrap();
        let scan = scope.spawn(|| {
            db.record_local_scan_metadata_batch_checked_with_cover_cleanup(
                &[input(&source, &metadata)],
                &[],
                || original.version.verify(&path),
            )
        });
        release.send(()).unwrap();
        assert!(
            edit.join().unwrap().unwrap().is_err(),
            "file saved, index requires repair"
        );
        assert!(matches!(
            scan.join().unwrap(),
            Err(MediaMetadataBatchWriteError::Validation(_))
        ));
    });
    assert_eq!(fs::read(&path).unwrap(), b"new file tags");
    drop(db);
    fs::remove_dir_all(root).unwrap();
}
