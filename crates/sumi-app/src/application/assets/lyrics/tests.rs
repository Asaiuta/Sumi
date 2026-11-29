use super::*;
use crate::application::{lyrics::read_embedded_lyric_lines, AppOptions, AppRuntime};
use std::{path::PathBuf, time::Duration};

struct Fixture {
    owner: Option<AppRuntime>,
    app: AppServices,
    directory: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let directory =
            std::env::temp_dir().join(format!("sumi-current-lyrics-{}", rand::random::<u64>()));
        let (owner, app) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        Self {
            owner: Some(owner),
            app,
            directory,
        }
    }
    fn activate(&self, path: &str, song_id: Option<u64>, embedded: Option<&str>) {
        let state = self.app.state().unwrap();
        if let Some(song_id) = song_id {
            state
                .app_db
                .record_online_track_source(path, crate::TrackId::Ncm(song_id), None)
                .unwrap();
        }
        let path = path.to_owned();
        let embedded = embedded.map(str::to_owned);
        let owned = state.clone();
        state
            .control
            .submit(move || {
                let shared = &owned.player_shared;
                *shared.current_track_path.write() = Some(path);
                let mut metadata = shared.track_metadata.write();
                metadata.title = Some("Same title".into());
                metadata.artist = Some("Same artist".into());
                metadata.lyrics = embedded;
                shared
                    .loading
                    .load_generation
                    .fetch_add(1, Ordering::AcqRel);
                Ok(())
            })
            .unwrap()
            .blocking_result()
            .unwrap();
    }
    fn read_with<F, Fut>(&self, cancel: Cancellation, fetch: F) -> Ticket<CurrentLyrics>
    where
        F: FnOnce(OnlineLyricKey, Cancellation) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Vec<LyricLine>, AppError>> + Send + 'static,
    {
        resolve_with(
            &self.app,
            CurrentLyricsRequest {
                song_id: None,
                lyric_dirs: vec![],
            },
            cancel,
            fetch,
        )
        .unwrap()
    }
    fn cached(&self) -> CurrentLyrics {
        self.read_with(Cancellation::default(), |_, _| async {
            panic!("cache/local hit must not call a provider")
        })
        .blocking_result()
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.take() {
            owner.shutdown().unwrap();
        }
        std::fs::remove_dir_all(&self.directory).unwrap();
    }
}

#[test]
fn first_http_play_uses_persisted_id_and_cache_survives_url_and_audio_path_changes() {
    let f = Fixture::new();
    f.activate("https://media.example.test/first.flac", Some(42), None);
    let lyrics = f
        .read_with(Cancellation::default(), |key, _| async move {
            assert_eq!(key, OnlineLyricKey::Track(crate::TrackId::Ncm(42)));
            Ok(read_embedded_lyric_lines("[00:01.00]exact first play"))
        })
        .blocking_result()
        .unwrap();
    assert_eq!(lyrics.lyrics[0].text, "exact first play");
    assert_eq!(lyrics.source.as_deref(), Some("ncm"));
    f.activate("https://media.example.test/renewed.flac", Some(42), None);
    assert_eq!(f.cached().lyrics[0].text, "exact first play");
    let cached_audio = f.directory.join("42.flac");
    std::fs::write(&cached_audio, b"metadata fixture").unwrap();
    f.activate(cached_audio.to_str().unwrap(), Some(42), None);
    assert_eq!(f.cached().source.as_deref(), Some("ncm-cache"));

    // Identical display metadata must not select a different song's ID cache.
    f.activate("https://media.example.test/other.flac", Some(43), None);
    let other = f
        .read_with(Cancellation::default(), |key, _| async move {
            assert_eq!(key, OnlineLyricKey::Track(crate::TrackId::Ncm(43)));
            Ok(read_embedded_lyric_lines("[00:01.00]different song"))
        })
        .blocking_result()
        .unwrap();
    assert_eq!(other.lyrics[0].text, "different song");
}

#[test]
fn local_override_sidecar_and_remote_embedded_precede_provider_cache() {
    let f = Fixture::new();
    let audio = f.directory.join("42.flac");
    std::fs::write(&audio, b"metadata fixture").unwrap();
    std::fs::write(audio.with_extension("lrc"), "[00:01.00]sidecar").unwrap();
    f.activate(
        audio.to_str().unwrap(),
        Some(42),
        Some("[00:01.00]embedded"),
    );
    assert_eq!(f.cached().lyrics[0].text, "sidecar");
    let overrides = f.directory.join("overrides");
    std::fs::create_dir(&overrides).unwrap();
    std::fs::write(overrides.join("42.lrc"), "[00:01.00]override").unwrap();
    let result = f
        .app
        .assets()
        .current_lyrics(
            CurrentLyricsRequest {
                song_id: None,
                lyric_dirs: vec![overrides.to_string_lossy().into_owned()],
            },
            Cancellation::default(),
        )
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(result.lyrics[0].text, "override");
    f.activate(
        "https://media.example.test/embedded.flac",
        Some(42),
        Some("[00:01.00]remote embedded"),
    );
    assert_eq!(f.cached().lyrics[0].text, "remote embedded");
}

#[test]
fn local_metadata_fallback_retains_legacy_cache_but_does_not_pollute_exact_ids() {
    let f = Fixture::new();
    let audio = f.directory.join("local.flac");
    std::fs::write(&audio, b"metadata fixture").unwrap();
    f.activate(audio.to_str().unwrap(), None, None);
    let local = f
        .read_with(Cancellation::default(), |key, _| async move {
            assert_eq!(
                key,
                OnlineLyricKey::Metadata {
                    title: "Same title".into(),
                    artist: Some("Same artist".into())
                }
            );
            Ok(read_embedded_lyric_lines("[00:01.00]metadata match"))
        })
        .blocking_result()
        .unwrap();
    assert_eq!(local.lyrics[0].text, "metadata match");
    assert_eq!(f.cached().source.as_deref(), Some("ncm-cache"));
    f.activate("https://media.example.test/exact.flac", Some(42), None);
    let exact = f
        .read_with(Cancellation::default(), |key, _| async move {
            assert_eq!(key, OnlineLyricKey::Track(crate::TrackId::Ncm(42)));
            Ok(read_embedded_lyric_lines("[00:01.00]exact match"))
        })
        .blocking_result()
        .unwrap();
    assert_eq!(exact.lyrics[0].text, "exact match");
}

#[test]
fn missing_track_unknown_http_and_mismatched_explicit_id_do_not_query_provider() {
    let f = Fixture::new();
    assert!(f.cached().lyrics.is_empty());
    f.activate("https://media.example.test/unknown.flac", None, None);
    assert!(f.cached().lyrics.is_empty());
    f.activate("https://media.example.test/known.flac", Some(42), None);
    let result = f
        .app
        .assets()
        .current_lyrics(
            CurrentLyricsRequest {
                song_id: Some(crate::TrackId::Ncm(43)),
                lyric_dirs: vec![],
            },
            Cancellation::default(),
        )
        .unwrap()
        .blocking_result();
    assert!(matches!(result, Err(AppError::Conflict(_))));
}

#[test]
fn empty_and_failed_provider_results_are_not_cached_or_misreported() {
    let f = Fixture::new();
    f.activate("https://media.example.test/known.flac", Some(42), None);
    assert!(f
        .read_with(Cancellation::default(), |_, _| async { Ok(vec![]) })
        .blocking_result()
        .unwrap()
        .lyrics
        .is_empty());
    assert!(matches!(
        f.read_with(Cancellation::default(), |_, _| async {
            Err(AppError::Upstream("fixture unavailable".into()))
        })
        .blocking_result(),
        Err(AppError::Upstream(_))
    ));
    assert!(!f.directory.join("cache/online-lyrics").exists());
}

#[test]
fn provider_success_and_failure_cannot_publish_or_cache_after_track_or_account_change() {
    for account_change in [false, true] {
        for fail in [false, true] {
            let f = Fixture::new();
            f.activate("https://media.example.test/old.flac", Some(42), None);
            let (entered, observed) = std::sync::mpsc::channel();
            let (release, wait) = tokio::sync::oneshot::channel();
            let ticket = f.read_with(Cancellation::default(), move |_, _| async move {
                entered.send(()).unwrap();
                wait.await.unwrap();
                if fail {
                    Err(AppError::Upstream("stale failure".into()))
                } else {
                    Ok(read_embedded_lyric_lines("[00:01.00]stale success"))
                }
            });
            observed.recv_timeout(Duration::from_secs(2)).unwrap();
            if account_change {
                f.app
                    .accounts()
                    .save(crate::app_database::NcmAccountUpsert {
                        user_id: 7,
                        cookie: "fixture".into(),
                        nickname: None,
                        avatar_url: None,
                        vip_type: None,
                        level: None,
                        signin_at_ms: None,
                    })
                    .unwrap()
                    .blocking_result()
                    .unwrap();
            } else {
                f.activate("https://media.example.test/new.flac", Some(43), None);
            }
            release.send(()).unwrap();
            assert!(matches!(
                ticket.blocking_result(),
                Err(AppError::Conflict(_))
            ));
            assert!(!f.directory.join("cache/online-lyrics").exists());
        }
    }
}

#[test]
fn cancellation_terminates_held_provider_and_preserves_responsive_transport() {
    struct NotifyDrop(std::sync::mpsc::Sender<()>);
    impl Drop for NotifyDrop {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    let f = Fixture::new();
    f.activate("https://media.example.test/held.flac", Some(42), None);
    let cancel = Cancellation::default();
    let (entered, observed) = std::sync::mpsc::channel();
    let (dropped, drop_observed) = std::sync::mpsc::channel();
    let ticket = f.read_with(cancel.clone(), move |_, token| async move {
        let _notify = NotifyDrop(dropped);
        assert!(!token.is_cancelled());
        entered.send(()).unwrap();
        std::future::pending::<Result<Vec<LyricLine>, AppError>>().await
    });
    observed.recv_timeout(Duration::from_secs(2)).unwrap();
    f.app.playback().pause().unwrap().blocking_result().unwrap();
    cancel.cancel();
    drop_observed.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(matches!(ticket.blocking_result(), Err(AppError::Cancelled)));
    assert!(!f.directory.join("cache/online-lyrics").exists());
}

#[test]
fn optional_cache_admission_failure_does_not_discard_fetched_lyrics() {
    let f = Fixture::new();
    f.activate("https://media.example.test/held.flac", Some(42), None);
    let (entered, observed) = std::sync::mpsc::channel();
    let (release, wait) = tokio::sync::oneshot::channel();
    let ticket = f.read_with(Cancellation::default(), move |_, _| async move {
        entered.send(()).unwrap();
        wait.await.unwrap();
        Ok(read_embedded_lyric_lines(
            "[00:01.00]display despite busy cache",
        ))
    });
    observed.recv_timeout(Duration::from_secs(2)).unwrap();
    let state = f.app.state().unwrap();
    let (wake, ready) = tokio::sync::watch::channel(false);
    let mut held = Vec::new();
    loop {
        let mut ready = ready.clone();
        match state.db_jobs.spawn(async move {
            ready.wait_for(|v| *v).await.unwrap();
            Ok(())
        }) {
            Ok(ticket) => held.push(ticket),
            Err(AppError::Busy) => break,
            Err(error) => panic!("unexpected admission error: {error}"),
        }
    }
    release.send(()).unwrap();
    let result = ticket.blocking_result();
    wake.send_replace(true);
    for ticket in held {
        ticket.blocking_result().unwrap();
    }
    assert_eq!(result.unwrap().lyrics[0].text, "display despite busy cache");
}

#[test]
fn local_metadata_repository_override_replaces_embedded_and_refreshes() {
    let f = Fixture::new();
    let path = f.directory.join("track.wav");
    std::fs::write(&path, b"fixture").unwrap();
    f.activate(path.to_str().unwrap(), None, Some("[00:01]embedded"));
    let directory = f.directory.join("lyrics");
    std::fs::create_dir(&directory).unwrap();
    let file = directory.join("repository.ttml");
    let text = |lyric| {
        format!(
            r#"<tt><head><meta key="musicName" value="Same title"/><meta key="artists" value="Same artist"/></head><body><p begin="1s" end="2s">{lyric}</p></body></tt>"#
        )
    };
    std::fs::write(&file, text("override")).unwrap();
    let state = f.app.state().unwrap();
    state
        .app_db
        .record_media_metadata(
            path.to_str().unwrap(),
            &crate::decoder::TrackMetadata {
                title: Some("Same title".into()),
                artist: Some("Same artist".into()),
                ..Default::default()
            },
            None,
            None,
            None,
        )
        .unwrap();
    // Startup has a persisted library row before the decoder has its tags.
    let shared = &state.player_shared;
    shared.track_metadata.write().title = None;
    shared.track_metadata.write().artist = None;
    let read = || {
        resolve_with(
            &f.app,
            CurrentLyricsRequest {
                song_id: None,
                lyric_dirs: vec![directory.to_string_lossy().into_owned()],
            },
            Cancellation::default(),
            |_, _| async { panic!("local match must not call provider") },
        )
        .unwrap()
        .blocking_result()
        .unwrap()
    };
    assert_eq!(read().lyrics[0].text, "override");
    std::fs::write(&file, text("replacement")).unwrap();
    f.app.assets().refresh_local_lyrics().unwrap();
    assert_eq!(read().lyrics[0].text, "replacement");
    assert_eq!(read().source.as_deref(), Some("local-override:ttml"));
    std::fs::remove_file(file).unwrap();
    assert_eq!(read().lyrics[0].text, "embedded");
}
