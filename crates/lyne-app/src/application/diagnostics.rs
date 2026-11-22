//! Runtime diagnostics shared by embedded and optional HTTP clients.
use super::{jobs::Ticket, state::AppState, AppError, AppServices};
use crate::player::PlayerState;
use serde::Serialize;
use std::sync::{atomic::Ordering, Arc};

#[cfg(test)]
use crate::application::state_view::record_webdav_probe;
#[cfg(test)]
use std::time::Duration;

/// WebSocket cadence contract. The server's socket loop implements these and
/// the diagnostics payload reports them, so both must read one definition.
pub const WS_TICK_INTERVAL_MS: u64 = 50;
pub const WS_IDLE_AFTER_TICKS: u32 = 40;
pub const WS_IDLE_SLEEP_MS: u64 = 200;
pub const WS_POSITION_EVERY_TICKS: u32 = 20;

#[derive(Clone)]
pub struct DiagnosticsService(AppServices);

impl DiagnosticsService {
    pub fn clear_cache(
        &self,
        category: super::cache_usage::ClearCache,
    ) -> Result<Ticket<super::cache_usage::CacheUsage>, AppError> {
        let state = self.0.state()?;
        let jobs = Arc::clone(&state.db_jobs);
        jobs.spawn_blocking(move |cancel| {
            cancel.check()?;
            let _pause = state.online.ncm_audio_cache.pause_downloads()?;
            let shared = state.player.lock().shared_state();
            let _cache_write = shared.cache_writes.write();
            super::cache_usage::CacheUsage::scan(
                state.runtime_paths.cache_dir.clone(),
                &cancel,
                Some(category),
                Some(&shared),
            )
        })
    }

    pub fn cache_usage(&self) -> Result<Ticket<super::cache_usage::CacheUsage>, AppError> {
        let state = self.0.state()?;
        let root = state.runtime_paths.cache_dir.clone();
        state
            .db_jobs
            .spawn_blocking(move |cancel| super::cache_usage::CacheUsage::read(root, &cancel))
    }

    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn snapshot(&self) -> Result<Ticket<RuntimeDiagnosticsSnapshot>, AppError> {
        let state = self.0.state()?;
        let jobs = Arc::clone(&state.db_jobs);
        jobs.spawn_blocking(move |cancel| {
            cancel.check()?;
            Ok(build_runtime_diagnostics(&state))
        })
    }
}

#[derive(Debug, Serialize)]
pub struct RuntimeDiagnosticsSnapshot {
    pub process: ProcessDiagnostics,
    pub analysis: AnalysisDiagnostics,
    pub webdav: WebDavDiagnostics,
    pub storage: StorageDiagnostics,
    pub decode: DecodeDiagnostics,
    pub playback_phases: PlaybackPhaseDiagnostics,
    pub playback: PlaybackDiagnostics,
    pub websocket: WebSocketDiagnostics,
    pub policies: DiagnosticsPolicies,
}

#[derive(Debug, Serialize)]
pub struct ProcessDiagnostics {
    pub memory: crate::diagnostics::ProcessMemorySnapshot,
    pub cpu: crate::diagnostics::ProcessCpuSnapshot,
    pub process_tree: crate::diagnostics::ProcessTreeSnapshot,
    pub startup_ready_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct AnalysisDiagnostics {
    pub concurrency_limit: usize,
    pub available_permits: usize,
    pub in_use_permits: usize,
    pub task_timeout_secs: u64,
    pub library_scan_concurrency_limit: usize,
    pub library_scan_available_permits: usize,
    pub library_scan_in_use_permits: usize,
    pub library_scan_max_workers: usize,
    pub library_scan_cover_max_bytes: u64,
    pub scan_task_records: usize,
    pub scan_task_record_limit: usize,
    pub scan_task_ttl_secs: u64,
}

#[derive(Debug, Serialize)]
pub struct WebDavDiagnostics {
    pub configured: bool,
    pub request_count: u64,
    pub error_count: u64,
    pub last_latency_ms: Option<u64>,
    pub max_latency_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct StorageDiagnostics {
    pub cache_dir: crate::diagnostics::FileFootprint,
    pub cache_max_bytes: u64,
    pub app_database: crate::diagnostics::FileFootprint,
    pub loudness_database: crate::diagnostics::FileFootprint,
    pub library_track_count: Option<u64>,
    pub library_total_size_bytes: Option<u64>,
    pub library_stats_error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct DecodeDiagnostics {
    pub memory_budget: crate::diagnostics::DecodeMemoryBudget,
    pub memory_ledger: DecodedMemoryLedgerDiagnostics,
    pub last_duration_ms: Option<u64>,
    pub last_input_frames: Option<u64>,
    pub last_output_samples: Option<u64>,
    pub last_chunk_count: Option<u64>,
    pub last_throughput_frames_per_sec: Option<u64>,
    pub budget_rejection_count: u64,
}

#[derive(Debug, Serialize)]
pub struct DecodedMemoryLedgerDiagnostics {
    pub limit_bytes: usize,
    pub reserved_bytes: usize,
    pub peak_reserved_bytes: usize,
    pub rejection_count: u64,
    pub reserved_by_owner: Vec<DecodedMemoryOwnerDiagnostics>,
}

#[derive(Debug, Serialize)]
pub struct DecodedMemoryOwnerDiagnostics {
    pub owner: &'static str,
    pub reserved_bytes: usize,
}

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
    pub audio_buffer_output_shortfall_count: u64,
    pub audio_buffer_output_shortfall_frames: u64,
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
    pub streaming_v2: Option<StreamingV2Diagnostics>,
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
    /// Decode-path fallbacks. Both zero across real playback is the evidence
    /// that the legacy whole-track decode is unreachable and safe to delete;
    /// `scheme_fallback` specifically names an input the window engine cannot
    /// open, which is a product gap rather than dead code.
    pub legacy_decode_disabled_count: u64,
    pub legacy_decode_scheme_fallback_count: u64,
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
pub struct StreamingV2Diagnostics {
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

#[derive(Debug, Serialize)]
pub struct PlaybackPhaseDiagnostics {
    pub timestamps_ms: PlaybackPhaseTimestamps,
    pub durations_ms: PlaybackPhaseDurations,
}

#[derive(Debug, Serialize)]
pub struct PlaybackPhaseTimestamps {
    pub load_request_started: Option<u64>,
    pub load_request_returned: Option<u64>,
    pub seek_request_started: Option<u64>,
    pub seek_request_returned: Option<u64>,
    pub seek_generation_applied: Option<u64>,
    pub seek_decoder_open_started: Option<u64>,
    pub seek_decoder_open_finished: Option<u64>,
    pub seek_decoder_seek_started: Option<u64>,
    pub seek_decoder_seek_finished: Option<u64>,
    pub seek_first_chunk: Option<u64>,
    pub seek_ready_sent: Option<u64>,
    pub seek_ready: Option<u64>,
    pub seek_first_position_advanced: Option<u64>,
    pub decode_started: Option<u64>,
    pub decode_finished: Option<u64>,
    pub loudness_started: Option<u64>,
    pub loudness_finished: Option<u64>,
    pub background_loudness_started: Option<u64>,
    pub background_loudness_finished: Option<u64>,
    pub background_loudness_applied: Option<u64>,
    pub load_complete_applied: Option<u64>,
    pub output_prepare_started: Option<u64>,
    pub output_prepare_finished: Option<u64>,
    pub stream_build_started: Option<u64>,
    pub stream_build_finished: Option<u64>,
    pub stream_play_returned: Option<u64>,
    pub output_callback_after_play: Option<u64>,
    pub streaming_ready_play_requested: Option<u64>,
    pub streaming_ready_play_completed: Option<u64>,
    pub streaming_ready_play_start_playback: Option<u64>,
    pub streaming_ready_play_skipped: Option<u64>,
    pub first_callback_after_play: Option<u64>,
    pub first_position_advanced: Option<u64>,
    pub streaming_first_chunk: Option<u64>,
    pub streaming_ready_sent: Option<u64>,
    pub streaming_ready: Option<u64>,
    pub streaming_finished: Option<u64>,
    pub audio_command_stop_received: Option<u64>,
    pub audio_command_stop_completed: Option<u64>,
    pub audio_command_stop_for_load_received: Option<u64>,
    pub audio_command_stop_for_load_completed: Option<u64>,
    pub audio_command_streaming_ready_received: Option<u64>,
    pub audio_command_streaming_ready_completed: Option<u64>,
    pub audio_command_ensure_progress_received: Option<u64>,
    pub audio_command_ensure_progress_completed: Option<u64>,
    pub playback_recovery_requested: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct PlaybackPhaseDurations {
    pub load_request_ms: Option<u64>,
    pub seek_request_ms: Option<u64>,
    pub seek_request_returned_to_generation_applied_ms: Option<u64>,
    pub seek_generation_applied_to_decoder_open_start_ms: Option<u64>,
    pub seek_decoder_open_ms: Option<u64>,
    pub seek_decoder_open_finished_to_decoder_seek_start_ms: Option<u64>,
    pub seek_decoder_seek_ms: Option<u64>,
    pub seek_decoder_seek_finished_to_first_chunk_ms: Option<u64>,
    pub seek_first_chunk_to_ready_sent_ms: Option<u64>,
    pub seek_ready_sent_to_ready_ms: Option<u64>,
    pub seek_ready_to_first_position_advanced_ms: Option<u64>,
    pub seek_request_started_to_first_position_advanced_ms: Option<u64>,
    pub seek_request_returned_to_first_position_advanced_ms: Option<u64>,
    pub seek_generation_applied_to_first_position_advanced_ms: Option<u64>,
    pub seek_request_returned_to_streaming_ready_ms: Option<u64>,
    pub request_returned_to_decode_start_ms: Option<u64>,
    pub decode_ms: Option<u64>,
    pub decode_finished_to_loudness_start_ms: Option<u64>,
    pub loudness_ms: Option<u64>,
    pub background_loudness_ms: Option<u64>,
    pub background_loudness_finish_to_apply_ms: Option<u64>,
    pub loudness_finished_to_load_complete_applied_ms: Option<u64>,
    pub load_complete_applied_to_output_prepare_start_ms: Option<u64>,
    pub output_prepare_ms: Option<u64>,
    pub output_prepare_finished_to_stream_build_start_ms: Option<u64>,
    pub load_complete_applied_to_stream_build_start_ms: Option<u64>,
    pub stream_build_ms: Option<u64>,
    pub stream_play_to_output_callback_ms: Option<u64>,
    pub stream_play_to_first_callback_ms: Option<u64>,
    pub stream_play_to_first_position_advanced_ms: Option<u64>,
    pub request_started_to_first_position_advanced_ms: Option<u64>,
    pub request_returned_to_first_position_advanced_ms: Option<u64>,
    pub decode_finished_to_first_position_advanced_ms: Option<u64>,
    pub request_returned_to_streaming_ready_ms: Option<u64>,
    pub streaming_ready_to_first_position_advanced_ms: Option<u64>,
    pub streaming_ready_to_decode_finished_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct WebSocketDiagnostics {
    pub tick_interval_ms: u64,
    pub idle_after_ticks: u32,
    pub idle_sleep_ms: u64,
    pub position_event_every_ticks: u32,
    pub spectrum_suppresses_unchanged_when_idle: bool,
    pub spectrum_event_count: u64,
    pub position_event_count: u64,
}

#[derive(Debug, Serialize)]
pub struct DiagnosticsPolicies {
    pub sensitive_paths_redacted: bool,
    pub cache_cleanup_policy: &'static str,
    pub database_cleanup_policy: &'static str,
    pub webdav_degradation_policy: &'static str,
    pub scan_degradation_policy: &'static str,
    pub spectrum_degradation_policy: &'static str,
}

fn build_runtime_diagnostics(data: &AppState) -> RuntimeDiagnosticsSnapshot {
    RuntimeDiagnosticsSnapshot {
        process: ProcessDiagnostics {
            memory: crate::diagnostics::process_memory_snapshot(),
            cpu: crate::diagnostics::process_cpu_snapshot(),
            process_tree: crate::diagnostics::process_tree_snapshot(),
            startup_ready_ms: non_zero_u64(data.analysis.startup_ready_ms.load(Ordering::Relaxed)),
        },
        analysis: build_analysis_diagnostics(data),
        webdav: build_webdav_diagnostics(data),
        storage: build_storage_diagnostics(data),
        decode: build_decode_diagnostics(data),
        playback_phases: build_playback_phase_diagnostics(data),
        playback: build_playback_diagnostics(data),
        websocket: build_websocket_diagnostics(data),
        policies: DiagnosticsPolicies {
            sensitive_paths_redacted: true,
            cache_cleanup_policy:
                "resample cache writes prune oldest .bin files above AUDIO_CACHE_MAX_BYTES",
            database_cleanup_policy:
                "startup GC removes terminal analysis tasks/history and orphan cover art",
            webdav_degradation_policy:
                "WebDAV browse runs behind analysis concurrency and timeout limits",
            scan_degradation_policy:
                "scan task records are bounded by max entries and terminal-record TTL",
            spectrum_degradation_policy:
                "idle WebSocket loop sleeps and suppresses unchanged idle spectrum frames",
        },
    }
}

fn build_websocket_diagnostics(data: &AppState) -> WebSocketDiagnostics {
    let shared_state = {
        let player = data.player.lock();
        player.shared_state()
    };

    WebSocketDiagnostics {
        tick_interval_ms: WS_TICK_INTERVAL_MS,
        idle_after_ticks: WS_IDLE_AFTER_TICKS,
        idle_sleep_ms: WS_IDLE_SLEEP_MS,
        position_event_every_ticks: WS_POSITION_EVERY_TICKS,
        spectrum_suppresses_unchanged_when_idle: true,
        spectrum_event_count: shared_state.ws_spectrum_event_count.load(Ordering::Relaxed),
        position_event_count: shared_state.ws_position_event_count.load(Ordering::Relaxed),
    }
}

fn non_zero_u64(value: u64) -> Option<u64> {
    (value > 0).then_some(value)
}

fn phase_delta_ms(start: u64, end: u64) -> Option<u64> {
    if start > 0 && end >= start {
        Some(end - start)
    } else {
        None
    }
}

fn build_decode_diagnostics(data: &AppState) -> DecodeDiagnostics {
    let shared_state = {
        let player = data.player.lock();
        player.shared_state()
    };

    let ledger = crate::player::streaming::memory::process_decoded_memory_ledger();
    let ledger_snapshot = ledger.snapshot();
    let reserved_by_owner = crate::player::streaming::memory::DecodedMemoryOwner::ALL
        .into_iter()
        .map(|owner| DecodedMemoryOwnerDiagnostics {
            owner: owner.label(),
            reserved_bytes: ledger_snapshot.reserved_by_owner[owner as usize],
        })
        .collect();

    DecodeDiagnostics {
        memory_budget: crate::diagnostics::decode_memory_budget(),
        memory_ledger: DecodedMemoryLedgerDiagnostics {
            limit_bytes: ledger_snapshot.limit_bytes,
            reserved_bytes: ledger_snapshot.reserved_bytes,
            peak_reserved_bytes: ledger_snapshot.peak_reserved_bytes,
            rejection_count: ledger_snapshot.rejection_count,
            reserved_by_owner,
        },
        last_duration_ms: non_zero_u64(
            shared_state.last_decode_duration_ms.load(Ordering::Relaxed),
        ),
        last_input_frames: non_zero_u64(
            shared_state
                .last_decode_input_frames
                .load(Ordering::Relaxed),
        ),
        last_output_samples: non_zero_u64(
            shared_state
                .last_decode_output_samples
                .load(Ordering::Relaxed),
        ),
        last_chunk_count: non_zero_u64(
            shared_state.last_decode_chunk_count.load(Ordering::Relaxed),
        ),
        last_throughput_frames_per_sec: non_zero_u64(
            shared_state
                .last_decode_throughput_frames_per_sec
                .load(Ordering::Relaxed),
        ),
        budget_rejection_count: shared_state
            .decode_budget_rejection_count
            .load(Ordering::Relaxed),
    }
}

fn build_playback_phase_diagnostics(data: &AppState) -> PlaybackPhaseDiagnostics {
    let shared_state = {
        let player = data.player.lock();
        player.shared_state()
    };

    let load_request_started = shared_state.load_request_started_ms.load(Ordering::Relaxed);
    let load_request_returned = shared_state
        .load_request_returned_ms
        .load(Ordering::Relaxed);
    let seek_request_started = shared_state.seek_request_started_ms.load(Ordering::Relaxed);
    let seek_request_returned = shared_state
        .seek_request_returned_ms
        .load(Ordering::Relaxed);
    let seek_generation_applied = shared_state
        .seek_generation_applied_ms
        .load(Ordering::Relaxed);
    let seek_decoder_open_started = shared_state
        .seek_decoder_open_started_ms
        .load(Ordering::Relaxed);
    let seek_decoder_open_finished = shared_state
        .seek_decoder_open_finished_ms
        .load(Ordering::Relaxed);
    let seek_decoder_seek_started = shared_state
        .seek_decoder_seek_started_ms
        .load(Ordering::Relaxed);
    let seek_decoder_seek_finished = shared_state
        .seek_decoder_seek_finished_ms
        .load(Ordering::Relaxed);
    let seek_first_chunk = shared_state.seek_first_chunk_ms.load(Ordering::Relaxed);
    let seek_ready_sent = shared_state.seek_ready_sent_ms.load(Ordering::Relaxed);
    let seek_ready = shared_state.seek_ready_ms.load(Ordering::Relaxed);
    let seek_first_position_advanced = shared_state
        .seek_first_position_advanced_ms
        .load(Ordering::Relaxed);
    let decode_started = shared_state.decode_started_ms.load(Ordering::Relaxed);
    let decode_finished = shared_state.decode_finished_ms.load(Ordering::Relaxed);
    let loudness_started = shared_state.loudness_started_ms.load(Ordering::Relaxed);
    let loudness_finished = shared_state.loudness_finished_ms.load(Ordering::Relaxed);
    let background_loudness_started = shared_state
        .background_loudness_started_ms
        .load(Ordering::Relaxed);
    let background_loudness_finished = shared_state
        .background_loudness_finished_ms
        .load(Ordering::Relaxed);
    let background_loudness_applied = shared_state
        .background_loudness_applied_ms
        .load(Ordering::Relaxed);
    let load_complete_applied = shared_state
        .load_complete_applied_ms
        .load(Ordering::Relaxed);
    let output_prepare_started = shared_state
        .output_prepare_started_ms
        .load(Ordering::Relaxed);
    let output_prepare_finished = shared_state
        .output_prepare_finished_ms
        .load(Ordering::Relaxed);
    let stream_build_started = shared_state.stream_build_started_ms.load(Ordering::Relaxed);
    let stream_build_finished = shared_state
        .stream_build_finished_ms
        .load(Ordering::Relaxed);
    let stream_play_returned = shared_state.stream_play_returned_ms.load(Ordering::Relaxed);
    let output_callback_after_play = shared_state
        .output_callback_after_play_ms
        .load(Ordering::Relaxed);
    let streaming_ready_play_requested = shared_state
        .streaming_ready_play_requested_ms
        .load(Ordering::Relaxed);
    let streaming_ready_play_completed = shared_state
        .streaming_ready_play_completed_ms
        .load(Ordering::Relaxed);
    let streaming_ready_play_start_playback = shared_state
        .streaming_ready_play_start_playback_ms
        .load(Ordering::Relaxed);
    let streaming_ready_play_skipped = shared_state
        .streaming_ready_play_skipped_ms
        .load(Ordering::Relaxed);
    let first_callback_after_play = shared_state
        .first_callback_after_play_ms
        .load(Ordering::Relaxed);
    let first_position_advanced = shared_state
        .first_position_advanced_ms
        .load(Ordering::Relaxed);
    let streaming_first_chunk = shared_state
        .streaming_first_chunk_ms
        .load(Ordering::Relaxed);
    let streaming_ready_sent = shared_state.streaming_ready_sent_ms.load(Ordering::Relaxed);
    let streaming_ready = shared_state.streaming_ready_ms.load(Ordering::Relaxed);
    let streaming_finished = shared_state.streaming_finished_ms.load(Ordering::Relaxed);
    let audio_command_stop_received = shared_state
        .audio_command_stop_received_ms
        .load(Ordering::Relaxed);
    let audio_command_stop_completed = shared_state
        .audio_command_stop_completed_ms
        .load(Ordering::Relaxed);
    let audio_command_stop_for_load_received = shared_state
        .audio_command_stop_for_load_received_ms
        .load(Ordering::Relaxed);
    let audio_command_stop_for_load_completed = shared_state
        .audio_command_stop_for_load_completed_ms
        .load(Ordering::Relaxed);
    let audio_command_streaming_ready_received = shared_state
        .audio_command_streaming_ready_received_ms
        .load(Ordering::Relaxed);
    let audio_command_streaming_ready_completed = shared_state
        .audio_command_streaming_ready_completed_ms
        .load(Ordering::Relaxed);
    let audio_command_ensure_progress_received = shared_state
        .audio_command_ensure_progress_received_ms
        .load(Ordering::Relaxed);
    let audio_command_ensure_progress_completed = shared_state
        .audio_command_ensure_progress_completed_ms
        .load(Ordering::Relaxed);
    let playback_recovery_requested = shared_state
        .playback_recovery_requested_ms
        .load(Ordering::Relaxed);

    PlaybackPhaseDiagnostics {
        timestamps_ms: PlaybackPhaseTimestamps {
            load_request_started: non_zero_u64(load_request_started),
            load_request_returned: non_zero_u64(load_request_returned),
            seek_request_started: non_zero_u64(seek_request_started),
            seek_request_returned: non_zero_u64(seek_request_returned),
            seek_generation_applied: non_zero_u64(seek_generation_applied),
            seek_decoder_open_started: non_zero_u64(seek_decoder_open_started),
            seek_decoder_open_finished: non_zero_u64(seek_decoder_open_finished),
            seek_decoder_seek_started: non_zero_u64(seek_decoder_seek_started),
            seek_decoder_seek_finished: non_zero_u64(seek_decoder_seek_finished),
            seek_first_chunk: non_zero_u64(seek_first_chunk),
            seek_ready_sent: non_zero_u64(seek_ready_sent),
            seek_ready: non_zero_u64(seek_ready),
            seek_first_position_advanced: non_zero_u64(seek_first_position_advanced),
            decode_started: non_zero_u64(decode_started),
            decode_finished: non_zero_u64(decode_finished),
            loudness_started: non_zero_u64(loudness_started),
            loudness_finished: non_zero_u64(loudness_finished),
            background_loudness_started: non_zero_u64(background_loudness_started),
            background_loudness_finished: non_zero_u64(background_loudness_finished),
            background_loudness_applied: non_zero_u64(background_loudness_applied),
            load_complete_applied: non_zero_u64(load_complete_applied),
            output_prepare_started: non_zero_u64(output_prepare_started),
            output_prepare_finished: non_zero_u64(output_prepare_finished),
            stream_build_started: non_zero_u64(stream_build_started),
            stream_build_finished: non_zero_u64(stream_build_finished),
            stream_play_returned: non_zero_u64(stream_play_returned),
            output_callback_after_play: non_zero_u64(output_callback_after_play),
            streaming_ready_play_requested: non_zero_u64(streaming_ready_play_requested),
            streaming_ready_play_completed: non_zero_u64(streaming_ready_play_completed),
            streaming_ready_play_start_playback: non_zero_u64(streaming_ready_play_start_playback),
            streaming_ready_play_skipped: non_zero_u64(streaming_ready_play_skipped),
            first_callback_after_play: non_zero_u64(first_callback_after_play),
            first_position_advanced: non_zero_u64(first_position_advanced),
            streaming_first_chunk: non_zero_u64(streaming_first_chunk),
            streaming_ready_sent: non_zero_u64(streaming_ready_sent),
            streaming_ready: non_zero_u64(streaming_ready),
            streaming_finished: non_zero_u64(streaming_finished),
            audio_command_stop_received: non_zero_u64(audio_command_stop_received),
            audio_command_stop_completed: non_zero_u64(audio_command_stop_completed),
            audio_command_stop_for_load_received: non_zero_u64(
                audio_command_stop_for_load_received,
            ),
            audio_command_stop_for_load_completed: non_zero_u64(
                audio_command_stop_for_load_completed,
            ),
            audio_command_streaming_ready_received: non_zero_u64(
                audio_command_streaming_ready_received,
            ),
            audio_command_streaming_ready_completed: non_zero_u64(
                audio_command_streaming_ready_completed,
            ),
            audio_command_ensure_progress_received: non_zero_u64(
                audio_command_ensure_progress_received,
            ),
            audio_command_ensure_progress_completed: non_zero_u64(
                audio_command_ensure_progress_completed,
            ),
            playback_recovery_requested: non_zero_u64(playback_recovery_requested),
        },
        durations_ms: PlaybackPhaseDurations {
            load_request_ms: phase_delta_ms(load_request_started, load_request_returned),
            seek_request_ms: phase_delta_ms(seek_request_started, seek_request_returned),
            seek_request_returned_to_generation_applied_ms: phase_delta_ms(
                seek_request_returned,
                seek_generation_applied,
            ),
            seek_generation_applied_to_decoder_open_start_ms: phase_delta_ms(
                seek_generation_applied,
                seek_decoder_open_started,
            ),
            seek_decoder_open_ms: phase_delta_ms(
                seek_decoder_open_started,
                seek_decoder_open_finished,
            ),
            seek_decoder_open_finished_to_decoder_seek_start_ms: phase_delta_ms(
                seek_decoder_open_finished,
                seek_decoder_seek_started,
            ),
            seek_decoder_seek_ms: phase_delta_ms(
                seek_decoder_seek_started,
                seek_decoder_seek_finished,
            ),
            seek_decoder_seek_finished_to_first_chunk_ms: phase_delta_ms(
                seek_decoder_seek_finished,
                seek_first_chunk,
            ),
            seek_first_chunk_to_ready_sent_ms: phase_delta_ms(seek_first_chunk, seek_ready_sent),
            seek_ready_sent_to_ready_ms: phase_delta_ms(seek_ready_sent, seek_ready),
            seek_ready_to_first_position_advanced_ms: phase_delta_ms(
                seek_ready,
                seek_first_position_advanced,
            ),
            seek_request_started_to_first_position_advanced_ms: phase_delta_ms(
                seek_request_started,
                seek_first_position_advanced,
            ),
            seek_request_returned_to_first_position_advanced_ms: phase_delta_ms(
                seek_request_returned,
                seek_first_position_advanced,
            ),
            seek_generation_applied_to_first_position_advanced_ms: phase_delta_ms(
                seek_generation_applied,
                seek_first_position_advanced,
            ),
            seek_request_returned_to_streaming_ready_ms: phase_delta_ms(
                seek_request_returned,
                streaming_ready,
            ),
            request_returned_to_decode_start_ms: phase_delta_ms(
                load_request_returned,
                decode_started,
            ),
            decode_ms: phase_delta_ms(decode_started, decode_finished),
            decode_finished_to_loudness_start_ms: phase_delta_ms(decode_finished, loudness_started),
            loudness_ms: phase_delta_ms(loudness_started, loudness_finished),
            background_loudness_ms: phase_delta_ms(
                background_loudness_started,
                background_loudness_finished,
            ),
            background_loudness_finish_to_apply_ms: phase_delta_ms(
                background_loudness_finished,
                background_loudness_applied,
            ),
            loudness_finished_to_load_complete_applied_ms: phase_delta_ms(
                loudness_finished,
                load_complete_applied,
            ),
            load_complete_applied_to_output_prepare_start_ms: phase_delta_ms(
                load_complete_applied,
                output_prepare_started,
            ),
            output_prepare_ms: phase_delta_ms(output_prepare_started, output_prepare_finished),
            output_prepare_finished_to_stream_build_start_ms: phase_delta_ms(
                output_prepare_finished,
                stream_build_started,
            ),
            load_complete_applied_to_stream_build_start_ms: phase_delta_ms(
                load_complete_applied,
                stream_build_started,
            ),
            stream_build_ms: phase_delta_ms(stream_build_started, stream_build_finished),
            stream_play_to_output_callback_ms: phase_delta_ms(
                stream_play_returned,
                output_callback_after_play,
            ),
            stream_play_to_first_callback_ms: phase_delta_ms(
                stream_play_returned,
                first_callback_after_play,
            ),
            stream_play_to_first_position_advanced_ms: phase_delta_ms(
                stream_play_returned,
                first_position_advanced,
            ),
            request_started_to_first_position_advanced_ms: phase_delta_ms(
                load_request_started,
                first_position_advanced,
            ),
            request_returned_to_first_position_advanced_ms: phase_delta_ms(
                load_request_returned,
                first_position_advanced,
            ),
            decode_finished_to_first_position_advanced_ms: phase_delta_ms(
                decode_finished,
                first_position_advanced,
            ),
            request_returned_to_streaming_ready_ms: phase_delta_ms(
                load_request_returned,
                streaming_ready,
            ),
            streaming_ready_to_first_position_advanced_ms: phase_delta_ms(
                streaming_ready,
                first_position_advanced,
            ),
            streaming_ready_to_decode_finished_ms: phase_delta_ms(streaming_ready, decode_finished),
        },
    }
}

fn build_analysis_diagnostics(data: &AppState) -> AnalysisDiagnostics {
    let available_permits = data.analysis.analysis_semaphore.available_permits();
    let concurrency_limit = data.analysis.analysis_max_concurrency;
    let library_scan_available_permits = data.analysis.library_scan_semaphore.available_permits();
    let library_scan_concurrency_limit = data.analysis.library_scan_max_concurrency;
    let scan_task_records = data.analysis.scan_tasks.lock().len();

    AnalysisDiagnostics {
        concurrency_limit: concurrency_limit.max(available_permits),
        available_permits,
        in_use_permits: concurrency_limit.saturating_sub(available_permits),
        task_timeout_secs: data.analysis.analysis_task_timeout_secs,
        library_scan_concurrency_limit: library_scan_concurrency_limit
            .max(library_scan_available_permits),
        library_scan_available_permits,
        library_scan_in_use_permits: library_scan_concurrency_limit
            .saturating_sub(library_scan_available_permits),
        library_scan_max_workers: data.analysis.library_scan_max_workers,
        library_scan_cover_max_bytes: data.analysis.library_scan_cover_max_bytes,
        scan_task_records,
        scan_task_record_limit: data.analysis.scan_task_max_entries,
        scan_task_ttl_secs: data.analysis.scan_task_ttl_secs,
    }
}

fn build_webdav_diagnostics(data: &AppState) -> WebDavDiagnostics {
    let request_count = data.analysis.webdav_request_count.load(Ordering::Relaxed);
    let error_count = data.analysis.webdav_error_count.load(Ordering::Relaxed);
    let last_latency_ms = data.analysis.webdav_last_latency_ms.load(Ordering::Relaxed);
    let max_latency_ms = data.analysis.webdav_max_latency_ms.load(Ordering::Relaxed);

    WebDavDiagnostics {
        configured: data.webdav_config.lock().is_configured(),
        request_count,
        error_count,
        last_latency_ms: (request_count > 0).then_some(last_latency_ms),
        max_latency_ms: (request_count > 0).then_some(max_latency_ms),
    }
}

fn build_storage_diagnostics(data: &AppState) -> StorageDiagnostics {
    let library_stats = data.app_db.library_summary_stats();
    let (library_track_count, library_total_size_bytes, library_stats_error) = match library_stats {
        Ok(stats) => (Some(stats.total_count), Some(stats.total_size_bytes), None),
        Err(e) => (None, None, Some(e)),
    };

    StorageDiagnostics {
        cache_dir: crate::diagnostics::directory_size_snapshot(&data.runtime_paths.cache_dir),
        cache_max_bytes: data.analysis.cache_max_bytes,
        app_database: crate::diagnostics::file_size_snapshot(&data.runtime_paths.app_db_path),
        loudness_database: crate::diagnostics::file_size_snapshot(
            &data.runtime_paths.loudness_db_path,
        ),
        library_track_count,
        library_total_size_bytes,
        library_stats_error,
    }
}

fn build_playback_diagnostics(data: &AppState) -> PlaybackDiagnostics {
    let shared_state = {
        let player = data.player.lock();
        player.shared_state()
    };
    let state = shared_state.state.load();
    let has_load_error = shared_state.load_error.read().is_some();
    let streaming_v2 = shared_state.streaming_v2_rt.load_full().and_then(|rt| {
        let identity = rt.identity();
        let producer = rt.producer();
        let window = rt.window_snapshot()?;
        let geometry = window.geometry();
        let render_cursor = rt.render_cursor();
        let request = rt.seek_request();
        let applied = rt.applied_seek();
        let telemetry = rt.seek_telemetry();
        Some(StreamingV2Diagnostics {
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
        is_loading: shared_state.is_loading.load(Ordering::Relaxed),
        load_progress: shared_state.load_progress.load(Ordering::Relaxed),
        has_load_error,
        load_error_count: shared_state.load_error_count.load(Ordering::Relaxed),
        underrun_count: shared_state.audio_underrun_count.load(Ordering::Relaxed),
        underrun_silence_frames: shared_state
            .audio_underrun_silence_frames
            .load(Ordering::Relaxed),
        dsp_stage_error_count: shared_state.dsp_stage_error_count.load(Ordering::Relaxed),
        audio_buffer_output_shortfall_count: shared_state
            .audio_buffer_output_shortfall_count
            .load(Ordering::Relaxed),
        audio_buffer_output_shortfall_frames: shared_state
            .audio_buffer_output_shortfall_frames
            .load(Ordering::Relaxed),
        streaming_output_shortfall_count: shared_state
            .streaming_output_shortfall_count
            .load(Ordering::Relaxed),
        streaming_output_shortfall_frames: shared_state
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
        streaming_active: shared_state.streaming_active.load(Ordering::Relaxed),
        streaming_decode_finished: shared_state
            .streaming_decode_finished
            .load(Ordering::Relaxed),
        streaming_v2,
        active_stream_source_sample_rate: shared_state
            .active_stream_source_sample_rate
            .load(Ordering::Relaxed),
        active_stream_output_sample_rate: shared_state
            .active_stream_output_sample_rate
            .load(Ordering::Relaxed),
        active_stream_source_channels: shared_state
            .active_stream_source_channels
            .load(Ordering::Relaxed),
        active_stream_channels: shared_state.active_stream_channels.load(Ordering::Relaxed),
        active_stream_device_id: shared_state.active_stream_device_id.load(Ordering::Relaxed),
        active_stream_exclusive_mode: shared_state
            .active_stream_exclusive_mode
            .load(Ordering::Relaxed),
        active_stream_prefer_default_output_config: shared_state
            .active_stream_prefer_default_output_config
            .load(Ordering::Relaxed),
        active_stream_running: shared_state.active_stream_running.load(Ordering::Relaxed),
        active_stream_matches_current: shared_state.active_output_stream_matches_current(),
        parked_output_stream_count: shared_state
            .parked_output_stream_count
            .load(Ordering::Relaxed),
        parked_output_stream_release_count: shared_state
            .parked_output_stream_release_count
            .load(Ordering::Relaxed),
        output_negotiation_cache_hit_count: shared_state
            .output_negotiation_cache_hit_count
            .load(Ordering::Relaxed),
        output_negotiation_cache_miss_count: shared_state
            .output_negotiation_cache_miss_count
            .load(Ordering::Relaxed),
        manual_next_ready_count: shared_state.manual_next_ready_count.load(Ordering::Relaxed),
        manual_next_unavailable_count: shared_state
            .manual_next_unavailable_count
            .load(Ordering::Relaxed),
        manual_next_promote_requested_count: shared_state
            .manual_next_promote_requested_count
            .load(Ordering::Relaxed),
        manual_next_promote_activated_count: shared_state
            .manual_next_promote_activated_count
            .load(Ordering::Relaxed),
        manual_next_promote_abandoned_count: shared_state
            .manual_next_promote_abandoned_count
            .load(Ordering::Relaxed),
        manual_next_promote_seen_count: shared_state
            .manual_next_promote_seen_count
            .load(Ordering::Relaxed),
        manual_next_promote_waiting_count: shared_state
            .manual_next_promote_waiting_count
            .load(Ordering::Relaxed),
        legacy_decode_disabled_count: shared_state
            .legacy_decode_disabled_count
            .load(Ordering::Relaxed),
        legacy_decode_scheme_fallback_count: shared_state
            .legacy_decode_scheme_fallback_count
            .load(Ordering::Relaxed),
        streaming_pending_ready: shared_state.streaming_pending_ready.load(Ordering::Relaxed),
        streaming_promote_requested: shared_state
            .streaming_promote_requested
            .load(Ordering::Relaxed),
        playback_recovery_count: shared_state.playback_recovery_count.load(Ordering::Relaxed),
        audio_command_received_count: shared_state
            .audio_command_received_count
            .load(Ordering::Relaxed),
        audio_command_completed_count: shared_state
            .audio_command_completed_count
            .load(Ordering::Relaxed),
        audio_command_last_received_code: shared_state
            .audio_command_last_received_code
            .load(Ordering::Relaxed),
        audio_command_last_completed_code: shared_state
            .audio_command_last_completed_code
            .load(Ordering::Relaxed),
        stream_play_generation: shared_state.stream_play_generation.load(Ordering::Relaxed),
        playback_progress_generation: shared_state
            .playback_progress_generation
            .load(Ordering::Relaxed),
        output_callback_activity_count: shared_state
            .output_callback_activity_count
            .load(Ordering::Relaxed),
        output_callback_silenced_inactive_count: shared_state
            .output_callback_silenced_inactive_count
            .load(Ordering::Relaxed),
        output_callback_silenced_loading_count: shared_state
            .output_callback_silenced_loading_count
            .load(Ordering::Relaxed),
        output_callback_silenced_stream_mismatch_count: shared_state
            .output_callback_silenced_stream_mismatch_count
            .load(Ordering::Relaxed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn test_state(temp_dir: &std::path::Path) -> Arc<AppState> {
        crate::application::test_support::test_app_state_for_analysis(temp_dir, 30, 2)
    }

    #[test]
    fn runtime_diagnostics_redacts_runtime_paths() {
        let temp_dir = std::env::temp_dir().join("audio_player_diagnostics_redaction");
        let _ = std::fs::remove_dir_all(&temp_dir);
        let state = test_state(&temp_dir);

        let response = AppServices::from_state(&state)
            .diagnostics()
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap();
        let json = serde_json::to_string(&response).unwrap();

        assert!(json.contains("\"sensitive_paths_redacted\":true"));
        assert!(json.contains("\"playback_phases\""));
        assert!(json.contains("\"load_request_started\""));
        assert!(json.contains("\"output_prepare_ms\""));
        assert!(json.contains("\"streaming_ready\""));
        assert!(json.contains("\"streaming_ready_sent\""));
        assert!(json.contains("\"streaming_ready_play_requested\""));
        assert!(json.contains("\"streaming_ready_play_start_playback\""));
        assert!(json.contains("\"streaming_v2\":null"));
        assert!(json.contains("\"audio_command_streaming_ready_received\""));
        assert!(json.contains("\"audio_command_ensure_progress_received\""));
        assert!(json.contains("\"playback_recovery_count\""));
        assert!(json.contains("\"audio_command_completed_count\""));
        assert!(json.contains("\"audio_buffer_output_shortfall_count\""));
        assert!(json.contains("\"streaming_output_shortfall_count\""));
        assert!(json.contains("\"stream_play_generation\""));
        assert!(json.contains("\"playback_progress_generation\""));
        assert!(json.contains("\"output_callback_activity_count\""));
        assert!(json.contains("\"output_callback_silenced_inactive_count\""));
        assert!(json.contains("\"output_callback_silenced_loading_count\""));
        assert!(json.contains("\"output_callback_silenced_stream_mismatch_count\""));
        assert!(json.contains("\"output_callback_after_play\""));
        assert!(json.contains("\"stream_play_to_output_callback_ms\""));
        assert!(json.contains("\"stream_play_to_first_position_advanced_ms\""));
        assert!(json.contains("\"seek_request_started\""));
        assert!(json.contains("\"seek_request_returned\""));
        assert!(json.contains("\"seek_generation_applied\""));
        assert!(json.contains("\"seek_decoder_open_started\""));
        assert!(json.contains("\"seek_decoder_open_ms\""));
        assert!(json.contains("\"seek_decoder_seek_ms\""));
        assert!(json.contains("\"seek_first_chunk\""));
        assert!(json.contains("\"seek_ready_sent\""));
        assert!(json.contains("\"seek_ready\""));
        assert!(json.contains("\"seek_ready_to_first_position_advanced_ms\""));
        assert!(json.contains("\"seek_request_returned_to_streaming_ready_ms\""));
        assert!(json.contains("\"active_stream_matches_current\""));
        assert!(json.contains("\"active_stream_running\""));
        assert!(!json.contains(&temp_dir.to_string_lossy().to_string()));

        drop(state);
        std::fs::remove_dir_all(&temp_dir).unwrap();
    }

    #[test]
    fn webdav_probe_records_latency_and_errors() {
        let temp_dir = std::env::temp_dir().join("audio_player_diagnostics_webdav");
        let _ = std::fs::remove_dir_all(&temp_dir);
        let state = test_state(&temp_dir);

        record_webdav_probe(state.as_ref(), Duration::from_millis(12), true);
        record_webdav_probe(state.as_ref(), Duration::from_millis(30), false);

        let response = AppServices::from_state(&state)
            .diagnostics()
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap();
        let json = serde_json::to_value(response).unwrap();
        let webdav = &json["webdav"];

        assert_eq!(webdav["request_count"], 2);
        assert_eq!(webdav["error_count"], 1);
        assert_eq!(webdav["last_latency_ms"], 30);
        assert_eq!(webdav["max_latency_ms"], 30);

        drop(state);
        std::fs::remove_dir_all(&temp_dir).unwrap();
    }
}
