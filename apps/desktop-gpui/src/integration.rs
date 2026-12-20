//! Real embedded application tests using isolated local PCM, lyrics and SQLite.
mod equalizer;
use crate::service_adapter::{Client, Command};
use anyhow::{Context, Result, anyhow};
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

pub(crate) fn eventually(mut check: impl FnMut() -> Result<bool>, message: &str) -> Result<()> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        if check()? {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err(anyhow!("Timed out: {message}"))
}

fn eventually_value<T>(mut read: impl FnMut() -> Result<Option<T>>, message: &str) -> Result<T> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        if let Some(value) = read()? {
            return Ok(value);
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err(anyhow!("Timed out: {message}"))
}

pub(crate) fn write_wave(audio: &Path, seconds: u32) -> std::io::Result<()> {
    let sample_rate = 48000u32;
    let pcm_bytes = sample_rate * seconds * 2;
    let mut wave = Vec::new();
    wave.extend_from_slice(b"RIFF");
    wave.extend_from_slice(&(36 + pcm_bytes).to_le_bytes());
    wave.extend_from_slice(b"WAVEfmt ");
    wave.extend_from_slice(&16u32.to_le_bytes());
    wave.extend_from_slice(&1u16.to_le_bytes());
    wave.extend_from_slice(&1u16.to_le_bytes());
    wave.extend_from_slice(&sample_rate.to_le_bytes());
    wave.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wave.extend_from_slice(&2u16.to_le_bytes());
    wave.extend_from_slice(&16u16.to_le_bytes());
    wave.extend_from_slice(b"data");
    wave.extend_from_slice(&pcm_bytes.to_le_bytes());
    wave.resize(44 + pcm_bytes as usize, 0);
    fs::write(audio, wave)
}

struct TestDirectory {
    path: PathBuf,
    remove_on_drop: bool,
}

impl TestDirectory {
    fn create(name: &str) -> Result<Self> {
        loop {
            let path = std::env::temp_dir().join(format!("{name}-{}", rand::random::<u64>()));
            match fs::create_dir(&path) {
                Ok(()) => {
                    return Ok(Self {
                        path,
                        remove_on_drop: true,
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("create test directory {}", path.display()));
                }
            }
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn cleanup(mut self) -> Result<()> {
        fs::remove_dir_all(&self.path)
            .with_context(|| format!("remove test directory {}", self.path.display()))?;
        self.remove_on_drop = false;
        Ok(())
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        if self.remove_on_drop
            && let Err(error) = fs::remove_dir_all(&self.path)
        {
            log::warn!(
                "Could not remove test directory {}: {error}",
                self.path.display()
            );
        }
    }
}

#[test]
#[ignore = "requires a real output device; isolated embedded audio runtime"]
fn cache_clear_preserves_playback_preload_seek_and_replay() -> Result<()> {
    use sumi_application::application::{
        AppOptions, AppRuntime, cache::ClearCache, queue::QueueSource,
    };
    let directory = TestDirectory::create("sumi-clear-playback")?;
    let options = AppOptions::in_directory(directory.path());
    let songs = options.paths.cache_dir.join("ncm-audio");
    fs::create_dir_all(&songs)?;
    let files = [songs.join("1_standard.wav"), songs.join("2_standard.wav")];
    write_wave(&files[0], 40)?;
    fs::copy(&files[0], &files[1])?;
    fs::write(songs.join("3_standard.wav.part"), [1])?;
    let (runtime, services) = AppRuntime::start(options)?;
    let sources = files
        .into_iter()
        .map(|file| {
            Ok(QueueSource {
                path: file.canonicalize()?.to_string_lossy().into_owned(),
                source_key: None,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let queue = services.queue();
    queue.replace(sources.to_vec())?.blocking_result()?;
    let entries = queue.entries()?.blocking_result()?;
    let play_first = || -> Result<()> {
        queue
            .play(Some(entries[0].entry_id), None)?
            .blocking_result()?;
        Ok(())
    };
    let playing = |index: usize, start: f64| -> Result<()> {
        eventually(
            || {
                let snapshot = services.playback().snapshot()?.blocking_result()?;
                Ok(snapshot.is_playing
                    && snapshot.file_path.as_deref() == Some(&sources[index].path)
                    && snapshot.current_time > start)
            },
            "cached track advances on the real device",
        )?;
        Ok(())
    };
    play_first()?;
    playing(0, 0.05)?;
    queue
        .preload(sources[1].clone(), Some(entries[1].entry_id))?
        .blocking_result()?;
    eventually(
        || {
            Ok(services
                .playback()
                .queue_status()?
                .blocking_result()?
                .pending_ready)
        },
        "next cache ready",
    )?;
    let remaining = services.cache().clear(ClearCache::All)?.blocking_result()?;
    assert_eq!(
        remaining.song_bytes,
        2 * fs::metadata(&sources[0].path)?.len()
    );
    assert!(!songs.join("3_standard.wav.part").exists());
    playing(0, 0.1)?;
    assert!(queue.next()?.blocking_result()?.from_preload);
    playing(1, 0.05)?;
    services.playback().seek(3.)?.blocking_result()?;
    playing(1, 3.)?;
    play_first()?;
    playing(0, 0.05)?;
    runtime.shutdown()?;
    directory.cleanup()?;
    Ok(())
}

#[test]
#[ignore = "requires a real output device; isolated embedded audio runtime"]
fn embedded_scan_queue_play_pause_seek_and_lyrics() -> Result<()> {
    let scenario = EmbeddedPlaybackScenario::start()?;
    scenario.verify_library_and_local_playback()?;
    scenario.verify_queue_projection()?;
    let confirmed_output = scenario.verify_device_output()?;
    scenario.verify_transport(confirmed_output)?;
    scenario.verify_queue_search_and_clear()?;
    scenario.verify_nested_folder_filter()?;
    scenario.verify_online_preparation_and_playlist_delete()?;
    scenario.shutdown_and_verify_restart()?;
    Ok(())
}

#[test]
#[ignore = "requires a real output device; isolated embedded audio runtime"]
fn embedded_crossfade_persists_and_adopts_the_automatic_successor() -> Result<()> {
    use sumi_application::{
        application::{AppOptions, AppRuntime, queue::QueueSource},
        config::{DEFAULT_CROSSFADE_DURATION_MS, EngineSettingsUpdate, TransitionMode},
    };

    let directory = TestDirectory::create("sumi-crossfade")?;
    let mut sources = Vec::new();
    for (name, seconds) in [("outgoing.wav", 3), ("incoming.wav", 5)] {
        let file = directory.path().join(name);
        write_wave(&file, seconds)?;
        sources.push(QueueSource {
            path: file.canonicalize()?.to_string_lossy().into_owned(),
            source_key: None,
        });
    }
    let (runtime, services) = AppRuntime::start(AppOptions::in_directory(directory.path()))?;
    let settings = services.settings();
    let previous = settings.snapshot()?.blocking_result()?;
    assert_eq!(previous.desired.transition_mode, TransitionMode::Off);
    let applied = settings
        .commit(
            EngineSettingsUpdate {
                transition_mode: Some(TransitionMode::Crossfade),
                ..Default::default()
            },
            Some(previous.revision),
            None,
        )?
        .blocking_result()??;
    assert_eq!(applied.effective.transition_mode, TransitionMode::Crossfade);
    runtime.shutdown()?;

    let (runtime, services) = AppRuntime::start(AppOptions::in_directory(directory.path()))?;
    let restored = services.settings().snapshot()?.blocking_result()?;
    assert_eq!(
        restored.effective.transition_mode,
        TransitionMode::Crossfade
    );
    let incoming = sources[1].path.clone();
    let queue = services.queue();
    queue.replace(sources)?.blocking_result()?;
    let entries = queue.entries()?.blocking_result()?;
    queue
        .play(Some(entries[0].entry_id), None)?
        .blocking_result()?;
    let position = eventually_value(
        || {
            let snapshot = services.playback().snapshot()?.blocking_result()?;
            Ok((snapshot.is_playing
                && snapshot.file_path.as_deref() == Some(incoming.as_str())
                && snapshot.current_queue_entry_id == Some(entries[1].entry_id))
            .then_some(snapshot.current_time))
        },
        "automatic crossfade publishes the successor",
    )?;
    let overlap = f64::from(DEFAULT_CROSSFADE_DURATION_MS) / 1_000.0;
    assert!(
        (overlap..(overlap + 0.5)).contains(&position),
        "successor position {position:.3}s"
    );
    runtime.shutdown()?;
    directory.cleanup()?;
    Ok(())
}

struct EmbeddedPlaybackScenario {
    audio: PathBuf,
    child: PathBuf,
    runtime: sumi_application::application::AppRuntime,
    services: sumi_application::application::AppServices,
    client: Client,
    directory: TestDirectory,
}

impl EmbeddedPlaybackScenario {
    fn start() -> Result<Self> {
        let directory = TestDirectory::create("sumi-native-contract")?;
        let music = directory.path().join("music");
        fs::create_dir_all(&music).context("create test music directory")?;
        let audio = music.join("silence.wav");
        write_wave(&audio, 40).context("write silent audio fixture")?;
        fs::write(
            audio.with_extension("lrc"),
            "[00:00.00]开始\n[00:04.00]继续\n",
        )
        .context("write lyrics fixture")?;
        let (mut runtime, services) = sumi_application::application::AppRuntime::start(
            sumi_application::application::AppOptions::in_directory(directory.path().join("data")),
        )?;
        let client = match Client::new(services.clone()) {
            Ok(client) => client,
            Err(error) => {
                runtime.request_shutdown();
                runtime.shutdown()?;
                return Err(error).context("create typed native projection");
            }
        };
        services
            .analysis()
            .scan_library(
                sumi_application::application::analysis::LibraryScanRequest {
                    path: music.to_string_lossy().into_owned(),
                    display_name: None,
                    source_key: None,
                    mode: Default::default(),
                },
            )?
            .blocking_result()?;
        eventually(
            || Ok(client.state.snapshot().catalog.clone().library.tracks.len() == 1),
            "scanned library row",
        )?;
        Ok(Self {
            child: music.join("Child"),
            directory,
            audio,
            runtime,
            services,
            client,
        })
    }

    fn verify_library_and_local_playback(&self) -> Result<()> {
        let id = self.client.state.snapshot().catalog.clone().library.tracks[0]
            .media_id
            .clone();
        assert_eq!(
            self.client.state.snapshot().catalog.clone().library.tracks[0]
                .codec
                .as_deref(),
            Some("pcm_s16le")
        );
        eventually(
            || Ok(self.client.likes.snapshot().ready),
            "local likes loaded",
        )?;
        self.client.likes.toggle(id.clone())?;
        eventually(
            || Ok(self.client.likes.snapshot().members.contains(&id)),
            "like acknowledged",
        )?;
        // A second API consumer changes the shared collection; domain invalidation must
        // refresh the first client without a page reload.
        self.services
            .library()
            .set_liked(id.clone(), false)?
            .blocking_result()?;
        eventually(
            || Ok(!self.client.likes.snapshot().members.contains(&id)),
            "external unlike received through domain subscription",
        )?;
        self.client.send(Command::PlayLibrary {
            ids: vec![id.clone()],
            start: id.clone(),
        });
        eventually(
            || {
                let playback = self.client.state.snapshot().playback.clone();
                Ok(playback.playing && (playback.duration - 40.).abs() < 0.1)
            },
            "queue playback",
        )?;
        eventually(
            || Ok(self.client.state.snapshot().lyrics.clone().lines.len() == 2),
            "local LRC",
        )?;
        eventually(
            || Ok(self.client.state.snapshot().catalog.clone().queue.len() == 1),
            "persistent queue",
        )?;
        Ok(())
    }

    fn verify_queue_projection(&self) -> Result<()> {
        let id = self.client.state.snapshot().catalog.clone().library.tracks[0]
            .media_id
            .clone();
        // Queue writes return only completion. Both external and native mutations
        // must refresh this projection through the shared domain subscription.
        self.services
            .queue()
            .enqueue_media(vec![id])?
            .blocking_result()?;
        eventually(
            || Ok(self.client.state.snapshot().catalog.clone().queue.len() == 2),
            "external append invalidates the queue projection",
        )?;
        let (first, appended) = {
            let catalog = self.client.state.snapshot().catalog.clone();
            (catalog.queue[0].entry_id, catalog.queue[1].entry_id)
        };
        let queue_updates = self.client.updates.subscribe(crate::updates::QUEUE);
        queue_updates
            .try_recv()
            .context("discard pending queue update")?;
        self.client.send(Command::PlayQueue(appended));
        eventually(
            || {
                Ok(self
                    .client
                    .state
                    .snapshot()
                    .playback
                    .clone()
                    .current_queue_entry_id
                    == Some(appended))
            },
            "same-source duplicate advances the current queue identity",
        )?;
        eventually(
            || match queue_updates.try_recv() {
                Ok(_) => Ok(true),
                Err(async_channel::TryRecvError::Empty) => Ok(false),
                Err(async_channel::TryRecvError::Closed) => {
                    Err(anyhow!("queue update channel closed"))
                }
            },
            "queue cursor notification",
        )?;
        {
            let playback = self.client.state.snapshot().playback.clone();
            let catalog = self.client.state.snapshot().catalog.clone();
            assert!(!crate::queue::entry_is_current(
                &catalog.queue[0],
                playback.current_queue_entry_id
            ));
            assert!(crate::queue::entry_is_current(
                &catalog.queue[1],
                playback.current_queue_entry_id
            ));
        }
        self.client.send(Command::RemoveQueue(first));
        eventually(
            || Ok(self.client.state.snapshot().catalog.clone().queue.len() == 1),
            "native remove invalidates the queue projection",
        )?;
        Ok(())
    }

    fn verify_device_output(&self) -> Result<sumi_application::player::OutputInfo> {
        let mut events = self.services.playback().events()?;
        let output_deadline = Instant::now() + Duration::from_secs(20);
        let audio_before = loop {
            let audio = self
                .services
                .diagnostics()
                .snapshot()?
                .blocking_result()?
                .playback;
            if audio.active_stream_running
                && audio.active_stream_matches_current
                && audio.output_callback_activity_count > 0
                && audio.position_frames > 0
            {
                break audio;
            }
            assert!(
                Instant::now() < output_deadline,
                "Output never became active: {audio:#?}"
            );
            thread::sleep(Duration::from_millis(50));
        };
        eventually(
            || match events.try_recv() {
                Ok(sumi_application::application::messages::Event::Position { .. }) => Ok(true),
                Ok(_)
                | Err(tokio::sync::broadcast::error::TryRecvError::Empty)
                | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => Ok(false),
                Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                    Err(anyhow!("playback event stream closed"))
                }
            },
            "application position stream",
        )?;
        // A queued position event can precede the baseline diagnostics snapshot.
        // Wait for new callback progress instead of treating delivery as new output.
        let audio_after = loop {
            let audio = self
                .services
                .diagnostics()
                .snapshot()?
                .blocking_result()?
                .playback;
            if audio.output_callback_activity_count > audio_before.output_callback_activity_count
                && audio.position_frames > audio_before.position_frames
            {
                break audio;
            }
            assert!(
                Instant::now() < output_deadline,
                "Output stalled: {audio:#?}"
            );
            thread::sleep(Duration::from_millis(50));
        };
        assert!(
            audio_after.active_stream_running && audio_after.active_stream_matches_current,
            "Output changed: {audio_after:#?}"
        );
        assert_eq!(
            audio_before.stream_play_generation,
            audio_after.stream_play_generation
        );
        assert!(
            audio_after.output_callback_activity_count
                > audio_before.output_callback_activity_count
        );
        assert!(audio_after.position_frames > audio_before.position_frames);
        assert_eq!(
            audio_after.dsp_stage_error_count,
            audio_before.dsp_stage_error_count
        );
        assert_eq!(audio_after.underrun_count, audio_before.underrun_count);
        let confirmed_output = eventually_value(
            || {
                Ok(self
                    .services
                    .playback()
                    .snapshot()?
                    .blocking_result()?
                    .output)
            },
            "callback-confirmed output reaches the public playback snapshot",
        )?;
        assert_eq!(
            u64::from(confirmed_output.sample_rate),
            audio_after.active_stream_output_sample_rate
        );
        assert_eq!(
            u64::from(confirmed_output.channels),
            audio_after.active_stream_channels
        );
        assert_eq!(
            confirmed_output.exclusive_mode,
            audio_after.active_stream_exclusive_mode
        );
        assert!(!confirmed_output.device_name.is_empty());
        assert!(!confirmed_output.sample_format.is_empty());
        assert!(confirmed_output.bits_per_sample > 0);
        assert_eq!(
            audio_after.streaming_output_shortfall_count,
            audio_before.streaming_output_shortfall_count
        );
        equalizer::verify_live_equalizer(&self.services)?;
        let after_eq = self
            .services
            .diagnostics()
            .snapshot()?
            .blocking_result()?
            .playback;
        assert_eq!(
            after_eq.dsp_stage_error_count,
            audio_after.dsp_stage_error_count
        );
        assert_eq!(
            after_eq.stream_play_generation,
            audio_after.stream_play_generation
        );
        assert!(
            after_eq.output_callback_activity_count > audio_after.output_callback_activity_count
        );
        Ok(confirmed_output)
    }

    fn verify_transport(
        &self,
        confirmed_output: sumi_application::player::OutputInfo,
    ) -> Result<()> {
        self.client.send(Command::Seek(5.));
        eventually(
            || {
                Ok(self
                    .client
                    .state
                    .snapshot()
                    .playback
                    .clone()
                    .at(Instant::now())
                    >= 5.)
            },
            "seek applied",
        )?;
        self.client.send(Command::SetPlaying(false));
        self.client.send(Command::SetPlaying(false));
        eventually(
            || {
                let playback = self.client.state.snapshot().playback.clone();
                Ok(!playback.playing && playback.paused)
            },
            "absolute pause requests remain paused",
        )?;
        assert_eq!(
            self.services
                .playback()
                .snapshot()?
                .blocking_result()?
                .output,
            Some(confirmed_output),
            "pausing must retain the confirmed opened endpoint"
        );
        let paused = self
            .client
            .state
            .snapshot()
            .playback
            .clone()
            .at(Instant::now());
        thread::sleep(Duration::from_millis(150));
        assert!(
            (self
                .client
                .state
                .snapshot()
                .playback
                .clone()
                .at(Instant::now())
                - paused)
                .abs()
                < 0.1
        );
        for position in [12., 3.] {
            self.client.send(Command::Seek(position));
            eventually(
                || {
                    let playback = self.client.state.snapshot().playback.clone();
                    Ok(!playback.playing && (playback.at(Instant::now()) - position).abs() < 0.1)
                },
                "paused seek updates the service clock",
            )?;
            thread::sleep(Duration::from_millis(150));
            let playback = self.client.state.snapshot().playback.clone();
            assert!(!playback.playing);
            assert!((playback.at(Instant::now()) - position).abs() < 0.1);
        }
        // A burst is interpreted by the ordered service, even while all native
        // controls still show the same paused/off projection.
        self.client.send(Command::TogglePlay);
        self.client.send(Command::TogglePlay);
        self.client.send(Command::ToggleShuffle);
        self.client.send(Command::ToggleShuffle);
        self.client.send(Command::CycleRepeat);
        self.client.send(Command::CycleRepeat);
        eventually(
            || {
                let playback = self.client.state.snapshot().playback.clone();
                Ok(!playback.playing
                    && playback.repeat == crate::service_adapter::state::RepeatMode::One
                    && playback.shuffle == crate::service_adapter::state::ShuffleMode::Off)
            },
            "rapid relative controls execute once each against current service state",
        )?;
        self.services
            .playback()
            .repeat(sumi_application::player::RepeatMode::Off)?
            .blocking_result()?;
        thread::sleep(Duration::from_millis(150));
        assert!(!self.client.state.snapshot().playback.clone().playing);
        self.client.send(Command::SetPlaying(true));
        self.client.send(Command::SetPlaying(true));
        eventually(
            || {
                let playback = self.client.state.snapshot().playback.clone();
                Ok(playback.playing && playback.at(Instant::now()) > 3.2)
            },
            "resume advances from the paused seek",
        )?;
        Ok(())
    }

    fn verify_queue_search_and_clear(&self) -> Result<()> {
        self.client.send(Command::TogglePlay);
        let search = self
            .client
            .state
            .snapshot()
            .catalog
            .clone()
            .collections
            .search
            .clone();
        assert!(
            thread::spawn(move || search.matching("does not match"))
                .join()
                .map_err(|_| anyhow!("search worker panicked"))?
                .is_empty()
        );
        let entry = self.client.state.snapshot().catalog.clone().queue[0].entry_id;
        self.client.send(Command::RemoveQueue(entry));
        eventually(
            || {
                Ok(self
                    .client
                    .state
                    .snapshot()
                    .catalog
                    .clone()
                    .queue
                    .is_empty())
            },
            "remove queue entry",
        )?;
        let media_id = self.client.state.snapshot().catalog.clone().library.tracks[0]
            .media_id
            .clone();
        self.client.send(Command::EnqueueMedia(vec![media_id]));
        eventually(
            || Ok(self.client.state.snapshot().catalog.clone().queue.len() == 1),
            "enqueue after removal",
        )?;
        self.client.send(Command::ClearQueue);
        eventually(
            || {
                Ok(self
                    .client
                    .state
                    .snapshot()
                    .catalog
                    .clone()
                    .queue
                    .is_empty())
            },
            "clear persistent queue",
        )?;
        Ok(())
    }

    fn verify_nested_folder_filter(&self) -> Result<()> {
        fs::create_dir(&self.child).context("create nested fixture folder")?;
        fs::copy(&self.audio, self.child.join("second.wav"))
            .context("copy nested silent fixture")?;
        self.services
            .analysis()
            .scan_library(
                sumi_application::application::analysis::LibraryScanRequest {
                    path: self
                        .directory
                        .path()
                        .join("music")
                        .to_string_lossy()
                        .into_owned(),
                    display_name: None,
                    source_key: None,
                    mode: Default::default(),
                },
            )?
            .blocking_result()?;
        eventually(
            || {
                Ok(self
                    .client
                    .state
                    .snapshot()
                    .catalog
                    .clone()
                    .library
                    .tracks
                    .len()
                    == 2)
            },
            "rescan nested folder",
        )?;
        let folder_path = {
            let catalog = self.client.state.snapshot().catalog.clone();
            let folders = &catalog.collections.folders;
            assert_eq!(folders.nodes.len(), 2);
            assert_eq!(folders.nodes[0].count, 2);
            assert_eq!(folders.nodes[1].count, 1);
            folders.nodes[1].path.clone()
        };
        let catalog = self.client.state.snapshot().catalog.clone();
        let visible = thread::spawn(move || {
            let scope = crate::local_catalog::TrackScope {
                route: crate::navigation::Route::Folders,
                folder_path: Some(folder_path),
            };
            let index = catalog
                .collections
                .search
                .in_order(scope.indices(&catalog.library));
            let visible = index.sorted_order(crate::track_sort::Sort::default());
            visible
                .iter()
                .map(|&i| catalog.library.tracks[i].file_name.clone())
                .collect::<Vec<_>>()
        })
        .join()
        .map_err(|_| anyhow!("folder filter worker panicked"))?;
        assert_eq!(visible, ["second.wav"]);
        Ok(())
    }

    fn verify_online_preparation_and_playlist_delete(&self) -> Result<()> {
        use sumi_application::application::queue::{QueueAction, QueueItem, QueueSource};
        let local = |path: &Path| {
            QueueItem::Source(QueueSource {
                path: path.to_string_lossy().into_owned(),
                source_key: None,
            })
        };
        // A later transport intent invalidates a completed online preparation before
        // it can replace the queue. Seek is a barrier on the same command lane;
        // local filters intentionally run independently.
        let stale = self.client.begin_online_preparation();
        // Even an idempotent system Pause cancels a pending online start.
        self.client.send(Command::SetPlaying(false));
        assert!(!self.client.online_preparation_current(stale));
        self.client.send(Command::PreparedOnline {
            generation: stale,
            items: vec![local(&self.audio)],
            account: None,
            action: QueueAction::Play(0),
        });
        self.client.send(Command::Seek(7.));
        eventually(
            || {
                let playback = self.client.state.snapshot().playback.clone();
                Ok(!playback.playing && (playback.at(Instant::now()) - 7.).abs() < 0.1)
            },
            "stale preparation processed",
        )?;
        assert!(
            self.client
                .state
                .snapshot()
                .catalog
                .clone()
                .queue
                .is_empty()
        );
        assert!(!self.client.state.snapshot().playback.clone().playing);
        let generation = self.client.begin_online_preparation();
        self.client.send(Command::PreparedOnline {
            generation,
            items: vec![local(&self.audio), local(&self.child.join("second.wav"))],
            account: None,
            action: QueueAction::Play(1),
        });
        eventually(
            || {
                let playback = self.client.state.snapshot().playback.clone();
                Ok(
                    self.client.state.snapshot().catalog.clone().queue.len() == 2
                        && playback.playing
                        && playback
                            .file_path
                            .as_ref()
                            .is_some_and(|path| path.ends_with("second.wav")),
                )
            },
            "prepared collection commits and plays",
        )?;
        let generation = self.client.begin_online_preparation();
        self.client.send(Command::PreparedOnline {
            generation,
            items: vec![local(&self.audio)],
            account: None,
            action: QueueAction::Append,
        });
        eventually(
            || Ok(self.client.state.snapshot().catalog.clone().queue.len() == 3),
            "prepared append preserves existing queue",
        )?;
        self.client.send(Command::TogglePlay);
        self.client.send(Command::ClearQueue);
        eventually(
            || {
                Ok(self
                    .client
                    .state
                    .snapshot()
                    .catalog
                    .clone()
                    .queue
                    .is_empty())
            },
            "prepared collection cleanup",
        )?;
        // Exercise the same playlist and destructive mutation contracts as the
        // native batch dialog, using only this test's disposable second file.
        let disposable_id = self
            .client
            .state
            .snapshot()
            .catalog
            .clone()
            .library
            .tracks
            .iter()
            .find(|track| track.file_name == "second.wav")
            .ok_or_else(|| anyhow!("nested scan omitted second.wav"))?
            .media_id
            .clone();
        let playlist = self
            .services
            .library()
            .create_playlist("native".into(), None)?
            .blocking_result()?;
        self.services
            .library()
            .add_playlist_items(playlist.playlist_id.clone(), vec![disposable_id.clone()])?
            .blocking_result()?;
        assert_eq!(
            self.services
                .library()
                .playlist(playlist.playlist_id.clone())?
                .blocking_result()?
                .items
                .len(),
            1
        );
        self.services
            .library()
            .delete_file(disposable_id)?
            .blocking_result()?;
        eventually(
            || {
                Ok(self
                    .client
                    .state
                    .snapshot()
                    .catalog
                    .clone()
                    .library
                    .tracks
                    .len()
                    == 1)
            },
            "file deletion updates catalog",
        )?;
        let remaining_items = self
            .services
            .library()
            .playlist(playlist.playlist_id)?
            .blocking_result()?
            .items;
        assert!(remaining_items.is_empty());
        Ok(())
    }

    fn shutdown_and_verify_restart(self) -> Result<()> {
        let Self {
            directory,
            mut runtime,
            client,
            ..
        } = self;
        let close = Instant::now();
        runtime.request_shutdown();
        client.shutdown()?;
        runtime.shutdown()?;
        assert!(close.elapsed() < Duration::from_secs(15));
        let (runtime, services) = sumi_application::application::AppRuntime::start(
            sumi_application::application::AppOptions::in_directory(directory.path().join("data")),
        )?;
        assert_eq!(
            services
                .library()
                .catalog()?
                .blocking_result()?
                .tracks
                .len(),
            1
        );
        let restored = services.settings().snapshot()?.blocking_result()?;
        assert!(!restored.desired.eq_enabled);
        assert_eq!(
            restored.desired.eq_type,
            sumi_application::config::EqType::Fir
        );
        assert_eq!(restored.desired.eq_preamp_db, -2.);
        runtime.shutdown()?;
        directory.cleanup()?;
        Ok(())
    }
}
