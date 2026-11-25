//! Real embedded application tests using isolated local PCM, lyrics and SQLite.
mod equalizer;
use crate::client::{Client, Command};
use crate::model::QueueEntryPresentation as _;
use std::{
    fs, thread,
    time::{Duration, Instant},
};

pub(crate) fn eventually(mut check: impl FnMut() -> bool, message: &str) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        if check() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("Timed out: {message}");
}

pub(crate) fn write_wave(audio: &std::path::Path, seconds: u32) {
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
    fs::write(audio, wave).expect("write silent audio");
}

#[test]
#[ignore = "requires a real output device; isolated embedded audio runtime"]
fn cache_clear_preserves_playback_preload_seek_and_replay() {
    use sumi_app::application::{
        AppOptions, AppRuntime, cache_usage::ClearCache, queue::QueueSource,
    };
    let directory =
        std::env::temp_dir().join(format!("sumi-clear-playback-{}", rand::random::<u64>()));
    fs::create_dir(&directory).unwrap();
    let options = AppOptions::in_directory(&directory);
    let songs = options.paths.cache_dir.join("ncm-audio");
    fs::create_dir_all(&songs).unwrap();
    let files = [songs.join("1_standard.wav"), songs.join("2_standard.wav")];
    write_wave(&files[0], 40);
    fs::copy(&files[0], &files[1]).unwrap();
    fs::write(songs.join("3_standard.wav.part"), [1]).unwrap();
    let (runtime, services) = AppRuntime::start(options).unwrap();
    let sources = files.map(|file| QueueSource {
        path: file.canonicalize().unwrap().to_string_lossy().into_owned(),
        source_key: None,
    });
    let queue = services.queue();
    queue
        .replace(sources.to_vec())
        .unwrap()
        .blocking_result()
        .unwrap();
    let entries = queue.entries().unwrap().blocking_result().unwrap();
    let play_first = || {
        queue
            .play(Some(entries[0].entry_id), None)
            .unwrap()
            .blocking_result()
            .unwrap()
    };
    let playing = |index: usize, start: f64| {
        eventually(
            || {
                let snapshot = services
                    .playback()
                    .snapshot()
                    .unwrap()
                    .blocking_result()
                    .unwrap();
                snapshot.is_playing
                    && snapshot.file_path.as_deref() == Some(&sources[index].path)
                    && snapshot.current_time > start
            },
            "cached track advances on the real device",
        );
    };
    play_first();
    playing(0, 0.05);
    queue
        .preload(sources[1].clone(), Some(entries[1].entry_id))
        .unwrap()
        .blocking_result()
        .unwrap();
    eventually(
        || {
            services
                .playback()
                .queue_status()
                .unwrap()
                .blocking_result()
                .unwrap()
                .pending_ready
        },
        "next cache ready",
    );
    let remaining = services
        .diagnostics()
        .clear_cache(ClearCache::All)
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(
        remaining.song_bytes,
        2 * fs::metadata(&sources[0].path).unwrap().len()
    );
    assert!(!songs.join("3_standard.wav.part").exists());
    playing(0, 0.1);
    assert!(
        queue
            .next()
            .unwrap()
            .blocking_result()
            .unwrap()
            .from_preload
    );
    playing(1, 0.05);
    services
        .playback()
        .seek(3.)
        .unwrap()
        .blocking_result()
        .unwrap();
    playing(1, 3.);
    play_first();
    playing(0, 0.05);
    runtime.shutdown().unwrap();
    fs::remove_dir_all(directory).unwrap();
}

#[test]
#[ignore = "requires a real output device; isolated embedded audio runtime"]
fn embedded_scan_queue_play_pause_seek_and_lyrics() {
    let directory =
        std::env::temp_dir().join(format!("sumi-native-contract-{}", rand::random::<u64>()));
    assert!(
        !directory.exists(),
        "Refuse to overwrite existing test data"
    );
    fs::create_dir_all(directory.join("music")).expect("create test music directory");
    let audio = directory.join("music/silence.wav");
    write_wave(&audio, 40);
    fs::write(
        audio.with_extension("lrc"),
        "[00:00.00]开始\n[00:04.00]继续\n",
    )
    .expect("write lyrics");
    let (mut runtime, services) = sumi_app::application::AppRuntime::start(
        sumi_app::application::AppOptions::in_directory(directory.join("data")),
    )
    .expect("start embedded application");
    let client = Client::new(services.clone()).expect("create typed native projection");
    services
        .analysis()
        .scan_library(sumi_app::application::analysis::LibraryScanRequest {
            path: directory.join("music").to_string_lossy().into_owned(),
            display_name: None,
            source_key: None,
            mode: Default::default(),
        })
        .unwrap()
        .blocking_result()
        .unwrap();
    eventually(
        || {
            client
                .catalog
                .lock()
                .is_ok_and(|c| c.library.tracks.len() == 1)
        },
        "scanned library row",
    );
    let id = client.catalog.lock().expect("catalog").library.tracks[0]
        .media_id
        .clone();
    assert_eq!(
        client.catalog.lock().unwrap().library.tracks[0]
            .codec
            .as_deref(),
        Some("pcm_s16le")
    );
    eventually(|| client.likes.snapshot().ready, "local likes loaded");
    client.likes.toggle(id.clone()).unwrap();
    eventually(
        || client.likes.snapshot().members.contains(&id),
        "like acknowledged",
    );
    // A second API consumer changes the shared collection; domain invalidation must
    // refresh the first client without a page reload.
    services
        .library()
        .set_liked(id.clone(), false)
        .unwrap()
        .blocking_result()
        .unwrap();
    eventually(
        || !client.likes.snapshot().members.contains(&id),
        "external unlike received through domain subscription",
    );
    client.send(Command::PlayLibrary {
        ids: vec![id.clone()],
        start: id.clone(),
    });
    eventually(
        || {
            client
                .playback
                .lock()
                .is_ok_and(|p| p.playing && (p.duration - 40.).abs() < 0.1)
        },
        "queue playback",
    );
    eventually(
        || client.lyrics.lock().is_ok_and(|l| l.lines.len() == 2),
        "local LRC",
    );
    eventually(
        || client.catalog.lock().is_ok_and(|c| c.queue.len() == 1),
        "persistent queue",
    );
    // Queue writes return only completion. Both external and native mutations
    // must refresh this projection through the shared domain subscription.
    services
        .queue()
        .enqueue_media(vec![id])
        .unwrap()
        .blocking_result()
        .unwrap();
    eventually(
        || client.catalog.lock().is_ok_and(|c| c.queue.len() == 2),
        "external append invalidates the queue projection",
    );
    let (first, appended) = {
        let catalog = client.catalog.lock().unwrap();
        (catalog.queue[0].entry_id, catalog.queue[1].entry_id)
    };
    let queue_updates = client.updates.subscribe(crate::updates::QUEUE);
    queue_updates.try_recv().unwrap();
    client.send(Command::PlayQueue(appended));
    eventually(
        || {
            client
                .playback
                .lock()
                .is_ok_and(|p| p.current_queue_entry_id == Some(appended))
        },
        "same-source duplicate advances the current queue identity",
    );
    eventually(
        || queue_updates.try_recv().is_ok(),
        "queue cursor notification",
    );
    {
        let playback = client.playback.lock().unwrap();
        let catalog = client.catalog.lock().unwrap();
        assert!(!catalog.queue[0].is_current(&playback));
        assert!(catalog.queue[1].is_current(&playback));
    }
    client.send(Command::RemoveQueue(first));
    eventually(
        || client.catalog.lock().is_ok_and(|c| c.queue.len() == 1),
        "native remove invalidates the queue projection",
    );
    let mut events = services.playback().events().unwrap();
    let output_deadline = Instant::now() + Duration::from_secs(20);
    let audio_before = loop {
        let audio = services
            .diagnostics()
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap()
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
        || {
            matches!(
                events.try_recv(),
                Ok(sumi_app::application::messages::Event::Position { .. })
            )
        },
        "application position stream",
    );
    // A queued position event can precede the baseline diagnostics snapshot.
    // Wait for new callback progress instead of treating delivery as new output.
    let audio_after = loop {
        let audio = services
            .diagnostics()
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap()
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
        audio_after.output_callback_activity_count > audio_before.output_callback_activity_count
    );
    assert!(audio_after.position_frames > audio_before.position_frames);
    assert_eq!(
        audio_after.dsp_stage_error_count,
        audio_before.dsp_stage_error_count
    );
    assert_eq!(audio_after.underrun_count, audio_before.underrun_count);
    let mut confirmed_output = None;
    eventually(
        || {
            confirmed_output = services
                .playback()
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .output;
            confirmed_output.is_some()
        },
        "callback-confirmed output reaches the public playback snapshot",
    );
    let confirmed_output = confirmed_output.unwrap();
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
        audio_after.audio_buffer_output_shortfall_count,
        audio_before.audio_buffer_output_shortfall_count
    );
    assert_eq!(
        audio_after.streaming_output_shortfall_count,
        audio_before.streaming_output_shortfall_count
    );
    equalizer::verify_live_equalizer(&services);
    let after_eq = services
        .diagnostics()
        .snapshot()
        .unwrap()
        .blocking_result()
        .unwrap()
        .playback;
    assert_eq!(
        after_eq.dsp_stage_error_count,
        audio_after.dsp_stage_error_count
    );
    assert_eq!(
        after_eq.stream_play_generation,
        audio_after.stream_play_generation
    );
    assert!(after_eq.output_callback_activity_count > audio_after.output_callback_activity_count);
    client.send(Command::Seek(5.));
    eventually(
        || {
            client
                .playback
                .lock()
                .is_ok_and(|p| p.at(Instant::now()) >= 5.)
        },
        "seek applied",
    );
    client.send(Command::SetPlaying(false));
    client.send(Command::SetPlaying(false));
    eventually(
        || client.playback.lock().is_ok_and(|p| !p.playing && p.paused),
        "absolute pause requests remain paused",
    );
    assert_eq!(
        services
            .playback()
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap()
            .output,
        Some(confirmed_output),
        "pausing must retain the confirmed opened endpoint"
    );
    let paused = client.playback.lock().expect("playback").at(Instant::now());
    thread::sleep(Duration::from_millis(150));
    assert!((client.playback.lock().expect("playback").at(Instant::now()) - paused).abs() < 0.1);
    for position in [12., 3.] {
        client.send(Command::Seek(position));
        eventually(
            || {
                client
                    .playback
                    .lock()
                    .is_ok_and(|p| !p.playing && (p.at(Instant::now()) - position).abs() < 0.1)
            },
            "paused seek updates the service clock",
        );
        thread::sleep(Duration::from_millis(150));
        let playback = client.playback.lock().expect("playback");
        assert!(!playback.playing);
        assert!((playback.at(Instant::now()) - position).abs() < 0.1);
    }
    // A burst is interpreted by the ordered service, even while all native
    // controls still show the same paused/off projection.
    client.send(Command::TogglePlay);
    client.send(Command::TogglePlay);
    client.send(Command::ToggleShuffle);
    client.send(Command::ToggleShuffle);
    client.send(Command::CycleRepeat);
    client.send(Command::CycleRepeat);
    eventually(
        || {
            client.playback.lock().is_ok_and(|p| {
                !p.playing
                    && p.repeat == crate::model::RepeatMode::One
                    && p.shuffle == crate::model::ShuffleMode::Off
            })
        },
        "rapid relative controls execute once each against current service state",
    );
    services
        .playback()
        .repeat(sumi_app::player::RepeatMode::Off)
        .unwrap()
        .blocking_result()
        .unwrap();
    thread::sleep(Duration::from_millis(150));
    assert!(!client.playback.lock().unwrap().playing);
    client.send(Command::SetPlaying(true));
    client.send(Command::SetPlaying(true));
    eventually(
        || {
            client
                .playback
                .lock()
                .is_ok_and(|p| p.playing && p.at(Instant::now()) > 3.2)
        },
        "resume advances from the paused seek",
    );
    client.send(Command::TogglePlay);
    let search = client.catalog.lock().unwrap().collections.search.clone();
    assert!(
        thread::spawn(move || search.matching("does not match"))
            .join()
            .unwrap()
            .is_empty()
    );
    let entry = client.catalog.lock().expect("catalog").queue[0].entry_id;
    client.send(Command::RemoveQueue(entry));
    eventually(
        || client.catalog.lock().is_ok_and(|c| c.queue.is_empty()),
        "remove queue entry",
    );
    let media_id = client.catalog.lock().expect("catalog").library.tracks[0]
        .media_id
        .clone();
    client.send(Command::EnqueueMedia(vec![media_id]));
    eventually(
        || client.catalog.lock().is_ok_and(|c| c.queue.len() == 1),
        "enqueue after removal",
    );
    client.send(Command::ClearQueue);
    eventually(
        || client.catalog.lock().is_ok_and(|c| c.queue.is_empty()),
        "clear persistent queue",
    );
    let child = directory.join("music/Child");
    fs::create_dir(&child).expect("nested fixture folder");
    fs::copy(&audio, child.join("second.wav")).expect("nested silent fixture");
    services
        .analysis()
        .scan_library(sumi_app::application::analysis::LibraryScanRequest {
            path: directory.join("music").to_string_lossy().into_owned(),
            display_name: None,
            source_key: None,
            mode: Default::default(),
        })
        .unwrap()
        .blocking_result()
        .unwrap();
    eventually(
        || {
            client
                .catalog
                .lock()
                .is_ok_and(|c| c.library.tracks.len() == 2)
        },
        "rescan nested folder",
    );
    let folder_path = {
        let catalog = client.catalog.lock().expect("catalog");
        let folders = &catalog.collections.folders;
        assert_eq!(folders.nodes.len(), 2);
        assert_eq!(folders.nodes[0].count, 2);
        assert_eq!(folders.nodes[1].count, 1);
        folders.nodes[1].path.clone()
    };
    let catalog = client.catalog.lock().unwrap().clone();
    let visible = thread::spawn(move || {
        let scope = crate::local_catalog::TrackFilter {
            route: crate::navigation::Route::Folders,
            folder_path: Some(folder_path),
            ..Default::default()
        };
        let index = catalog
            .collections
            .search
            .scoped(catalog.library.clone(), scope);
        let visible = index.sorted_order(crate::track_sort::Sort::default());
        visible
            .iter()
            .map(|&i| catalog.library.tracks[i].file_name.clone())
            .collect::<Vec<_>>()
    })
    .join()
    .unwrap();
    assert_eq!(visible, ["second.wav"]);
    // A later transport intent invalidates a completed online preparation before
    // it can replace the queue. Seek is a barrier on the same command lane;
    // local filters intentionally run independently.
    let stale = client.begin_online_preparation();
    // Even an idempotent system Pause cancels a pending online start.
    client.send(Command::SetPlaying(false));
    assert!(!client.online_preparation_current(stale));
    client.send(Command::PreparedOnline {
        generation: stale,
        start: 0,
        paths: vec![audio.to_string_lossy().into_owned()],
        append: false,
    });
    client.send(Command::Seek(7.));
    eventually(
        || {
            client
                .playback
                .lock()
                .is_ok_and(|p| !p.playing && (p.at(Instant::now()) - 7.).abs() < 0.1)
        },
        "stale preparation processed",
    );
    assert!(client.catalog.lock().expect("catalog").queue.is_empty());
    assert!(!client.playback.lock().expect("playback").playing);
    let generation = client.begin_online_preparation();
    client.send(Command::PreparedOnline {
        generation,
        start: 1,
        paths: vec![
            audio.to_string_lossy().into_owned(),
            child.join("second.wav").to_string_lossy().into_owned(),
        ],
        append: false,
    });
    eventually(
        || {
            client.catalog.lock().is_ok_and(|c| c.queue.len() == 2)
                && client.playback.lock().is_ok_and(|p| {
                    p.playing
                        && p.file_path
                            .as_ref()
                            .is_some_and(|path| path.ends_with("second.wav"))
                })
        },
        "prepared collection commits and plays",
    );
    let generation = client.begin_online_preparation();
    client.send(Command::PreparedOnline {
        generation,
        start: 0,
        paths: vec![audio.to_string_lossy().into_owned()],
        append: true,
    });
    eventually(
        || client.catalog.lock().is_ok_and(|c| c.queue.len() == 3),
        "prepared append preserves existing queue",
    );
    client.send(Command::TogglePlay);
    client.send(Command::ClearQueue);
    eventually(
        || client.catalog.lock().is_ok_and(|c| c.queue.is_empty()),
        "prepared collection cleanup",
    );
    // Exercise the same playlist and destructive mutation contracts as the
    // native batch dialog, using only this test's disposable second file.
    let disposable_id = client
        .catalog
        .lock()
        .unwrap()
        .library
        .tracks
        .iter()
        .find(|track| track.file_name == "second.wav")
        .unwrap()
        .media_id
        .clone();
    let playlist = services
        .library()
        .create_playlist("native".into(), None)
        .unwrap()
        .blocking_result()
        .unwrap();
    services
        .library()
        .add_playlist_items(playlist.playlist_id.clone(), vec![disposable_id.clone()])
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(
        services
            .library()
            .playlist(playlist.playlist_id.clone())
            .unwrap()
            .blocking_result()
            .unwrap()
            .items
            .len(),
        1
    );
    services
        .library()
        .delete_file(disposable_id)
        .unwrap()
        .blocking_result()
        .unwrap();
    eventually(
        || {
            client
                .catalog
                .lock()
                .is_ok_and(|c| c.library.tracks.len() == 1)
        },
        "file deletion updates catalog",
    );
    assert!(
        services
            .library()
            .playlist(playlist.playlist_id)
            .unwrap()
            .blocking_result()
            .unwrap()
            .items
            .is_empty()
    );
    let close = Instant::now();
    runtime.request_shutdown();
    client.shutdown().unwrap();
    runtime.shutdown().unwrap();
    assert!(close.elapsed() < Duration::from_secs(15));
    let (runtime, services) = sumi_app::application::AppRuntime::start(
        sumi_app::application::AppOptions::in_directory(directory.join("data")),
    )
    .unwrap();
    assert_eq!(
        services
            .library()
            .catalog()
            .unwrap()
            .blocking_result()
            .unwrap()
            .tracks
            .len(),
        1
    );
    let restored = services
        .settings()
        .snapshot()
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(!restored.desired.eq_enabled);
    assert_eq!(restored.desired.eq_type, "FIR");
    assert_eq!(restored.desired.eq_preamp_db, -2.);
    runtime.shutdown().unwrap();
    fs::remove_dir_all(directory).unwrap();
}
