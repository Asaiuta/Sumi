use super::AppState;
use crate::player::PlayerState;
use serde::Serialize;
use std::sync::atomic::Ordering;

#[derive(Debug, Serialize)]
pub struct PlaybackDiagnostics {
    pub is_playing: bool,
    pub is_paused: bool,
    pub is_loading: bool,
    pub load_progress: u64,
    pub has_load_error: bool,
    pub load_error_count: u64,
    pub underrun_count: u64,
    pub underrun_silence_frames: u64,
    pub dsp_stage_error_count: u64,
    pub streaming_output_shortfall_count: u64,
    pub streaming_output_shortfall_frames: u64,
    pub duration_secs: f64,
    pub current_time_secs: f64,
    pub sample_rate: u64,
    pub channels: u64,
    pub total_frames: u64,
    pub position_frames: u64,
    pub streaming_active: bool,
    pub streaming_decode_finished: bool,
    pub windowed_streaming: Option<WindowedStreamingDiagnostics>,
    pub active_stream_source_sample_rate: u64,
    pub active_stream_output_sample_rate: u64,
    pub active_stream_source_channels: u64,
    pub active_stream_channels: u64,
    pub active_stream_device_id: i64,
    pub active_stream_exclusive_mode: bool,
    pub active_stream_prefer_default_output_config: bool,
    pub active_stream_running: bool,
    pub active_stream_matches_current: bool,
    pub parked_output_stream_count: u64,
    pub parked_output_stream_release_count: u64,
    /// Cumulative device-format negotiation cache lookups: a hit means this load
    /// skipped the `supported_output_configs()` enumeration.
    pub output_negotiation_cache_hit_count: u64,
    pub output_negotiation_cache_miss_count: u64,
    /// Manual next-track preload accounting. `ready` means a preload was
    /// genuinely promotable within the budget; `unavailable` means the caller
    /// gave up immediately and loaded cold. A fast manual next is only credible
    /// when one of these moved, and `activated` says the v2 swap actually ran.
    pub manual_next_ready_count: u64,
    pub manual_next_unavailable_count: u64,
    pub manual_next_promote_requested_count: u64,
    pub manual_next_promote_activated_count: u64,
    pub manual_next_promote_abandoned_count: u64,
    pub manual_next_promote_seen_count: u64,
    pub manual_next_promote_waiting_count: u64,
    pub streaming_pending_ready: bool,
    pub streaming_promote_requested: bool,
    pub playback_recovery_count: u64,
    pub audio_command_received_count: u64,
    pub audio_command_completed_count: u64,
    pub audio_command_last_received_code: u64,
    pub audio_command_last_completed_code: u64,
    pub stream_play_generation: u64,
    pub playback_progress_generation: u64,
    pub output_callback_activity_count: u64,
    pub output_callback_silenced_inactive_count: u64,
    pub output_callback_silenced_loading_count: u64,
    pub output_callback_silenced_stream_mismatch_count: u64,
}

#[derive(Debug, Serialize)]
pub struct WindowedStreamingDiagnostics {
    pub generation: u64,
    pub epoch: u64,
    pub active: bool,
    pub decode_state: String,
    pub origin_frame: u64,
    pub retained_start_frame: u64,
    pub produced_end_frame: u64,
    pub render_cursor_frame: u64,
    pub resident_frames: u64,
    pub ahead_frames: u64,
    pub retained_frames: u64,
    pub channels: usize,
    pub slot_frames: usize,
    pub slot_count: usize,
    pub capacity_frames: usize,
    pub payload_bytes: usize,
    pub latest_seek_serial: Option<u64>,
    pub latest_seek_target_frame: Option<u64>,
    pub latest_seek_kind: Option<String>,
    pub applied_seek_serial: Option<u64>,
    pub applied_seek_result: Option<String>,
    pub applied_seek_audible_frame: Option<u64>,
    pub seek_requests: u64,
    pub seek_applied: u64,
    pub seek_misses: u64,
    pub seek_superseded: u64,
    pub seek_latency_buckets_ms: [u64; 5],
    pub source_seek_requests: u64,
    pub source_seek_applied: u64,
    pub workers_spawned: u64,
    pub workers_live: u64,
    pub workers_cancelled: u64,
    pub workers_failed: u64,
}
pub(super) fn build_playback_diagnostics(data: &AppState) -> PlaybackDiagnostics {
    let shared_state = &data.player_shared;
    let state = shared_state.state.load();
    let has_load_error = shared_state.loading.load_error.read().is_some();
    let windowed_streaming = shared_state
        .streaming
        .windowed_session_rt
        .load_full()
        .and_then(|rt| {
            let identity = rt.identity();
            let producer = rt.producer();
            let window = rt.window_snapshot()?;
            let geometry = window.geometry();
            let render_cursor = rt.render_cursor();
            let request = rt.seek_request();
            let applied = rt.applied_seek();
            let telemetry = rt.seek_telemetry();
            Some(WindowedStreamingDiagnostics {
                generation: identity.generation,
                epoch: identity.epoch,
                active: identity.active,
                decode_state: format!("{:?}", producer.decode_state),
                origin_frame: window.origin_frame(),
                retained_start_frame: producer.retained_start_frame,
                produced_end_frame: producer.produced_end_frame,
                render_cursor_frame: render_cursor,
                resident_frames: producer
                    .produced_end_frame
                    .saturating_sub(producer.retained_start_frame),
                ahead_frames: producer.produced_end_frame.saturating_sub(render_cursor),
                retained_frames: render_cursor.saturating_sub(producer.retained_start_frame),
                channels: geometry.channels(),
                slot_frames: geometry.slot_frames(),
                slot_count: geometry.slot_count(),
                capacity_frames: geometry.capacity_frames(),
                payload_bytes: geometry.payload_bytes(),
                latest_seek_serial: request.map(|value| value.serial),
                latest_seek_target_frame: request.map(|value| value.target_frame),
                latest_seek_kind: request.map(|value| format!("{:?}", value.kind)),
                applied_seek_serial: applied.map(|value| value.serial),
                applied_seek_result: applied.map(|value| format!("{:?}", value.result)),
                applied_seek_audible_frame: applied.map(|value| value.audible_frame),
                seek_requests: telemetry.requests,
                seek_applied: telemetry.applied,
                seek_misses: telemetry.misses,
                seek_superseded: telemetry.superseded,
                seek_latency_buckets_ms: telemetry.latency_buckets,
                source_seek_requests: telemetry.source_seek_requests,
                source_seek_applied: telemetry.source_seek_applied,
                workers_spawned: telemetry.workers_spawned,
                workers_live: telemetry.workers_live,
                workers_cancelled: telemetry.workers_cancelled,
                workers_failed: telemetry.workers_failed,
            })
        });

    PlaybackDiagnostics {
        is_playing: state == PlayerState::Playing,
        is_paused: state == PlayerState::Paused,
        is_loading: shared_state.loading.is_loading.load(Ordering::Relaxed),
        load_progress: shared_state.loading.load_progress.load(Ordering::Relaxed),
        has_load_error,
        load_error_count: shared_state
            .diagnostics
            .load_error_count
            .load(Ordering::Relaxed),
        underrun_count: shared_state
            .realtime_metrics
            .audio_underrun_count
            .load(Ordering::Relaxed),
        underrun_silence_frames: shared_state
            .realtime_metrics
            .audio_underrun_silence_frames
            .load(Ordering::Relaxed),
        dsp_stage_error_count: shared_state
            .realtime_metrics
            .dsp_stage_error_count
            .load(Ordering::Relaxed),
        streaming_output_shortfall_count: shared_state
            .realtime_metrics
            .streaming_output_shortfall_count
            .load(Ordering::Relaxed),
        streaming_output_shortfall_frames: shared_state
            .realtime_metrics
            .streaming_output_shortfall_frames
            .load(Ordering::Relaxed),
        duration_secs: shared_state.duration_secs(),
        current_time_secs: shared_state.current_time_secs(),
        sample_rate: shared_state.sample_rate.load(Ordering::Relaxed),
        channels: shared_state.channels.load(Ordering::Relaxed),
        total_frames: shared_state.total_frames.load(Ordering::Relaxed),
        position_frames: shared_state
            .playback_clock
            .callback
            .position_frames
            .load(Ordering::Relaxed),
        streaming_active: shared_state
            .streaming
            .streaming_active
            .load(Ordering::Relaxed),
        streaming_decode_finished: shared_state
            .streaming
            .streaming_decode_finished
            .load(Ordering::Relaxed),
        windowed_streaming,
        active_stream_source_sample_rate: shared_state
            .output_runtime
            .active_stream_source_sample_rate
            .load(Ordering::Relaxed),
        active_stream_output_sample_rate: shared_state
            .output_runtime
            .active_stream_output_sample_rate
            .load(Ordering::Relaxed),
        active_stream_source_channels: shared_state
            .output_runtime
            .active_stream_source_channels
            .load(Ordering::Relaxed),
        active_stream_channels: shared_state
            .output_runtime
            .active_stream_channels
            .load(Ordering::Relaxed),
        active_stream_device_id: shared_state
            .output_runtime
            .active_stream_device_id
            .load(Ordering::Relaxed),
        active_stream_exclusive_mode: shared_state
            .output_runtime
            .active_stream_exclusive_mode
            .load(Ordering::Relaxed),
        active_stream_prefer_default_output_config: shared_state
            .output_runtime
            .active_stream_prefer_default_output_config
            .load(Ordering::Relaxed),
        active_stream_running: shared_state
            .output_runtime
            .active_stream_running
            .load(Ordering::Relaxed),
        active_stream_matches_current: shared_state.active_output_stream_matches_current(),
        parked_output_stream_count: shared_state
            .output_runtime
            .parked_output_stream_count
            .load(Ordering::Relaxed),
        parked_output_stream_release_count: shared_state
            .output_runtime
            .parked_output_stream_release_count
            .load(Ordering::Relaxed),
        output_negotiation_cache_hit_count: shared_state
            .diagnostics
            .output_negotiation_cache_hit_count
            .load(Ordering::Relaxed),
        output_negotiation_cache_miss_count: shared_state
            .diagnostics
            .output_negotiation_cache_miss_count
            .load(Ordering::Relaxed),
        manual_next_ready_count: shared_state
            .diagnostics
            .manual_next_ready_count
            .load(Ordering::Relaxed),
        manual_next_unavailable_count: shared_state
            .diagnostics
            .manual_next_unavailable_count
            .load(Ordering::Relaxed),
        manual_next_promote_requested_count: shared_state
            .diagnostics
            .manual_next_promote_requested_count
            .load(Ordering::Relaxed),
        manual_next_promote_activated_count: shared_state
            .realtime_metrics
            .manual_next_promote_activated_count
            .load(Ordering::Relaxed),
        manual_next_promote_abandoned_count: shared_state
            .realtime_metrics
            .manual_next_promote_abandoned_count
            .load(Ordering::Relaxed),
        manual_next_promote_seen_count: shared_state
            .realtime_metrics
            .manual_next_promote_seen_count
            .load(Ordering::Relaxed),
        manual_next_promote_waiting_count: shared_state
            .realtime_metrics
            .manual_next_promote_waiting_count
            .load(Ordering::Relaxed),
        streaming_pending_ready: shared_state
            .preload
            .streaming_pending_ready
            .load(Ordering::Relaxed),
        streaming_promote_requested: shared_state
            .preload
            .streaming_promote_requested
            .load(Ordering::Relaxed),
        playback_recovery_count: shared_state
            .diagnostics
            .playback_recovery_count
            .load(Ordering::Relaxed),
        audio_command_received_count: shared_state
            .diagnostics
            .audio_command_received_count
            .load(Ordering::Relaxed),
        audio_command_completed_count: shared_state
            .diagnostics
            .audio_command_completed_count
            .load(Ordering::Relaxed),
        audio_command_last_received_code: shared_state
            .diagnostics
            .audio_command_last_received_code
            .load(Ordering::Relaxed),
        audio_command_last_completed_code: shared_state
            .diagnostics
            .audio_command_last_completed_code
            .load(Ordering::Relaxed),
        stream_play_generation: shared_state
            .diagnostics
            .stream_play_generation
            .load(Ordering::Relaxed),
        playback_progress_generation: shared_state
            .realtime_metrics
            .playback_progress_generation
            .load(Ordering::Relaxed),
        output_callback_activity_count: shared_state
            .realtime_metrics
            .output_callback_activity_count
            .load(Ordering::Relaxed),
        output_callback_silenced_inactive_count: shared_state
            .realtime_metrics
            .output_callback_silenced_inactive_count
            .load(Ordering::Relaxed),
        output_callback_silenced_loading_count: shared_state
            .realtime_metrics
            .output_callback_silenced_loading_count
            .load(Ordering::Relaxed),
        output_callback_silenced_stream_mismatch_count: shared_state
            .realtime_metrics
            .output_callback_silenced_stream_mismatch_count
            .load(Ordering::Relaxed),
    }
}
