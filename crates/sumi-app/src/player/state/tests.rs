use super::*;

fn advance_playback_clock_past_zero() {
    while playback_phase_time_ms() == 0 {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn active_slot_publish_reserves_for_a_callback_winner_after_empty_load() {
    let shared = SharedState::new();
    let callback_rt = Arc::new(super::super::streaming::rt_view::StreamingRtView::new());
    let callback_rt_weak = Arc::downgrade(&callback_rt);
    let replacement = Arc::new(super::super::streaming::rt_view::StreamingRtView::new());

    assert!(shared.streaming.windowed_session_rt.load().is_none());
    assert!(
        shared.publish_windowed_session_rt_with(Some(Arc::clone(&replacement)), || shared
            .streaming
            .windowed_session_rt
            .store(Some(Arc::clone(&callback_rt))),)
    );

    assert_eq!(shared.retired.retired_resources.len(), 1);
    assert!(Arc::ptr_eq(
        shared
            .streaming
            .windowed_session_rt
            .load()
            .as_ref()
            .unwrap(),
        &replacement,
    ));
    drop(callback_rt);
    shared.drain_retired_audio_resources();
    assert!(callback_rt_weak.upgrade().is_none());
}

#[test]
fn aliased_active_and_pending_retirements_are_deduplicated_on_owner() {
    let shared = SharedState::new();
    let rt = Arc::new(super::super::streaming::rt_view::StreamingRtView::new());
    let weak = Arc::downgrade(&rt);

    let mut reserved = Vec::new();
    while let Some(credit) = shared.try_reserve_audio_resource() {
        reserved.push(credit);
    }
    assert_eq!(reserved.len(), RETIRED_AUDIO_RESOURCE_CAPACITY - 2);

    assert!(shared.publish_windowed_session_rt(Some(Arc::clone(&rt))));
    assert!(shared.publish_pending_windowed_session_rt_with(Some(Arc::clone(&rt)), || {},));
    assert!(shared.publish_windowed_session_rt(Some(Arc::clone(&rt))));
    assert!(shared.retired.retired_resources.is_empty());
    assert!(shared.retired.owner_retired_resources.is_empty());

    assert!(shared.publish_windowed_session_rt(None));
    assert!(shared.publish_pending_windowed_session_rt_with(None, || {}));

    assert_eq!(shared.retired.owner_retired_resources.len(), 2);
    shared.drain_retired_audio_resources();
    assert_eq!(shared.retired.owner_retired_resources.len(), 1);
    drop(rt);
    shared.drain_retired_audio_resources();
    assert!(shared.retired.owner_retired_resources.is_empty());
    assert!(weak.upgrade().is_none());
    drop(reserved);

    let mut available = Vec::new();
    while let Some(credit) = shared.try_reserve_audio_resource() {
        available.push(credit);
    }
    assert_eq!(available.len(), RETIRED_AUDIO_RESOURCE_CAPACITY - 2);
}

#[test]
fn output_snapshot_changes_are_complete_and_invalidate_only_on_change() {
    let shared = SharedState::new();
    assert!(shared.output.read().is_none());
    shared.clear_active_output_stream();
    assert_eq!(shared.events.event_flags.swap(0, Ordering::AcqRel), 0);

    let output = OutputInfo {
        device_name: "Accepted DAC".to_string(),
        sample_rate: 96_000,
        channels: 6,
        sample_format: "24 位整数".to_string(),
        bits_per_sample: 24,
        exclusive_mode: true,
    };
    shared.publish_output(Some(output.clone()));
    assert_eq!(*shared.output.read(), Some(output.clone()));
    assert_eq!(
        shared.events.event_flags.swap(0, Ordering::AcqRel),
        EVENT_OUTPUT_CHANGED
    );
    shared.publish_output(Some(output.clone()));
    assert_eq!(shared.events.event_flags.swap(0, Ordering::AcqRel), 0);

    shared.mark_active_output_stream_paused();
    shared.state.store(PlayerState::Paused);
    assert_eq!(*shared.output.read(), Some(output.clone()));
    shared.state.store(PlayerState::Stopped);
    assert_eq!(*shared.output.read(), Some(output));
    assert_eq!(shared.events.event_flags.swap(0, Ordering::AcqRel), 0);

    shared.clear_active_output_stream();
    assert!(shared.output.read().is_none());
    assert_eq!(
        shared.events.event_flags.swap(0, Ordering::AcqRel),
        EVENT_OUTPUT_CHANGED
    );
    shared.clear_active_output_stream();
    assert_eq!(shared.events.event_flags.swap(0, Ordering::AcqRel), 0);
}

#[test]
fn repeat_mode_parses_and_round_trips_atomic_value() {
    assert_eq!(RepeatMode::parse("off"), Some(RepeatMode::Off));
    assert_eq!(RepeatMode::parse("one"), Some(RepeatMode::One));
    assert_eq!(RepeatMode::parse("all"), Some(RepeatMode::All));
    assert_eq!(RepeatMode::parse("bogus"), None);
    assert_eq!(RepeatMode::from_u8(99), RepeatMode::Off);
    assert_eq!(RepeatMode::All.as_str(), "all");

    let shared = SharedState::new();
    shared.set_repeat_mode(RepeatMode::One);
    assert_eq!(shared.repeat_mode(), RepeatMode::One);
}

#[test]
fn shuffle_mode_parses_and_round_trips_atomic_value() {
    assert_eq!(ShuffleMode::parse("off"), Some(ShuffleMode::Off));
    assert_eq!(ShuffleMode::parse("on"), Some(ShuffleMode::On));
    assert_eq!(ShuffleMode::parse("heartbeat"), None);
    assert_eq!(ShuffleMode::parse("bogus"), None);
    assert_eq!(ShuffleMode::from_u8(99), ShuffleMode::Off);
    assert_eq!(ShuffleMode::from_u8(2), ShuffleMode::Off);
    assert_eq!(ShuffleMode::On.as_str(), "on");

    let shared = SharedState::new();
    shared.set_shuffle_mode(ShuffleMode::On);
    assert_eq!(shared.shuffle_mode(), ShuffleMode::On);
}

#[test]
fn load_phase_reset_clears_previous_timestamps() {
    advance_playback_clock_past_zero();
    let shared = SharedState::new();
    shared.mark_decode_started();
    shared.mark_output_prepare_started();
    shared.mark_streaming_first_chunk();
    shared.mark_stream_play_returned();
    shared.mark_audio_command_ensure_progress_received();
    shared.mark_audio_command_ensure_progress_completed();
    shared.mark_playback_recovery_requested();
    shared.reset_seek_phase_timestamps();
    shared.mark_seek_generation_applied(7);
    shared.mark_seek_decoder_open_started(7);
    shared.mark_seek_first_chunk(7);

    shared.reset_load_phase_timestamps();

    assert!(
        shared
            .diagnostics
            .load_request_started_ms
            .load(Ordering::Relaxed)
            > 0
    );
    assert_eq!(
        shared.diagnostics.decode_started_ms.load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .diagnostics
            .output_prepare_started_ms
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .diagnostics
            .streaming_first_chunk_ms
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .diagnostics
            .stream_play_returned_ms
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .realtime_metrics
            .output_callback_after_play_ms
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .realtime_metrics
            .first_position_advanced_ms
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .diagnostics
            .audio_command_ensure_progress_received_ms
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .diagnostics
            .audio_command_ensure_progress_completed_ms
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .diagnostics
            .playback_recovery_requested_ms
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .diagnostics
            .seek_phase_generation
            .load(Ordering::Acquire),
        0
    );
    assert_eq!(
        shared
            .diagnostics
            .seek_request_started_ms
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .diagnostics
            .seek_decoder_open_started_ms
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .diagnostics
            .seek_first_chunk_ms
            .load(Ordering::Relaxed),
        0
    );
}

#[test]
fn seek_load_phase_reset_preserves_seek_timestamps() {
    advance_playback_clock_past_zero();
    let shared = SharedState::new();
    shared.reset_seek_phase_timestamps();
    shared.mark_seek_generation_applied(11);
    shared.mark_seek_decoder_open_started(11);

    let seek_request_started = shared
        .diagnostics
        .seek_request_started_ms
        .load(Ordering::Relaxed);
    let seek_generation_applied = shared
        .diagnostics
        .seek_generation_applied_ms
        .load(Ordering::Relaxed);
    let seek_decoder_open_started = shared
        .diagnostics
        .seek_decoder_open_started_ms
        .load(Ordering::Relaxed);

    shared.mark_decode_started();
    shared.mark_streaming_first_chunk();
    shared.reset_load_phase_timestamps_for_seek();

    assert!(
        shared
            .diagnostics
            .load_request_started_ms
            .load(Ordering::Relaxed)
            > 0
    );
    assert_eq!(
        shared.diagnostics.decode_started_ms.load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .diagnostics
            .streaming_first_chunk_ms
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .diagnostics
            .seek_phase_generation
            .load(Ordering::Acquire),
        11
    );
    assert_eq!(
        shared
            .diagnostics
            .seek_request_started_ms
            .load(Ordering::Relaxed),
        seek_request_started
    );
    assert_eq!(
        shared
            .diagnostics
            .seek_generation_applied_ms
            .load(Ordering::Relaxed),
        seek_generation_applied
    );
    assert_eq!(
        shared
            .diagnostics
            .seek_decoder_open_started_ms
            .load(Ordering::Relaxed),
        seek_decoder_open_started
    );
}

#[test]
fn first_callback_phase_requires_stream_play_marker() {
    let shared = SharedState::new();
    shared.loading.load_generation.store(3, Ordering::Release);
    shared.mark_first_callback_after_play();
    assert_eq!(
        shared
            .realtime_metrics
            .first_callback_after_play_ms
            .load(Ordering::Relaxed),
        0
    );

    advance_playback_clock_past_zero();
    shared.mark_stream_play_returned();
    shared.mark_first_callback_after_play();
    assert!(
        shared
            .realtime_metrics
            .first_callback_after_play_ms
            .load(Ordering::Relaxed)
            > 0
    );
}

#[test]
fn output_callback_phase_records_callback_before_audio_gate() {
    let shared = SharedState::new();
    shared.loading.load_generation.store(5, Ordering::Release);
    shared.mark_output_callback_activity();
    assert_eq!(
        shared
            .realtime_metrics
            .output_callback_after_play_ms
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .realtime_metrics
            .output_callback_activity_count
            .load(Ordering::Relaxed),
        1
    );

    advance_playback_clock_past_zero();
    shared.mark_stream_play_returned();
    shared.mark_output_callback_activity();
    assert!(
        shared
            .realtime_metrics
            .output_callback_after_play_ms
            .load(Ordering::Relaxed)
            > 0
    );
    assert!(shared.output_callback_observed_after_current_play());

    shared.mark_stream_play_returned();
    assert_eq!(
        shared
            .realtime_metrics
            .output_callback_after_play_ms
            .load(Ordering::Relaxed),
        0
    );
    assert!(!shared.output_callback_observed_after_current_play());
}

#[test]
fn playback_progress_generation_survives_later_play_marker_reset() {
    advance_playback_clock_past_zero();
    let shared = SharedState::new();
    shared.loading.load_generation.store(7, Ordering::Release);
    shared.mark_stream_play_returned();
    shared.mark_first_position_advanced_after_play();

    assert_eq!(
        shared
            .realtime_metrics
            .playback_progress_generation
            .load(Ordering::Acquire),
        7
    );
    assert!(
        shared
            .realtime_metrics
            .first_position_advanced_ms
            .load(Ordering::Relaxed)
            > 0
    );

    shared.mark_stream_play_returned();

    assert_eq!(
        shared
            .realtime_metrics
            .first_position_advanced_ms
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        shared
            .realtime_metrics
            .playback_progress_generation
            .load(Ordering::Acquire),
        7
    );
}

#[test]
fn seek_phase_records_first_position_after_initial_play_marker_exists() {
    advance_playback_clock_past_zero();
    let shared = SharedState::new();
    shared.loading.load_generation.store(7, Ordering::Release);
    shared.mark_stream_play_returned();
    shared.mark_first_position_advanced_after_play();
    assert!(
        shared
            .realtime_metrics
            .first_position_advanced_ms
            .load(Ordering::Relaxed)
            > 0
    );

    shared.reset_seek_phase_timestamps();
    shared.mark_seek_generation_applied(7);
    shared.mark_first_position_advanced_after_play();

    assert!(
        shared
            .diagnostics
            .seek_first_position_advanced_ms
            .load(Ordering::Relaxed)
            > 0
    );
}

#[test]
fn seek_phase_current_time_interpolates_within_render_span() {
    let shared = SharedState::new();
    shared.sample_rate.store(1_000, Ordering::Relaxed);
    // Park position_frames at the span start so an interpolated read is
    // distinguishable from the authoritative fallback (0.100).
    shared
        .playback_clock
        .callback
        .position_frames
        .store(100, Ordering::Relaxed);
    shared.state.store(PlayerState::Playing);
    shared.loading.load_generation.store(9, Ordering::Release);
    shared.mark_seek_generation_applied(9);
    shared.mark_render_clock_span(100, 110);
    std::thread::sleep(std::time::Duration::from_millis(3));

    let current = shared.current_time_secs();
    assert!(
        current > 0.100,
        "interpolation must advance past the authoritative position (0.100), got {current}"
    );
    assert!(
        (0.100..=0.110).contains(&current),
        "seek display clock should advance within the rendered span, got {current}"
    );
}

#[test]
fn render_clock_display_time_is_monotonic_non_decreasing() {
    let shared = SharedState::new();
    let sample_rate = 1_000u64;
    let start_frame = 100u64;
    let end_frame = 200u64;
    shared.sample_rate.store(sample_rate, Ordering::Relaxed);
    // Park position_frames at the span start so the display value is driven
    // by interpolation, not by the authoritative position fallback.
    shared
        .playback_clock
        .callback
        .position_frames
        .store(start_frame, Ordering::Relaxed);
    shared.state.store(PlayerState::Playing);
    shared.loading.load_generation.store(9, Ordering::Release);
    shared.mark_seek_generation_applied(9);
    shared.mark_render_clock_span(start_frame, end_frame);
    let lower = start_frame as f64 / sample_rate as f64;
    let upper = end_frame as f64 / sample_rate as f64;

    let mut previous = shared.current_time_secs();
    assert!(
        (lower..=upper).contains(&previous),
        "first display time {previous} should fall within [{lower}, {upper}]"
    );

    let mut advanced_strictly_between = false;
    for _ in 0..50 {
        // Spin/sleep so the monotonic clock advances between reads.
        std::thread::sleep(std::time::Duration::from_micros(200));
        let current = shared.current_time_secs();
        assert!(
            current >= previous,
            "display time must be non-decreasing: {current} < {previous}"
        );
        assert!(
            (lower..=upper).contains(&current),
            "display time {current} should stay within [{lower}, {upper}]"
        );
        if current > lower && current < upper {
            advanced_strictly_between = true;
        }
        previous = current;
    }
    assert!(
        advanced_strictly_between,
        "interpolation branch must produce a value strictly inside ({lower}, {upper}); \
             otherwise the test does not exercise the render clock"
    );
}

#[test]
fn non_seek_current_time_uses_authoritative_position_frames() {
    let shared = SharedState::new();
    shared.sample_rate.store(1_000, Ordering::Relaxed);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(110, Ordering::Relaxed);
    shared.state.store(PlayerState::Playing);
    shared.loading.load_generation.store(9, Ordering::Release);
    shared.mark_render_clock_span(100, 110);

    std::thread::sleep(std::time::Duration::from_millis(3));

    assert_eq!(shared.current_time_secs(), 0.110);
}

#[test]
fn render_clock_accepts_zero_as_a_valid_monotonic_anchor() {
    let shared = SharedState::new();
    shared.sample_rate.store(1_000, Ordering::Relaxed);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(100, Ordering::Relaxed);
    shared.state.store(PlayerState::Playing);
    shared.loading.load_generation.store(9, Ordering::Release);
    shared.mark_seek_generation_applied(9);
    shared.publish_render_clock(100, 110, 0, true);

    assert_eq!(shared.render_clock_snapshot(), Some((100, 110, 0, 1.0)));
    assert!((0.100..=0.110).contains(&shared.current_time_secs()));
}

#[test]
fn render_clock_reset_has_explicit_invalid_state() {
    let shared = SharedState::new();
    shared.publish_render_clock(100, 110, 0, true);
    assert!(shared.render_clock_snapshot().is_some());

    shared.reset_render_clock(105);

    assert_eq!(shared.render_clock_snapshot(), None);
    assert_eq!(
        shared
            .playback_clock
            .render
            .render_clock_start_frame
            .load(Ordering::Relaxed),
        105
    );
    assert_eq!(
        shared
            .playback_clock
            .render
            .render_clock_end_frame
            .load(Ordering::Relaxed),
        105
    );
}

#[test]
fn playback_clock_write_domains_are_cache_line_isolated() {
    assert_eq!(std::mem::align_of::<RequestedClock>(), 64);
    assert_eq!(std::mem::align_of::<CallbackClock>(), 64);
    assert_eq!(std::mem::align_of::<RenderClock>(), 64);

    let clock = PlaybackClock::new();
    let base = &clock as *const PlaybackClock as usize;
    let requested = &clock.requested as *const RequestedClock as usize - base;
    let callback = &clock.callback as *const CallbackClock as usize - base;
    let render = &clock.render as *const RenderClock as usize - base;

    assert_eq!(requested % 64, 0);
    assert_eq!(callback % 64, 0);
    assert_eq!(render % 64, 0);
    assert!(callback >= requested + 64);
    assert!(render >= callback + 64);
}

#[test]
fn seek_request_changes_position_only_when_the_callback_consumes_it() {
    let clock = PlaybackClock::new();
    clock.callback.position_frames.store(17, Ordering::Relaxed);

    let serial = clock.request_seek_serial(900);

    assert_eq!(clock.callback.position_frames.load(Ordering::Relaxed), 17);
    let (consumed_serial, consumed) = clock.consume_pending_seek();
    assert!(consumed);
    assert_eq!(consumed_serial, serial);
    assert_eq!(clock.callback.position_frames.load(Ordering::Relaxed), 900);
}

#[test]
fn concurrent_seek_writers_keep_the_published_target_with_its_serial() {
    const WRITERS: usize = 6;
    const REQUESTS_PER_WRITER: u64 = 256;

    let clock = Arc::new(PlaybackClock::new());
    let start = Arc::new(std::sync::Barrier::new(WRITERS));
    let writers = (0..WRITERS)
        .map(|writer_id| {
            let clock = Arc::clone(&clock);
            let start = Arc::clone(&start);
            std::thread::spawn(move || {
                start.wait();
                (0..REQUESTS_PER_WRITER)
                    .map(|request_id| {
                        let target = (writer_id as u64) * REQUESTS_PER_WRITER + request_id + 1;
                        (clock.request_seek_serial(target), target)
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect::<Vec<_>>();

    let mut latest_request = (0, 0);
    for writer in writers {
        for request in writer.join().expect("seek writer should complete") {
            if request.0 > latest_request.0 {
                latest_request = request;
            }
        }
    }

    let (request_generation, target, serial, _) = clock
        .seek_request_snapshot()
        .expect("completed seek publication should be stable");
    assert_eq!(request_generation, (WRITERS as u64) * REQUESTS_PER_WRITER);
    assert_eq!(serial, latest_request.0);
    assert_eq!(target, latest_request.1);
}

#[test]
fn callback_position_repair_uses_the_latest_stable_seek_request() {
    let clock = PlaybackClock::new();
    clock
        .callback
        .position_frames
        .store(1_000, Ordering::Relaxed);
    let observed_serial = clock.requested.seek_slot_serial.load(Ordering::Acquire);

    let published = clock.publish_callback_position_after_precheck(1_512, observed_serial, || {
        clock.request_seek_serial(44_100);
    });

    assert!(!published);
    assert_eq!(
        clock.callback.position_frames.load(Ordering::Relaxed),
        44_100
    );
    assert!(clock.consume_pending_seek().1);
}

#[test]
fn gapless_epoch_keeps_a_later_control_seek_pending() {
    let shared = SharedState::new();
    let boundary = shared.begin_gapless_track(|| shared.request_seek_to_frame(123));

    assert_eq!(shared.position_frames(), 123);
    let (user_seek, consumed) = shared.playback_clock.consume_pending_seek();
    assert!(consumed);
    assert!(user_seek > boundary);
    assert_eq!(shared.position_frames(), 123);
}

#[test]
fn active_output_stream_key_tracks_runtime_format_and_mode() {
    let shared = SharedState::new();
    shared.sample_rate.store(44_100, Ordering::Relaxed);
    shared.channels.store(2, Ordering::Relaxed);
    shared.device_id.store(3, Ordering::Relaxed);
    shared.exclusive_mode.store(false, Ordering::Relaxed);
    shared
        .prefer_default_output_config
        .store(false, Ordering::Relaxed);

    shared.mark_active_output_stream(44_100, 44_100, 2, 2);
    assert!(shared.active_output_stream_matches_current());

    shared.sample_rate.store(48_000, Ordering::Relaxed);
    assert!(!shared.active_output_stream_matches_current());

    shared.sample_rate.store(44_100, Ordering::Relaxed);
    shared
        .prefer_default_output_config
        .store(true, Ordering::Relaxed);
    assert!(!shared.active_output_stream_matches_current());

    shared
        .prefer_default_output_config
        .store(false, Ordering::Relaxed);
    shared.exclusive_mode.store(true, Ordering::Relaxed);
    assert!(!shared.active_output_stream_matches_current());

    shared.clear_active_output_stream();
    assert_eq!(
        shared
            .output_runtime
            .active_stream_source_sample_rate
            .load(Ordering::Acquire),
        0
    );
}

#[test]
fn active_output_stream_matches_source_identity_after_channel_fallback() {
    let shared = SharedState::new();
    shared.sample_rate.store(48_000, Ordering::Relaxed);
    shared.channels.store(6, Ordering::Relaxed);
    shared.mark_active_output_stream(48_000, 48_000, 6, 2);

    assert!(shared.active_output_stream_matches_current());
    assert_eq!(
        shared
            .output_runtime
            .active_stream_source_channels
            .load(Ordering::Relaxed),
        6
    );
    assert_eq!(
        shared
            .output_runtime
            .active_stream_channels
            .load(Ordering::Relaxed),
        2
    );

    shared.channels.store(8, Ordering::Relaxed);
    assert!(!shared.active_output_stream_matches_current());
}

#[test]
fn accepted_shared_fallback_matches_its_request_without_hiding_actual_mode() {
    use super::super::settings_runtime::OutputSettingsRequest;
    let shared = SharedState::new();
    shared.sample_rate.store(44_100, Ordering::Relaxed);
    shared.channels.store(1, Ordering::Relaxed);
    shared.device_id.store(3, Ordering::Relaxed);
    shared.exclusive_mode.store(true, Ordering::Relaxed);
    shared.mark_active_output_stream_with_settings(
        44_100,
        48_000,
        1,
        2,
        OutputSettingsRequest::default(),
    );
    assert!(!shared.active_output_stream_matches_current());
    shared.accept_active_output_request(OutputSettingsRequest {
        revision: 4,
        device_id: Some(3),
        exclusive_mode: true,
    });
    assert!(shared.active_output_stream_matches_current());
    assert!(!shared
        .output_runtime
        .active_stream_exclusive_mode
        .load(Ordering::Acquire));
    assert_eq!(
        shared
            .output_runtime
            .active_stream_device_id
            .load(Ordering::Acquire),
        -1
    );
    shared.device_id.store(4, Ordering::Relaxed);
    assert!(!shared.active_output_stream_matches_current());
    shared.device_id.store(3, Ordering::Relaxed);
    shared.exclusive_mode.store(false, Ordering::Relaxed);
    assert!(!shared.active_output_stream_matches_current());
    shared.exclusive_mode.store(true, Ordering::Relaxed);
    shared.channels.store(2, Ordering::Relaxed);
    assert!(!shared.active_output_stream_matches_current());
    shared.clear_active_output_stream();
    assert!(!shared.active_output_stream_matches_current());
}
