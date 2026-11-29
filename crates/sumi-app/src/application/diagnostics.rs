//! Runtime diagnostics shared by embedded and optional HTTP clients.
use super::{jobs::Ticket, state::AppState, AppError, AppServices};
use serde::Serialize;
use std::sync::{atomic::Ordering, Arc};

mod phase_timing;
mod playback;

pub use phase_timing::{PlaybackPhaseDiagnostics, PlaybackPhaseDurations, PlaybackPhaseTimestamps};
pub use playback::{PlaybackDiagnostics, WindowedStreamingDiagnostics};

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
            let shared = &state.player_shared;
            let _cache_write = shared.cache_writes.write();
            super::cache_usage::CacheUsage::scan(
                state.runtime_paths.cache_dir.clone(),
                &cancel,
                Some(category),
                Some(shared),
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
        playback_phases: phase_timing::build_playback_phase_diagnostics(data),
        playback: playback::build_playback_diagnostics(data),
        websocket: build_websocket_diagnostics(data),
        policies: DiagnosticsPolicies {
            sensitive_paths_redacted: true,
            cache_cleanup_policy:
                "provider audio and online lyric caches are cleared by explicit user action",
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
    let shared_state = &data.player_shared;

    WebSocketDiagnostics {
        tick_interval_ms: WS_TICK_INTERVAL_MS,
        idle_after_ticks: WS_IDLE_AFTER_TICKS,
        idle_sleep_ms: WS_IDLE_SLEEP_MS,
        position_event_every_ticks: WS_POSITION_EVERY_TICKS,
        spectrum_suppresses_unchanged_when_idle: true,
        spectrum_event_count: shared_state
            .realtime_metrics
            .ws_spectrum_event_count
            .load(Ordering::Relaxed),
        position_event_count: shared_state
            .realtime_metrics
            .ws_position_event_count
            .load(Ordering::Relaxed),
    }
}

fn non_zero_u64(value: u64) -> Option<u64> {
    (value > 0).then_some(value)
}

fn build_decode_diagnostics(data: &AppState) -> DecodeDiagnostics {
    let shared_state = &data.player_shared;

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
            shared_state
                .diagnostics
                .last_decode_duration_ms
                .load(Ordering::Relaxed),
        ),
        last_input_frames: non_zero_u64(
            shared_state
                .diagnostics
                .last_decode_input_frames
                .load(Ordering::Relaxed),
        ),
        last_output_samples: non_zero_u64(
            shared_state
                .diagnostics
                .last_decode_output_samples
                .load(Ordering::Relaxed),
        ),
        last_chunk_count: non_zero_u64(
            shared_state
                .diagnostics
                .last_decode_chunk_count
                .load(Ordering::Relaxed),
        ),
        last_throughput_frames_per_sec: non_zero_u64(
            shared_state
                .diagnostics
                .last_decode_throughput_frames_per_sec
                .load(Ordering::Relaxed),
        ),
        budget_rejection_count: shared_state
            .diagnostics
            .decode_budget_rejection_count
            .load(Ordering::Relaxed),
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
        assert!(json.contains("\"windowed_streaming\":null"));
        assert!(json.contains("\"audio_command_streaming_ready_received\""));
        assert!(json.contains("\"audio_command_ensure_progress_received\""));
        assert!(json.contains("\"playback_recovery_count\""));
        assert!(json.contains("\"audio_command_completed_count\""));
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
