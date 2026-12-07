impl LocalLyricLibrary {
    // Existing matching fixtures now execute the production refresh owner.
    fn read_for_test(
        &self,
        directories: &[String],
        identity: Identity<'_>,
        cancel: &Cancellation,
        closing: &Cancellation,
    ) -> Result<Option<CurrentLyrics>, AppError> {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let jobs = Jobs::new(runtime.handle().clone(), 2);
        runtime.block_on(async {
            let mut snapshot = self.snapshot(directories, &jobs, cancel, closing)?;
            if let Some(updated) = self.refreshed(&mut snapshot, cancel, closing).await? {
                snapshot = updated;
            }
            jobs.drain().await?;
            self.read(&snapshot, identity, cancel, closing)
        })
    }
}

use super::*;

struct Fixture(PathBuf, LocalLyricLibrary);
impl Fixture {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("sumi-lyric-library-{}", rand::random::<u64>()));
        fs::create_dir_all(&path).unwrap();
        Self(path, LocalLyricLibrary::default())
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn read(
        &self,
        id: Option<u64>,
        title: Option<&str>,
        artist: Option<&str>,
    ) -> Option<CurrentLyrics> {
        self.1
            .read_for_test(
                &[self.0.to_string_lossy().into_owned()],
                Identity { id, title, artist },
                &Cancellation::default(),
                &Cancellation::default(),
            )
            .unwrap()
    }

    fn expire_directory_validation(&self) {
        self.1.owner.lock().checked_at =
            Some(std::time::Instant::now() - DIRECTORY_RECHECK_INTERVAL - Duration::from_millis(1));
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn ttml(id: &str, title: &str, artist: &str, text: &str) -> String {
    format!(
        r#"<tt><head><meta key="ncmMusicId" value="{id}"/><meta key="musicName" value="{title}"/><meta key="artists" value="{artist}"/></head><body><p begin="1s" end="2s">{text}</p></body></tt>"#
    )
}

#[test]
fn exact_suffix_and_metadata_ids_prefer_ttml_and_reject_conflicts() {
    let f = Fixture::new();
    f.write("nested/artist/song.12345.lrc", "[00:01]LRC");
    f.write("123456.lrc", "[00:01]Wrong ID");
    assert_eq!(
        f.read(Some(12345), None, None).unwrap().lyrics[0].text,
        "LRC"
    );
    f.write("metadata.ttml", &ttml("12345", "Song", "Artist", "TTML"));
    f.1.invalidate();
    let found = f.read(Some(12345), None, None).unwrap();
    assert_eq!(found.source.as_deref(), Some("local-override:ttml"));
    assert_eq!(found.lyrics[0].text, "TTML");
    f.write("metadata.ttml", &ttml("999", "Song", "Artist", "Wrong"));
    assert_eq!(
        f.read(Some(12345), None, None).unwrap().lyrics[0].text,
        "LRC"
    );
    f.write("12345.ttml", &ttml("999", "Song", "Artist", "Conflicting"));
    f.1.invalidate();
    assert_eq!(
        f.read(Some(12345), Some("Song"), Some("Artist"))
            .unwrap()
            .lyrics[0]
            .text,
        "LRC"
    );
    assert!(f.read(Some(444), Some("Song"), Some("Artist")).is_none());
}

#[test]
fn local_title_requires_artist_and_rejects_equal_priority_ambiguity() {
    let f = Fixture::new();
    f.write("one.ttml", &ttml("1", "Song Name", "Singer / Guest", "one"));
    assert!(f.read(None, Some("Song Name"), None).is_none());
    assert!(f.read(None, Some("Song Name"), Some("Wrong")).is_none());
    assert_eq!(
        f.read(None, Some(" SONGname "), Some("Guest & Singer"))
            .unwrap()
            .lyrics[0]
            .text,
        "one"
    );
    f.write("two.ttml", &ttml("2", "Song Name", "Singer / Guest", "two"));
    f.1.invalidate();
    assert!(
        f.read(None, Some("song name"), Some("Singer / Guest"))
            .is_none()
    );
    fs::remove_file(f.0.join("one.ttml")).unwrap();
    fs::remove_file(f.0.join("two.ttml")).unwrap();
    f.write(
        "title.lrc",
        "[ti:Song Name]\n[ar:Singer]\n[00:01]tagged LRC",
    );
    f.1.invalidate();
    assert_eq!(
        f.read(None, Some("song name"), Some("Singer"))
            .unwrap()
            .lyrics[0]
            .text,
        "tagged LRC"
    );
}

#[test]
fn nested_changes_and_content_replacement_are_visible_without_idle_polling() {
    let f = Fixture::new();
    f.write("nested/1.lrc", "[00:01]before");
    assert_eq!(
        f.read(Some(1), None, None).unwrap().lyrics[0].text,
        "before"
    );
    f.write("nested/1.lrc", "[00:01]after");
    assert_eq!(f.read(Some(1), None, None).unwrap().lyrics[0].text, "after");
    f.write("nested/deeper/2.lrc", "[00:01]added");
    f.expire_directory_validation();
    assert_eq!(f.read(Some(2), None, None).unwrap().lyrics[0].text, "added");
    fs::remove_file(f.0.join("nested/1.lrc")).unwrap();
    f.expire_directory_validation();
    assert!(f.read(Some(1), None, None).is_none());
}

#[test]
fn ordered_directories_malformed_empty_missing_and_limits() {
    let a = Fixture::new();
    let b = Fixture::new();
    a.write("1.lrc", "[00:01]first");
    b.write("1.lrc", "[00:01]second");
    let cancel = Cancellation::default();
    let directories = vec![
        a.0.to_string_lossy().into_owned(),
        b.0.to_string_lossy().into_owned(),
    ];
    let read = || {
        a.1.read_for_test(
            &directories,
            Identity {
                id: Some(1),
                title: None,
                artist: None,
            },
            &cancel,
            &Cancellation::default(),
        )
    };
    assert_eq!(read().unwrap().unwrap().lyrics[0].text, "first");
    b.write("1.ttml", "<tt><p begin='1s'>malformed</tt>");
    a.1.invalidate();
    assert_eq!(read().unwrap().unwrap().lyrics[0].text, "first");
    b.write("1.ttml", &ttml("1", "", "", "preferred"));
    a.1.invalidate();
    assert_eq!(read().unwrap().unwrap().lyrics[0].text, "preferred");
    a.write("2.lrc", "");
    assert!(a.read(Some(2), None, None).is_none());
    assert!(a.read(Some(3), None, None).is_none());
    a.write("4.lrc", &"x".repeat(MAX_FILE_BYTES as usize + 1));
    assert!(a.read(Some(4), None, None).is_none());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let jobs = Jobs::new(runtime.handle().clone(), 1);
    assert!(
        a.1.snapshot(
            &vec![String::new(); MAX_ROOTS + 1],
            &jobs,
            &cancel,
            &Cancellation::default()
        )
        .is_err()
    );
    cancel.cancel();
    assert!(matches!(read(), Err(AppError::Cancelled)));
    assert!(read_file(&a.0.join("4.lrc")).is_none());
}

#[test]
fn large_library_reuses_bounded_index() {
    let f = Fixture::new();
    for i in 1..=3000 {
        f.write(&format!("{}/{i}.lrc", i / 100), "[00:01]lyric");
    }
    let start = std::time::Instant::now();
    assert!(f.read(Some(1500), None, None).is_some());
    let cold = start.elapsed();
    let start = std::time::Instant::now();
    for i in 1500..1600 {
        assert!(f.read(Some(i), None, None).is_some());
    }
    let warm = start.elapsed();
    let owner = f.1.owner.lock();
    let index = owner.committed.as_ref().unwrap();
    assert_eq!(index.entries.len(), 3000);
    assert!(index.retained_bytes < MAX_INDEX_BYTES);
    println!(
        "local_lyric_library files=3000 lookups=100 cold_ms={} warm_total_ms={} index_budget_bytes={} directories={}",
        cold.as_millis(),
        warm.as_millis(),
        index.retained_bytes,
        index.directories.len()
    );
}

#[test]
fn cancellation_and_directory_limit_never_publish_partial_indexes() {
    let f = Fixture::new();
    for i in 0..=MAX_DIRS {
        fs::create_dir(f.0.join(i.to_string())).unwrap();
    }
    let dirs = vec![f.0.to_string_lossy().into_owned()];
    let result = f.1.read_for_test(
        &dirs,
        Identity {
            id: Some(1),
            title: None,
            artist: None,
        },
        &Cancellation::default(),
        &Cancellation::default(),
    );
    assert!(matches!(result, Err(AppError::InvalidInput(_))));
    assert!(f.1.owner.lock().committed.as_ref().unwrap().exceeded);
    assert!(
        f.1.owner
            .lock()
            .committed
            .as_ref()
            .unwrap()
            .entries
            .is_empty()
    );
    let checks = std::cell::Cell::new(0);
    let result = Index::scan(vec![f.0.clone()], 0, &|| {
        checks.set(checks.get() + 1);
        if checks.get() > 10 {
            Err(AppError::Cancelled)
        } else {
            Ok(())
        }
    });
    assert!(matches!(result, Err(AppError::Cancelled)));
}

#[test]
fn blocked_refresh_preserves_snapshot_reads_and_coalesces_admission() {
    struct ReleaseOnDrop(std::sync::mpsc::Sender<()>);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    let f = Fixture::new();
    f.write("1.lrc", "[00:01]committed");
    let dirs = vec![f.0.to_string_lossy().into_owned()];
    let normalized_roots = roots(&dirs, &|| Ok(())).unwrap();
    let mut index = Index::scan(normalized_roots.clone(), 7, &|| Ok(())).unwrap();
    index.directories[0].1 = Some(SystemTime::UNIX_EPOCH);
    {
        let mut owner = f.1.owner.lock();
        owner.desired = dirs.clone();
        owner.epoch = 7;
        owner.committed = Some(Arc::new(index));
        owner.running = Some(Cancellation::default());
        owner.checked_at = Some(std::time::Instant::now());
    }
    let (entered, started) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let jobs = Jobs::new(runtime.handle().clone(), 1);
    std::thread::scope(|scope| {
        // Release before the scope joins its worker, including during unwinding.
        let release = ReleaseOnDrop(release);
        let library = &f.1;
        let worker = scope.spawn(move || {
            library.refresh_with(&Cancellation::default(), &|roots, epoch, check| {
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5))
                    .map_err(|_| AppError::WorkerTerminated("Blocked lyric refresh fixture"))?;
                Index::scan(roots, epoch, check)
            })
        });
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let cancel = Cancellation::default();
        let closing = Cancellation::default();
        let snapshot = || f.1.snapshot(&dirs, &jobs, &cancel, &closing).unwrap();
        let first = snapshot();
        let second = snapshot();
        assert!(Arc::ptr_eq(
            first.index.as_ref().unwrap(),
            second.index.as_ref().unwrap()
        ));
        assert_eq!(
            f.1.read(
                &first,
                Identity {
                    id: Some(1),
                    title: None,
                    artist: None
                },
                &cancel,
                &closing
            )
            .unwrap()
            .unwrap()
            .lyrics[0]
                .text,
            "committed"
        );
        // The warm lookups did not admit another refresh onto the bounded jobs.
        let spare = jobs.spawn_blocking(|_| Ok(())).unwrap();
        runtime
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(5), spare.result())
                    .await
                    .expect("coalesced refresh must leave job admission available")
            })
            .unwrap();
        f.write("2.lrc", "[00:02]discovered");
        let mut completion = first.refresh.unwrap();
        drop(release);
        worker.join().unwrap().unwrap();
        runtime
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(5), completion.changed())
                    .await
                    .expect("released refresh must notify its snapshot")
            })
            .unwrap();
        let current = snapshot();
        assert!(
            f.1.read(
                &current,
                Identity {
                    id: Some(2),
                    title: None,
                    artist: None
                },
                &cancel,
                &closing
            )
            .unwrap()
            .is_some()
        );
    });
    runtime.block_on(jobs.drain()).unwrap();
}

#[test]
fn obsolete_scan_never_commits_and_one_worker_consumes_latest_roots_epoch() {
    let first = Fixture::new();
    let latest = Fixture::new();
    latest.write("3.lrc", "[00:01]latest");
    {
        let mut owner = first.1.owner.lock();
        owner.desired = vec![first.0.to_string_lossy().into_owned()];
        owner.epoch = 1;
        owner.running = Some(Cancellation::default());
    }
    let (entered, started) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let calls = std::cell::Cell::new(0);
    std::thread::scope(|scope| {
        let library = &first.1;
        let latest_root = &latest.0;
        let worker = scope.spawn(move || {
            let calls = std::cell::Cell::new(0);
            library
                .refresh_with(&Cancellation::default(), &|roots, epoch, check| {
                    calls.set(calls.get() + 1);
                    if calls.get() == 1 {
                        entered.send(()).unwrap();
                        wait.recv().unwrap();
                        // Simulate a filesystem step that completed just after cancel.
                        return Ok(Index {
                            roots,
                            epoch,
                            ..Default::default()
                        });
                    }
                    assert!(library.owner.lock().committed.is_none());
                    assert_eq!(epoch, 3);
                    assert_eq!(roots, vec![latest_root.canonicalize().unwrap()]);
                    Index::scan(roots, epoch, check)
                })
                .unwrap();
            calls.get()
        });
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        {
            let mut owner = first.1.owner.lock();
            owner.epoch = 2;
            owner.desired = vec![first.0.join("obsolete").to_string_lossy().into_owned()];
            owner.running.as_ref().unwrap().cancel();
            owner.epoch = 3;
            owner.desired = vec![latest.0.to_string_lossy().into_owned()];
        }
        release.send(()).unwrap();
        calls.set(worker.join().unwrap());
    });
    assert_eq!(calls.get(), 2);
    let owner = first.1.owner.lock();
    let committed = owner.committed.as_ref().unwrap();
    assert_eq!(committed.epoch, 3);
    assert_eq!(committed.roots, vec![latest.0.canonicalize().unwrap()]);
    assert!(owner.running.is_none());
    assert_eq!(*owner.completion.borrow(), 1);
}

#[test]
fn cold_snapshot_is_available_before_completion_and_wait_is_cancellable() {
    let f = Fixture::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let jobs = Jobs::new(runtime.handle().clone(), 1);
    {
        let mut owner = f.1.owner.lock();
        owner.desired = vec![f.0.to_string_lossy().into_owned()];
        owner.running = Some(Cancellation::default());
    }
    let dirs = vec![f.0.to_string_lossy().into_owned()];
    let cancel = Cancellation::default();
    let closing = Cancellation::default();
    runtime.block_on(async {
        let mut snapshot = f.1.snapshot(&dirs, &jobs, &cancel, &closing).unwrap();
        assert!(snapshot.is_cold());
        let request = f.1.refreshed(&mut snapshot, &cancel, &closing);
        tokio::pin!(request);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), &mut request)
                .await
                .is_err()
        );
        cancel.cancel();
        assert!(matches!(request.await, Err(AppError::Cancelled)));
    });
    runtime.block_on(jobs.drain()).unwrap();
}
