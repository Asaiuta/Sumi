use super::*;
use std::time::Duration;
use sumi_application::app_database::{QueueEntrySource, QueueEntryStatus, QueueSourceAccess};
use sumi_application::application::playback::PlaybackSnapshot;

// Explicit projection input, independent of runtime startup and persisted defaults.
fn snapshot() -> PlaybackSnapshot {
    PlaybackSnapshot {
        heartbeat: false,
        fm: None,
        is_playing: false,
        is_paused: false,
        is_loading: false,
        track_identity_pending: false,
        duration: 0.,
        current_time: 0.,
        speed: Default::default(),
        seek_revision: 0,
        ab_loop: Default::default(),
        sleep_timer: Default::default(),
        file_path: None,
        media_id: None,
        track_id: None,
        provider_metadata: None,
        current_queue_entry_id: None,
        ncm_source_page_url: None,
        volume: 0.5,
        device_id: None,
        exclusive_mode: false,
        output: None,
        eq_type: "iir".into(),
        dither_enabled: false,
        replaygain_enabled: false,
        loudness_enabled: false,
        loudness_mode: "off".into(),
        target_lufs: -14.,
        preamp_db: 0.,
        rg_track_gain: None,
        rg_album_gain: None,
        rg_track_peak: None,
        rg_album_peak: None,
        saturation_enabled: false,
        saturation_drive: 0.,
        saturation_mix: 0.,
        crossfeed_enabled: false,
        crossfeed_mix: 0.,
        dynamic_loudness_enabled: false,
        dynamic_loudness_strength: 0.,
        dynamic_loudness_factor: 1.,
        output_bits: 32,
        noise_shaper_curve: "none".into(),
        target_samplerate: None,
        resample_quality: "high".into(),
        preemptive_resample: false,
        title: None,
        artist: None,
        album: None,
        track_number: None,
        disc_number: None,
        genre: None,
        year: None,
        has_cover_art: false,
        external_artwork_url: None,
        repeat_mode: RepeatMode::Off,
        shuffle_mode: ShuffleMode::Off,
    }
}

#[test]
fn service_snapshot_is_the_only_playback_projection() {
    let now = Instant::now();
    let mut state = snapshot();
    state.duration = 100.;
    state.current_time = 10.;
    state.is_playing = true;
    state.file_path = Some("first.wav".into());
    state.media_id = Some("first".into());
    state.current_queue_entry_id = Some(11);
    state.title = Some("First".into());
    state.speed.desired.speed = 2.;

    let mut playback = Playback::default();
    assert!(playback.apply_snapshot(&state, now));
    assert_eq!(playback.position, 10.);
    assert_eq!(playback.at(now + Duration::from_secs(1)), 11.);
    assert_eq!(playback.title, "First");
    assert_eq!(playback.current_queue_entry_id, Some(11));

    let later = now + Duration::from_millis(10);
    assert!(!playback.apply_snapshot(&state, later));
    assert_eq!(playback.anchor, now);

    state.current_time = 25.;
    state.file_path = Some("second.wav".into());
    state.media_id = Some("second".into());
    state.current_queue_entry_id = Some(12);
    state.title = None;
    assert!(playback.apply_snapshot(&state, later));
    assert_eq!(playback.position, 25.);
    assert_eq!(playback.title, "second.wav");
    assert_eq!(playback.current_queue_entry_id, Some(12));
}

#[test]
fn pending_track_identity_does_not_keep_the_previous_track_visible() {
    let now = Instant::now();
    let mut playback = Playback::default();
    let mut state = snapshot();
    state.file_path = Some("old.wav".into());
    state.title = Some("Old track".into());
    state.current_queue_entry_id = Some(11);
    assert!(playback.apply_snapshot(&state, now));
    assert_eq!(playback.title, "Old track");

    state.track_identity_pending = true;
    state.file_path = None;
    state.media_id = None;
    state.track_id = None;
    state.provider_metadata = None;
    state.current_queue_entry_id = None;
    state.title = None;
    state.artist = None;
    state.album = None;
    state.has_cover_art = false;
    assert!(playback.apply_snapshot(&state, now + Duration::from_millis(10)));

    assert!(playback.title.is_empty());
    assert!(playback.file_path.is_none());
    assert!(playback.current_queue_entry_id.is_none());
}

#[test]
fn effective_speed_controls_clock_and_duration_bounds_it() {
    let now = Instant::now();
    let mut state = snapshot();
    state.duration = 12.;
    state.current_time = 10.;
    state.is_playing = true;
    state.speed.effective_rate = 2.;

    let mut playback = Playback::default();
    assert!(playback.apply_snapshot(&state, now));
    assert_eq!(playback.at(now + Duration::from_millis(500)), 11.);
    assert_eq!(playback.at(now + Duration::from_secs(2)), 12.);

    state.current_time = 100.;
    state.is_playing = false;
    assert!(playback.apply_snapshot(&state, now));
    assert_eq!(playback.position, 12.);
    assert_eq!(playback.at(now + Duration::from_secs(2)), 12.);
}

#[test]
fn queue_rows_follow_the_accepted_current_entry_identity() {
    let now = Instant::now();
    let mut state = snapshot();
    state.file_path = Some("same.wav".into());
    state.media_id = Some("same".into());
    state.current_queue_entry_id = Some(11);

    let row = |entry_id| sumi_application::app_database::QueueEntryRecord {
        source: QueueEntrySource::Path {
            path: "same.wav".into(),
            access: QueueSourceAccess::Public,
            online: None,
        },
        queue_id: "active".into(),
        entry_id,
        position_index: entry_id,
        shuffle_index: None,
        media_id: Some("same".into()),
        status: QueueEntryStatus::Playing,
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
    assert!(playback.apply_snapshot(&state, now));
    assert!(first.is_current(&playback));
    assert!(!second.is_current(&playback));

    state.current_queue_entry_id = Some(12);
    assert!(playback.apply_snapshot(&state, now));
    assert!(!first.is_current(&playback));
    assert!(second.is_current(&playback));
}

#[test]
fn lyric_lookup_handles_leading_silence_exact_boundary_and_backward_seek() {
    let lines = [
        LyricLine {
            time: 2.,
            end_time: None,
            text: "first".into(),
            translated: None,
            roman: None,
            words: vec![],
        },
        LyricLine {
            time: 5.,
            end_time: None,
            text: "second".into(),
            translated: None,
            roman: None,
            words: vec![],
        },
    ];
    assert_eq!(active_line(&lines, 1.99), None);
    assert_eq!(active_line(&lines, 2.), Some(0));
    assert_eq!(active_line(&lines, 5.), Some(1));
    assert_eq!(active_line(&lines, 4.), Some(0));
}
