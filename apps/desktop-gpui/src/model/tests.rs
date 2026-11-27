use super::*;
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use sumi_app::application::{AppOptions, AppRuntime, messages::Event, playback::PlaybackSnapshot};

fn snapshot() -> PlaybackSnapshot {
    static INITIAL: OnceLock<PlaybackSnapshot> = OnceLock::new();
    INITIAL
        .get_or_init(|| {
            let directory =
                std::env::temp_dir().join(format!("sumi-projection-{}", rand::random::<u64>()));
            let (owner, services) =
                AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
            let snapshot = services
                .playback()
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap();
            owner.shutdown().unwrap();
            std::fs::remove_dir_all(directory).unwrap();
            snapshot
        })
        .clone()
}

#[test]
fn desired_speed_does_not_advance_the_clock_before_effective_output() {
    let now = Instant::now();
    let mut state = snapshot();
    state.duration = 100.0;
    state.current_time = 10.0;
    state.is_playing = true;
    state.speed.desired.speed = 2.0;
    let mut playback = Playback::default();
    playback.apply_snapshot(&state, now);
    assert_eq!(playback.at(now + Duration::from_secs(1)), 11.0);
    state.speed.effective.speed = 2.0;
    state.speed.effective_rate = 2.0;
    assert!(playback.apply_snapshot_reply(&state, &playback.stamp(), ReplyScope::Snapshot, now));
    assert_eq!(playback.at(now + Duration::from_secs(1)), 12.0);
}

#[test]
fn duplicate_queue_entries_use_cursor_identity_and_reject_the_old_snapshot() {
    let now = Instant::now();
    let mut state = snapshot();
    state.file_path = Some("same.wav".into());
    state.media_id = Some("same".into());
    state.current_queue_entry_id = Some(11);
    let row = |entry_id| sumi_app::app_database::QueueEntryRecord {
        track_id: None,
        online_user_id: None,
        queue_id: "active".into(),
        entry_id,
        position_index: entry_id,
        shuffle_index: None,
        source_path: "same.wav".into(),
        source_key: None,
        source_identity: "same".into(),
        media_id: Some("same".into()),
        status: "playing".into(),
        added_at_epoch_secs: 0,
        updated_at_epoch_secs: 0,
        title: None,
        artist: None,
        album: None,
        duration_secs: None,
        has_cover_art: false,
        external_artwork_url: None,
    };
    let first = row(11);
    let second = row(12);
    let mut playback = Playback::default();
    playback.apply_snapshot(&state, now);
    let stale = playback.stamp();
    assert!(first.is_current(&playback));
    assert!(!second.is_current(&playback));

    let mut next = state.clone();
    next.current_queue_entry_id = Some(12);
    assert!(playback.apply_snapshot_reply(&next, &playback.stamp(), ReplyScope::Snapshot, now));
    assert!(!first.is_current(&playback));
    assert!(second.is_current(&playback));
    assert!(!playback.apply_snapshot_reply(&state, &stale, ReplyScope::Snapshot, now));
    assert!(!playback.apply_snapshot_reply(&state, &stale, ReplyScope::Volume, now));

    next.current_queue_entry_id = None;
    assert!(playback.apply_snapshot_reply(&next, &playback.stamp(), ReplyScope::Snapshot, now));
    assert!(!first.is_current(&playback));
    assert!(!second.is_current(&playback));
}

#[test]
fn ab_receipts_publish_without_clock_changes_and_reject_stale_reads() {
    use sumi_app::application::playback::{AbLoopMode, AbLoopSnapshot};
    let now = Instant::now();
    let mut state = snapshot();
    state.duration = 100.;
    state.current_time = 12.;
    state.file_path = Some("a.wav".into());
    state.ab_loop.generation = 4;
    let mut p = Playback::default();
    p.apply_snapshot(&state, now);
    let stale = p.stamp();
    let mut enabled = state.clone();
    enabled.ab_loop = AbLoopSnapshot {
        generation: 4,
        a: Some(10.),
        b: Some(20.),
        enabled: true,
        mode: AbLoopMode::Preparing,
        ..Default::default()
    };
    assert!(p.apply_snapshot_reply(&enabled, &p.stamp(), ReplyScope::Snapshot, now));
    assert_eq!(p.ab_loop, enabled.ab_loop);
    assert_eq!((p.position, p.anchor), (12., now));
    assert!(!p.apply_snapshot_reply(&state, &stale, ReplyScope::Snapshot, now));
    assert!(!p.apply_snapshot_reply(&enabled, &p.stamp(), ReplyScope::Snapshot, now));
    enabled.ab_loop.mode = AbLoopMode::SourceSeek;
    enabled.ab_loop.error = Some("source unavailable".into());
    assert!(p.apply_snapshot_reply(&enabled, &p.stamp(), ReplyScope::Snapshot, now));
    assert_eq!(p.ab_loop.error.as_deref(), Some("source unavailable"));
    state.ab_loop.generation = 5;
    assert!(p.apply_snapshot_reply(&state, &p.stamp(), ReplyScope::Snapshot, now));
    assert_eq!(p.ab_loop.generation, 5);
    assert!(!p.ab_loop.enabled);
    assert_eq!((p.ab_loop.a, p.ab_loop.b), (None, None));
}

#[test]
fn snapshot_merge_preserves_newer_transport_and_command_fields() {
    let now = Instant::now();
    let state = |position, volume| PlaybackSnapshot {
        current_time: position,
        duration: 100.,
        is_playing: true,
        volume,
        file_path: Some("a.wav".into()),
        media_id: Some("a".into()),
        title: Some("A".into()),
        ..snapshot()
    };
    let mut p = Playback::default();
    p.apply_snapshot(&state(1., 0.7), now);
    let stamp = p.stamp();
    p.apply_application_event(
        &Event::Position {
            position: 3.,
            timestamp: 0,
        },
        now,
    );
    assert!(p.apply_snapshot_reply(&state(1., 0.5), &stamp, ReplyScope::Snapshot, now));
    assert_eq!((p.position, p.volume), (3., 0.5));
    for event in [
        Event::Pause {
            position: 2.9,
            timestamp: 0,
        },
        Event::Seek {
            position: 2.9,
            timestamp: 0,
            revision: 1,
        },
    ] {
        let stamp = p.stamp();
        p.apply_application_event(&event, now);
        assert!(!p.apply_snapshot_reply(&state(2., 0.1), &stamp, ReplyScope::Snapshot, now));
        assert_eq!(p.position, 2.9);
    }
    let read = p.stamp();
    let command = p.stamp();
    assert!(p.apply_snapshot_reply(&state(2., 0.3), &command, ReplyScope::Volume, now));
    assert!(!p.apply_snapshot_reply(&state(2., 0.9), &read, ReplyScope::Snapshot, now));
    assert_eq!(p.volume, f64::from(0.3f32));
    let old = p.stamp();
    let next = PlaybackSnapshot {
        duration: 50.,
        file_path: Some("b.wav".into()),
        media_id: Some("b".into()),
        ..snapshot()
    };
    p.apply_application_event(&Event::TrackChanged(Arc::new(next)), now);
    assert!(!p.apply_snapshot_reply(&state(2., 0.9), &old, ReplyScope::Volume, now));
    let mut stable = Playback::default();
    stable.apply_snapshot(&state(1., 0.7), now);
    let stamp = stable.stamp();
    assert!(!stable.apply_snapshot_reply(&state(1., 0.7), &stamp, ReplyScope::Snapshot, now));
}

#[test]
fn track_change_restores_transport_and_clears_missing_metadata() {
    let now = Instant::now();
    let mut p = Playback::default();
    let old = PlaybackSnapshot {
        duration: 180.,
        current_time: 12.,
        is_playing: true,
        title: Some("新曲".into()),
        artist: Some("Artist".into()),
        album: Some("Album".into()),
        has_cover_art: true,
        track_id: Some(sumi_app::TrackId::Ncm(42)),
        ..snapshot()
    };
    assert!(p.apply_application_event(&Event::TrackChanged(Arc::new(old)), now));
    assert_eq!(p.at(now + Duration::from_secs(1)), 13.);
    assert_eq!(p.title, "新曲");
    assert_eq!(p.track_id, Some(sumi_app::TrackId::Ncm(42)));
    let next = PlaybackSnapshot {
        duration: 12.,
        file_path: Some("new.wav".into()),
        ..snapshot()
    };
    assert!(p.apply_application_event(&Event::TrackChanged(Arc::new(next)), now));
    assert_eq!(p.title, "new.wav");
    assert!(p.artist.is_empty() && p.album.is_empty() && !p.has_cover_art);
    assert_eq!(p.track_id, None);
}

#[test]
fn transport_pause_seek_and_duration_bound_the_interpolated_clock() {
    let now = Instant::now();
    let mut p = Playback::default();
    p.apply_snapshot(
        &PlaybackSnapshot {
            duration: 10.,
            current_time: 4.,
            is_playing: true,
            ..snapshot()
        },
        now,
    );
    assert_eq!(p.at(now + Duration::from_secs(2)), 6.);
    assert_eq!(p.at(now + Duration::from_secs(30)), 10.);
    assert!(p.apply_application_event(
        &Event::Pause {
            position: 5.,
            timestamp: 0
        },
        now
    ));
    assert_eq!(p.at(now + Duration::from_secs(30)), 5.);
    assert!(p.paused);
    assert!(p.apply_application_event(
        &Event::Seek {
            position: 1.,
            timestamp: 0,
            revision: 1
        },
        now
    ));
    assert_eq!(p.at(now + Duration::from_secs(30)), 1.);
    assert!(p.paused);
    assert!(p.apply_application_event(&Event::PlaybackEnded(10.), now));
    assert!(!p.paused && !p.playing);
    let stopped = p.stamp();
    let paused = PlaybackSnapshot {
        duration: 10.,
        current_time: 10.,
        is_paused: true,
        seek_revision: 1,
        ..snapshot()
    };
    assert!(p.apply_snapshot_reply(&paused, &stopped, ReplyScope::Snapshot, now));
    assert!(p.paused && !p.playing);
}

#[test]
fn explicit_short_seek_is_distinct_from_clock_and_play_state_updates() {
    let now = Instant::now();
    let mut p = Playback {
        duration: 20.,
        ..Playback::default()
    };
    for event in [
        Event::Position {
            position: 5.,
            timestamp: 0,
        },
        Event::Play {
            position: 5.,
            timestamp: 0,
        },
        Event::Pause {
            position: 5.,
            timestamp: 0,
        },
    ] {
        assert!(p.apply_application_event(&event, now));
        assert_eq!(p.seek_revision, 0);
    }
    assert!(p.apply_application_event(
        &Event::Seek {
            position: 4.9,
            timestamp: 0,
            revision: 1
        },
        now
    ));
    assert_eq!(p.seek_revision, 1);
    assert!(p.apply_application_event(
        &Event::Position {
            position: 4.9,
            timestamp: 0
        },
        now
    ));
    assert_eq!(p.seek_revision, 1);
}

#[test]
fn invalid_positions_and_unrelated_events_do_not_mutate_state() {
    let now = Instant::now();
    let mut p = Playback::default();
    for event in [
        Event::QueueUpdated,
        Event::Position {
            position: -2.,
            timestamp: 0,
        },
        Event::Seek {
            position: f64::NAN,
            timestamp: 0,
            revision: 9,
        },
        Event::Pause {
            position: f64::INFINITY,
            timestamp: 0,
        },
    ] {
        assert!(!p.apply_application_event(&event, now));
    }
    assert_eq!(p.revision, 0);
    assert_eq!(p.seek_revision, 0);
}

#[test]
fn lyric_lookup_handles_leading_silence_exact_boundary_and_backward_seek() {
    let lines = [1., 3., 6.].map(|time| LyricLine {
        time,
        end_time: None,
        text: "a".into(),
        translated: None,
        roman: None,
        words: vec![],
    });
    assert_eq!(active_line(&lines, 0.), None);
    assert_eq!(active_line(&lines, 3.), Some(1));
    assert_eq!(active_line(&lines, 10.), Some(2));
    assert_eq!(active_line(&lines, 2.), Some(0));
    assert_eq!(active_line(&[], 2.), None);
}

#[test]
fn requested_seek_holds_the_display_clock_until_the_engine_confirms() {
    let now = Instant::now();
    let playing = |position, revision| PlaybackSnapshot {
        duration: 100.,
        current_time: position,
        is_playing: true,
        seek_revision: revision,
        ..snapshot()
    };
    let mut p = Playback::default();
    p.apply_snapshot(&playing(3., 0), now);
    assert_eq!(p.at(now), 3.);

    // The user asks for 50s; the engine has not applied it yet.
    p.intend_seek(50., now);
    assert_eq!(p.at(now), 50.);

    // A position event from before the seek must not pull the display back.
    p.apply_application_event(
        &Event::Position {
            position: 3.4,
            timestamp: 0,
        },
        now,
    );
    assert_eq!((p.position, p.at(now)), (3.4, 50.));

    // Nor must a snapshot still carrying the old position.
    p.apply_snapshot(&playing(3.5, 0), now);
    assert_eq!((p.position, p.at(now)), (3.5, 50.));

    // A snapshot that advances the revision is the engine confirming the seek.
    p.apply_snapshot(&playing(50., 1), now);
    assert_eq!(p.at(now), 50.);
    assert_eq!(p.seek_intent_position(now), None);

    // Once confirmed the clock interpolates again, so it keeps running.
    assert!(p.at(now + Duration::from_secs(1)) > 50.);
}

#[test]
fn rejected_snapshot_reply_does_not_confirm_a_shared_seek_intent() {
    let now = Instant::now();
    let make_snapshot = |position, seek_revision, is_playing| PlaybackSnapshot {
        duration: 100.,
        current_time: position,
        seek_revision,
        is_playing,
        ..snapshot()
    };
    let mut playback = Playback::default();
    playback.apply_snapshot(&make_snapshot(3., 0, true), now);
    let stale = playback.stamp();
    playback.intend_seek(50., now);

    playback.apply_application_event(
        &Event::Pause {
            position: 3.4,
            timestamp: 0,
        },
        now,
    );
    assert!(!playback.apply_snapshot_reply(
        &make_snapshot(50., 1, false),
        &stale,
        ReplyScope::Snapshot,
        now,
    ));
    assert_eq!(playback.seek_intent_position(now), Some(50.));

    assert!(playback.apply_snapshot_reply(
        &make_snapshot(50., 1, false),
        &playback.stamp(),
        ReplyScope::Snapshot,
        now,
    ));
    assert_eq!(playback.seek_intent_position(now), None);
}

#[test]
fn unconfirmed_seek_expires_instead_of_freezing_the_clock() {
    let now = Instant::now();
    let mut p = Playback::default();
    p.apply_snapshot(
        &PlaybackSnapshot {
            duration: 100.,
            current_time: 3.,
            is_playing: true,
            ..snapshot()
        },
        now,
    );
    p.intend_seek(50., now);
    assert_eq!(p.at(now), 50.);
    // A seek the engine never applies must not pin the display forever: once
    // the intent expires the clock returns to the real, interpolated position.
    let late = now + Duration::from_millis(2_001);
    assert!((p.at(late) - 5.001).abs() < 1e-6);
    assert_eq!(p.seek_intent_position(late), None);
}

#[test]
fn track_change_and_stop_discard_a_pending_seek() {
    let now = Instant::now();
    let mut p = Playback::default();
    p.apply_snapshot(
        &PlaybackSnapshot {
            duration: 100.,
            current_time: 3.,
            is_playing: true,
            ..snapshot()
        },
        now,
    );
    p.intend_seek(50., now);
    p.apply_application_event(
        &Event::Stop {
            position: 0.,
            timestamp: 0,
        },
        now,
    );
    assert_eq!(p.seek_intent_position(now), None);

    p.intend_seek(50., now);
    let next = PlaybackSnapshot {
        duration: 40.,
        current_time: 0.,
        file_path: Some("b.wav".into()),
        media_id: Some("b".into()),
        ..snapshot()
    };
    p.apply_application_event(&Event::TrackChanged(Arc::new(next)), now);
    assert_eq!(p.seek_intent_position(now), None);
    assert_eq!(p.at(now), 0.);
}

#[test]
fn snapshot_recovers_small_seek_and_events_do_not_double_count_it() {
    let mut state = PlaybackSnapshot {
        duration: 100.,
        current_time: 5.,
        ..snapshot()
    };
    let now = Instant::now();
    let mut projection = Playback::default();
    projection.apply_snapshot(&state, now);
    let before = projection.stamp();
    state.current_time = 5.01;
    state.seek_revision = 2;
    assert!(projection.apply_snapshot_reply(&state, &before, ReplyScope::Snapshot, now));
    assert_eq!((projection.seek_revision, projection.position), (2, 5.01));
    assert!(projection.apply_application_event(
        &Event::Seek {
            position: 5.01,
            timestamp: 1,
            revision: 2
        },
        now
    ));
    assert_eq!(projection.seek_revision, 2);
    assert!(!projection.apply_application_event(
        &Event::Seek {
            position: 1.,
            timestamp: 0,
            revision: 1
        },
        now
    ));
    assert_eq!(projection.position, 5.01);
    let transport = projection.transport_revision;
    projection.apply_application_event(
        &Event::Position {
            position: 6.,
            timestamp: 2,
        },
        now,
    );
    assert_eq!(projection.seek_revision, 2);
    assert_eq!(projection.transport_revision, transport);
}
