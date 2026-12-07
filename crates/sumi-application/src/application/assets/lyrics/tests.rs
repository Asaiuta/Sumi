use super::*;
use crate::application::{
    AppOptions, AppRuntime, assets::LyricResolutionOptions, lyrics::read_embedded_lyric_lines,
};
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
                shared.test_track_identity().current_path = Some(path);
                let mut identity = shared.test_track_identity();
                let metadata = &mut identity.metadata;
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
    fn activate_lrc_with_exact_id(&self) {
        let audio = self.directory.join("exact-local.flac");
        std::fs::write(&audio, b"metadata fixture").unwrap();
        std::fs::write(audio.with_extension("lrc"), "[00:01.00]local baseline").unwrap();
        self.activate(audio.to_str().unwrap(), Some(42), None);
    }

    fn read_with<F, Fut>(&self, control: LyricsRequestControl, fetch: F) -> Ticket<CurrentLyrics>
    where
        F: FnOnce(OnlineLyricKey, Cancellation) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Vec<LyricLine>, AppError>> + Send + 'static,
    {
        self.read_with_options(
            control,
            LyricResolutionOptions {
                prefer_online: false,
                ..LyricResolutionOptions::default()
            },
            fetch,
        )
    }

    fn read_with_options<F, Fut, Output>(
        &self,
        control: LyricsRequestControl,
        options: LyricResolutionOptions,
        fetch: F,
    ) -> Ticket<CurrentLyrics>
    where
        F: FnOnce(OnlineLyricKey, Cancellation) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Output, AppError>> + Send + 'static,
        Output: Into<FetchedLyrics> + Send + 'static,
    {
        resolve_with(
            &self.app,
            CurrentLyricsRequest {
                song_id: None,
                lyric_dirs: vec![],
                options,
            },
            control,
            fetch,
        )
        .unwrap()
    }
    fn cached(&self) -> CurrentLyrics {
        self.read_with(LyricsRequestControl::default(), |_, _| async {
            panic!("cache/local hit must not call a provider")
        })
        .blocking_result()
        .unwrap()
    }
    fn change_account(&self) {
        self.app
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
fn embedded_helper_distinguishes_missing_content_from_parser_errors() {
    for text in ["", " \n\t", "[ar:Artist]"] {
        assert_eq!(local::read_embedded_lyrics_if_present(text).unwrap(), None);
    }
    let lines = local::read_embedded_lyrics_if_present("[00:01]embedded")
        .unwrap()
        .unwrap();
    assert_eq!(lines[0].text, "embedded");
    let oversized = "x".repeat(crate::application::lyrics::MAX_LYRIC_INPUT_BYTES + 1);
    assert!(matches!(
        local::read_embedded_lyrics_if_present(&oversized),
        Err(error) if error.contains("input bytes limit")
    ));
}

#[test]
fn local_and_remote_embedded_budget_errors_reach_the_service_without_fetching() {
    let f = Fixture::new();
    let audio = f.directory.join("embedded-budget.flac");
    std::fs::write(&audio, b"metadata fixture").unwrap();
    let oversized = "x".repeat(crate::application::lyrics::MAX_LYRIC_INPUT_BYTES + 1);
    let fanout = format!("{}{}", "[00:01]".repeat(10_000), "x".repeat(1024));
    for path in [
        audio.to_str().unwrap(),
        "https://media.example.test/embedded-budget.flac",
    ] {
        for (text, resource) in [
            (oversized.as_str(), "input bytes limit"),
            (fanout.as_str(), "cumulative text bytes limit"),
        ] {
            f.activate(path, Some(42), Some(text));
            let result = f
                .read_with(LyricsRequestControl::default(), |_, _| async {
                    panic!("embedded parser errors must not fall through to a provider")
                })
                .blocking_result();
            assert!(matches!(result, Err(AppError::Failed(error)) if error.contains(resource)));
        }
    }
}

#[test]
fn first_http_play_uses_persisted_id_and_cache_survives_url_and_audio_path_changes() {
    let f = Fixture::new();
    f.activate("https://media.example.test/first.flac", Some(42), None);
    let lyrics = f
        .read_with(LyricsRequestControl::default(), |key, _| async move {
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
        .read_with(LyricsRequestControl::default(), |key, _| async move {
            assert_eq!(key, OnlineLyricKey::Track(crate::TrackId::Ncm(43)));
            Ok(read_embedded_lyric_lines("[00:01.00]different song"))
        })
        .blocking_result()
        .unwrap();
    assert_eq!(other.lyrics[0].text, "different song");
}

#[test]
fn current_lyrics_distinguishes_missing_queue_row_from_database_failure() {
    let fixture = Fixture::new();
    fixture.activate(
        "https://media.example.test/embedded.flac",
        None,
        Some("[00:01.00]embedded"),
    );
    let state = fixture.app.state().unwrap();
    state.player_shared.set_current_queue_entry_id(Some(999));
    assert_eq!(fixture.cached().lyrics[0].text, "embedded");

    let conn = rusqlite::Connection::open(state.app_db.db_path()).unwrap();
    conn.create_collation("MEDIA_PATH", |left, right| {
        crate::app_database::media_id_for_path(left)
            .cmp(&crate::app_database::media_id_for_path(right))
    })
    .unwrap();
    conn.execute_batch("ALTER TABLE playback_queue_entries RENAME TO broken_queue_entries")
        .unwrap();
    let result = fixture
        .read_with(LyricsRequestControl::default(), |_, _| async {
            panic!("failed current-track capture must not call the provider")
        })
        .blocking_result();
    conn.execute_batch("ALTER TABLE broken_queue_entries RENAME TO playback_queue_entries")
        .unwrap();

    assert!(matches!(
        result,
        Err(AppError::Database(crate::app_database::DbError::Sqlite {
            context: "read queue entry by ID",
            ..
        }))
    ));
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
                options: LyricResolutionOptions {
                    prefer_online: false,
                    ..LyricResolutionOptions::default()
                },
            },
            LyricsRequestControl::default(),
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
fn exact_id_online_yrc_upgrades_a_local_lrc_baseline_when_enabled() {
    let f = Fixture::new();
    f.activate_lrc_with_exact_id();
    let options = LyricResolutionOptions {
        prefer_online: true,
        ..LyricResolutionOptions::default()
    };

    let result = f
        .read_with_options(
            LyricsRequestControl::default(),
            options,
            |key, _| async move {
                assert_eq!(key, OnlineLyricKey::Track(crate::TrackId::Ncm(42)));
                Ok(FetchedLyrics {
                    lines: read_embedded_lyric_lines("[00:01.00]online YRC"),
                    format: Some(OnlineLyricFormat::Yrc),
                })
            },
        )
        .blocking_result()
        .unwrap();

    assert_eq!(result.lyrics[0].text, "online YRC");
    assert_eq!(result.source.as_deref(), Some("ncm"));
}

#[test]
fn changed_format_order_resolves_online_lyrics_again() {
    let fixture = Fixture::new();
    fixture.activate(
        "https://media.example.test/cache-priority.flac",
        Some(42),
        None,
    );
    for (format_order, format, text) in [
        (Vec::new(), OnlineLyricFormat::Yrc, "default YRC"),
        (
            vec![OnlineLyricFormat::Lrc],
            OnlineLyricFormat::Lrc,
            "preferred LRC",
        ),
        (Vec::new(), OnlineLyricFormat::Yrc, "default YRC restored"),
    ] {
        let value = fixture
            .read_with_options(
                LyricsRequestControl::default(),
                LyricResolutionOptions {
                    format_order: format_order.clone(),
                    ..LyricResolutionOptions::default()
                },
                move |_, _| async move {
                    Ok(FetchedLyrics {
                        lines: read_embedded_lyric_lines(&format!("[00:01.00]{text}")),
                        format: Some(format),
                    })
                },
            )
            .blocking_result()
            .unwrap();
        assert_eq!(value.lyrics[0].text, text);

        let cached = fixture
            .read_with_options(
                LyricsRequestControl::default(),
                LyricResolutionOptions {
                    format_order: OnlineLyricFormat::complete_order(&format_order),
                    ..LyricResolutionOptions::default()
                },
                |_, _| async {
                    Err::<FetchedLyrics, _>(AppError::Failed(
                        "The same effective order should reuse the lyric cache".into(),
                    ))
                },
            )
            .blocking_result()
            .unwrap();
        assert_eq!(cached.lyrics[0].text, text);
    }
}

#[test]
fn equal_online_format_does_not_replace_a_local_baseline() {
    let f = Fixture::new();
    f.activate_lrc_with_exact_id();
    let options = LyricResolutionOptions {
        prefer_online: true,
        ..LyricResolutionOptions::default()
    };

    let result = f
        .read_with_options(LyricsRequestControl::default(), options, |_, _| async {
            Ok(FetchedLyrics {
                lines: read_embedded_lyric_lines("[00:01.00]online LRC"),
                format: Some(OnlineLyricFormat::Lrc),
            })
        })
        .blocking_result()
        .unwrap();

    assert_eq!(result.lyrics[0].text, "local baseline");
    assert_eq!(result.source.as_deref(), Some("lrc"));
}

#[test]
fn lower_ranked_online_format_does_not_replace_a_local_baseline() {
    let f = Fixture::new();
    f.activate_lrc_with_exact_id();
    let options = LyricResolutionOptions {
        prefer_online: true,
        format_order: vec![
            OnlineLyricFormat::Lrc,
            OnlineLyricFormat::Yrc,
            OnlineLyricFormat::Qrc,
            OnlineLyricFormat::Ttml,
            OnlineLyricFormat::Lys,
            OnlineLyricFormat::Eslrc,
        ],
    };

    let result = f
        .read_with_options(LyricsRequestControl::default(), options, |_, _| async {
            Ok(FetchedLyrics {
                lines: read_embedded_lyric_lines("[00:01.00]online YRC"),
                format: Some(OnlineLyricFormat::Yrc),
            })
        })
        .blocking_result()
        .unwrap();

    assert_eq!(result.lyrics[0].text, "local baseline");
    assert_eq!(result.source.as_deref(), Some("lrc"));
}

#[test]
fn disabling_online_preference_skips_upgrade_request() {
    let f = Fixture::new();
    f.activate_lrc_with_exact_id();
    let options = LyricResolutionOptions {
        prefer_online: false,
        ..LyricResolutionOptions::default()
    };

    let result = f
        .read_with_options::<_, _, Vec<LyricLine>>(
            LyricsRequestControl::default(),
            options,
            |_, _| async { panic!("disabled preference must not request an online upgrade") },
        )
        .blocking_result()
        .unwrap();

    assert_eq!(result.lyrics[0].text, "local baseline");
    assert_eq!(result.source.as_deref(), Some("lrc"));
}

#[test]
fn online_upgrade_never_uses_metadata_matching_for_an_unlinked_local_baseline() {
    let f = Fixture::new();
    let audio = f.directory.join("unlinked-local.flac");
    std::fs::write(&audio, b"metadata fixture").unwrap();
    std::fs::write(audio.with_extension("lrc"), "[00:01.00]local baseline").unwrap();
    f.activate(audio.to_str().unwrap(), None, None);
    let options = LyricResolutionOptions {
        prefer_online: true,
        ..LyricResolutionOptions::default()
    };

    let result = f
        .read_with_options::<_, _, Vec<LyricLine>>(
            LyricsRequestControl::default(),
            options,
            |_, _| async { panic!("unlinked local lyrics must not trigger a metadata search") },
        )
        .blocking_result()
        .unwrap();

    assert_eq!(result.lyrics[0].text, "local baseline");
}

#[test]
fn local_metadata_fallback_retains_legacy_cache_but_does_not_pollute_exact_ids() {
    let f = Fixture::new();
    let audio = f.directory.join("local.flac");
    std::fs::write(&audio, b"metadata fixture").unwrap();
    f.activate(audio.to_str().unwrap(), None, None);
    let local = f
        .read_with(LyricsRequestControl::default(), |key, _| async move {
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
        .read_with(LyricsRequestControl::default(), |key, _| async move {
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
                options: LyricResolutionOptions::default(),
            },
            LyricsRequestControl::default(),
        )
        .unwrap()
        .blocking_result();
    assert!(matches!(result, Err(AppError::Conflict(_))));
}

#[test]
fn empty_and_failed_provider_results_are_not_cached_or_misreported() {
    let f = Fixture::new();
    f.activate("https://media.example.test/known.flac", Some(42), None);
    assert!(
        f.read_with(LyricsRequestControl::default(), |_, _| async { Ok(vec![]) })
            .blocking_result()
            .unwrap()
            .lyrics
            .is_empty()
    );
    assert!(matches!(
        f.read_with(LyricsRequestControl::default(), |_, _| async {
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
            let ticket = f.read_with(LyricsRequestControl::default(), move |_, _| async move {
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
fn independent_sources_survive_account_changes_during_local_preparation() {
    let f = Fixture::new();
    let audio = f.directory.join("local.flac");
    std::fs::write(&audio, b"metadata fixture").unwrap();
    std::fs::write(audio.with_extension("lrc"), "[00:01]sidecar").unwrap();
    f.activate(audio.to_str().unwrap(), None, None);
    let state = f.app.state().unwrap();
    let local = CurrentTrack::capture(&state).unwrap();
    f.change_account();
    let snapshot = state
        .lyric_library
        .snapshot(
            &[],
            &state.db_jobs,
            &Cancellation::default(),
            &state.closing,
        )
        .unwrap();
    let PreparedLyrics::Ready(value) = prepare(
        &state,
        &local,
        &CurrentLyricsRequest {
            song_id: None,
            lyric_dirs: vec![],
            options: LyricResolutionOptions::default(),
        },
        &snapshot,
        &Cancellation::default(),
    )
    .unwrap() else {
        panic!("sidecar must stay local")
    };
    assert_eq!(value.lyrics[0].text, "sidecar");
    local.check(&state).unwrap();

    // A known NCM track may still use embedded lyrics or the account-free cache.
    f.activate(
        "https://media.example.test/embedded.flac",
        Some(42),
        Some("[00:01]embedded"),
    );
    let control = LyricsRequestControl::default();
    f.read_with(control.clone(), |_, _| async {
        panic!("embedded must not fetch")
    })
    .blocking_result()
    .unwrap();
    f.change_account();
    assert!(!control.invalidate_account());
    assert!(control.is_current());

    f.activate("https://media.example.test/cache.flac", Some(43), None);
    cache::write(
        &state.runtime_paths.cache_dir,
        &OnlineLyricKey::Track(crate::TrackId::Ncm(43)),
        &[],
        &read_embedded_lyric_lines("[00:01]cached"),
    );
    let control = LyricsRequestControl::default();
    assert_eq!(
        f.read_with(control.clone(), |_, _| async {
            panic!("cache must not fetch")
        })
        .blocking_result()
        .unwrap()
        .lyrics[0]
            .text,
        "cached"
    );
    f.change_account();
    assert!(!control.invalidate_account());
    assert!(control.is_current());
}

#[test]
fn public_provider_lyrics_survive_an_account_change_while_fetching() {
    for id in [
        crate::TrackId::Qq(*b"001qvvgF38HVc4"),
        crate::TrackId::from_parts("kugou", "0123456789abcdef0123456789abcdef").unwrap(),
    ] {
        let f = Fixture::new();
        let path = "https://media.example.test/public.flac";
        f.activate(path, None, None);
        f.app
            .state()
            .unwrap()
            .app_db
            .record_online_track_source(path, id, None)
            .unwrap();
        let control = LyricsRequestControl::default();
        let (entered, observed) = std::sync::mpsc::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let ticket = f.read_with(control.clone(), move |key, _| async move {
            assert!(matches!(key, OnlineLyricKey::CatalogTrack { id: found, .. } if found == id));
            entered.send(()).unwrap();
            wait.await.unwrap();
            Ok(read_embedded_lyric_lines("[00:01]public lyrics"))
        });
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        f.change_account();
        assert!(!control.invalidate_account());
        release.send(()).unwrap();
        assert_eq!(
            ticket.blocking_result().unwrap().lyrics[0].text,
            "public lyrics"
        );
        assert!(control.is_current());
    }
}

#[test]
fn local_metadata_fallback_binds_the_account_only_when_it_fetches() {
    let f = Fixture::new();
    let path = f.directory.join("fallback.flac");
    std::fs::write(&path, b"metadata fixture").unwrap();
    f.activate(path.to_str().unwrap(), None, None);
    let control = LyricsRequestControl::default();
    f.change_account();
    // An account notification before local preparation finds no dependency.
    assert!(!control.invalidate_account());
    let (entered, observed) = std::sync::mpsc::channel();
    let (release, wait) = tokio::sync::oneshot::channel();
    let ticket = f.read_with(control.clone(), move |key, _| async move {
        assert!(matches!(key, OnlineLyricKey::Metadata { .. }));
        entered.send(()).unwrap();
        wait.await.unwrap();
        Ok(read_embedded_lyric_lines("[00:01]obsolete metadata match"))
    });
    observed.recv_timeout(Duration::from_secs(2)).unwrap();
    // A delayed notification for the account captured by bind is harmless.
    assert!(!control.invalidate_account());
    f.change_account();
    assert!(!control.is_current());
    release.send(()).unwrap();
    assert!(matches!(
        ticket.blocking_result(),
        Err(AppError::Conflict(_))
    ));
    assert!(control.invalidate_account());
    assert!(!f.directory.join("cache/online-lyrics").exists());
}

#[test]
fn reusing_control_cannot_erase_a_pending_requests_account_dependency() {
    let f = Fixture::new();
    f.activate("https://media.example.test/ncm.flac", Some(42), None);
    let control = LyricsRequestControl::default();
    let (entered, observed) = std::sync::mpsc::channel();
    let (release, wait) = tokio::sync::oneshot::channel();
    let ticket = f.read_with(control.clone(), move |_, _| async move {
        entered.send(()).unwrap();
        wait.await.unwrap();
        Ok(read_embedded_lyric_lines("[00:01]obsolete lyrics"))
    });
    observed.recv_timeout(Duration::from_secs(2)).unwrap();
    f.change_account();
    let duplicate = resolve_with::<_, _, Vec<LyricLine>>(
        &f.app,
        CurrentLyricsRequest {
            song_id: None,
            lyric_dirs: vec![],
            options: LyricResolutionOptions::default(),
        },
        control.clone(),
        |_, _| async { panic!("a reused control must be rejected before dispatch") },
    );
    assert!(matches!(duplicate, Err(AppError::InvalidInput(_))));
    assert!(!control.is_current());
    release.send(()).unwrap();
    assert!(matches!(
        ticket.blocking_result(),
        Err(AppError::Conflict(_))
    ));
    assert!(!f.directory.join("cache/online-lyrics").exists());
}

#[test]
fn completed_ncm_results_retain_their_account_dependency_until_refreshed() {
    let f = Fixture::new();
    f.activate("https://media.example.test/ncm.flac", Some(42), None);
    let control = LyricsRequestControl::default();
    f.read_with(control.clone(), |_, _| async {
        Ok(read_embedded_lyric_lines("[00:01]online"))
    })
    .blocking_result()
    .unwrap();
    assert!(control.is_current());
    f.change_account();
    assert!(!control.is_current());
    assert!(control.invalidate_account());
    assert!(control.is_cancelled());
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
    let cancel = LyricsRequestControl::default();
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
    let ticket = f.read_with(LyricsRequestControl::default(), move |_, _| async move {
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
    shared.test_track_identity().metadata.title = None;
    shared.test_track_identity().metadata.artist = None;
    let read = || {
        resolve_with::<_, _, Vec<LyricLine>>(
            &f.app,
            CurrentLyricsRequest {
                song_id: None,
                lyric_dirs: vec![directory.to_string_lossy().into_owned()],
                options: LyricResolutionOptions::default(),
            },
            LyricsRequestControl::default(),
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

#[test]
fn cold_repository_publishes_sidecar_during_scan_then_prefers_repository() {
    let f = Fixture::new();
    let audio = f.directory.join("song.wav");
    std::fs::write(&audio, b"fixture").unwrap();
    std::fs::write(audio.with_extension("lrc"), "[00:01]sidecar").unwrap();
    f.activate(audio.to_str().unwrap(), Some(42), None);

    let directory = f.directory.join("repository");
    std::fs::create_dir(&directory).unwrap();
    std::fs::write(directory.join("42.lrc"), "[00:01]repository").unwrap();
    let lyric_dirs = vec![directory.to_string_lossy().into_owned()];
    let state = f.app.state().unwrap();
    let (release, scan) = state
        .lyric_library
        .hold_cold_scan(&lyric_dirs, &state.db_jobs);

    let control = LyricsRequestControl::default();
    let result = resolve_with::<_, _, Vec<LyricLine>>(
        &f.app,
        CurrentLyricsRequest {
            song_id: None,
            lyric_dirs,
            options: LyricResolutionOptions {
                prefer_online: false,
                ..LyricResolutionOptions::default()
            },
        },
        control.clone(),
        |_, _| async { panic!("local lyrics require no provider") },
    )
    .unwrap();
    let baseline = control.wait_update(0);
    assert!(!baseline.finished);
    assert_eq!(baseline.value.unwrap().lyrics[0].text, "sidecar");
    release.send(()).unwrap();
    scan.blocking_result().unwrap();
    assert_eq!(
        result.blocking_result().unwrap().lyrics[0].text,
        "repository"
    );
}

#[test]
fn same_ticket_publishes_baseline_before_held_upgrade_and_finishes_with_new_version() {
    let f = Fixture::new();
    f.activate_lrc_with_exact_id();
    let control = LyricsRequestControl::default();
    let (release, wait) = tokio::sync::oneshot::channel();
    let ticket = f.read_with_options(
        control.clone(),
        LyricResolutionOptions::default(),
        |_, _| async {
            wait.await.unwrap();
            Ok(FetchedLyrics {
                lines: read_embedded_lyric_lines("[00:01]upgraded"),
                format: Some(OnlineLyricFormat::Yrc),
            })
        },
    );
    let baseline = control.wait_update(0);
    assert!(!baseline.finished);
    assert_eq!(baseline.value.unwrap().lyrics[0].text, "local baseline");
    release.send(()).unwrap();
    assert_eq!(ticket.blocking_result().unwrap().lyrics[0].text, "upgraded");
    let upgraded = control.wait_update(baseline.version);
    assert!(upgraded.finished);
    assert!(upgraded.version > baseline.version);
    assert_eq!(upgraded.value.unwrap().lyrics[0].text, "upgraded");
}

#[test]
fn cancellation_wakes_observer_and_drops_held_optional_upgrade() {
    let f = Fixture::new();
    f.activate_lrc_with_exact_id();
    let control = LyricsRequestControl::default();
    let (entered, started) = std::sync::mpsc::channel();
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let future_dropped = dropped.clone();
    let ticket = f.read_with_options::<_, _, Vec<LyricLine>>(
        control.clone(),
        LyricResolutionOptions::default(),
        move |_, _| async move {
            struct Guard(Arc<std::sync::atomic::AtomicBool>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release);
                }
            }
            let _guard = Guard(future_dropped);
            entered.send(()).unwrap();
            std::future::pending().await
        },
    );
    let baseline = control.wait_update(0);
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    control.cancel();
    assert!(control.wait_update(baseline.version).version >= baseline.version);
    assert!(matches!(ticket.blocking_result(), Err(AppError::Cancelled)));
    assert!(dropped.load(Ordering::Acquire));
    assert!(control.wait_update(baseline.version).finished);
}

#[test]
fn account_change_cancels_optional_fetch_and_preserves_independent_baseline() {
    let f = Fixture::new();
    f.activate_lrc_with_exact_id();
    let control = LyricsRequestControl::default();
    let (entered, started) = std::sync::mpsc::channel();
    let ticket = f.read_with_options::<_, _, Vec<LyricLine>>(
        control.clone(),
        LyricResolutionOptions::default(),
        move |_, _| async move {
            entered.send(()).unwrap();
            std::future::pending().await
        },
    );
    let baseline = control.wait_update(0);
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    f.change_account();
    assert!(!control.invalidate_account());
    assert!(control.is_current());
    let result = ticket.blocking_result().unwrap();
    assert_eq!(result.lyrics[0].text, "local baseline");
    assert_eq!(result.source.as_deref(), Some("lrc"));
    let completed = control.wait_update(baseline.version);
    assert!(completed.finished);
    assert!(control.is_current());
}

#[test]
fn highest_priority_baseline_does_not_admit_an_impossible_upgrade() {
    let f = Fixture::new();
    f.activate_lrc_with_exact_id();
    let options = LyricResolutionOptions {
        format_order: vec![OnlineLyricFormat::Lrc],
        ..Default::default()
    };
    let result = f
        .read_with_options::<_, _, Vec<LyricLine>>(
            LyricsRequestControl::default(),
            options,
            |_, _| async { panic!("highest priority baseline cannot be upgraded") },
        )
        .blocking_result()
        .unwrap();
    assert_eq!(result.source.as_deref(), Some("lrc"));
}
