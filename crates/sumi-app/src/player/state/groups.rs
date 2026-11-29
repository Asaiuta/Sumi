use super::*;

pub(crate) struct StreamingState {
    pub spectrum_data: ArcSwap<super::super::spectrum::SpectrumFrame>,

    pub spectrum_wanted: AtomicBool,

    pub spectrum_requested_at: AtomicU64,

    pub(crate) windowed_session_rt:
        ArcSwapOption<super::super::streaming::rt_view::StreamingRtView>,

    pub(crate) windowed_streaming_enabled: AtomicBool,

    pub streaming_active: AtomicBool,

    pub streaming_decode_finished: AtomicBool,
}

pub(crate) struct GaplessPreloadState {
    /// Realtime publication slot for a gapless-preloaded windowed streaming session.
    /// The callback consumes it atomically at the track boundary; the audio
    /// thread owns the backing `PersistentStreamingSession` until then.
    pub(crate) windowed_pending_rt:
        ArcSwapOption<super::super::streaming::rt_view::StreamingRtView>,

    pub(crate) streaming_pending_ready: AtomicBool,

    /// Set by the callback after it swapped the pending windowed RT into the active
    /// slot; the audio thread consumes it to swap `streaming_session` and
    /// retire the displaced session on the non-RT side.
    pub(crate) streaming_swap_requested: AtomicBool,

    /// Set by the audio thread when a manual next wants a ready windowed preload
    /// promoted *before* the current track reaches EOF. The callback consumes
    /// it through the same `try_activate_pending_window` path it already uses at a
    /// natural boundary, so there is exactly one swap protocol.
    pub(crate) streaming_promote_requested: AtomicBool,

    /// `OUTCOME_PENDING` while a manual promote is outstanding, otherwise the
    /// result the callback published.
    pub(crate) streaming_promote_outcome: AtomicU64,

    /// Load generation the callback validates before promoting a pending session.
    pub(crate) streaming_promote_generation: AtomicU64,

    /// Non-realtime receipt channel. The audio owner publishes terminal outcomes
    /// after synchronizing a successful callback swap.
    pub(crate) manual_promote_receipt: tokio::sync::watch::Sender<(u64, u64)>,

    /// `total_frames` of the pending windowed session (published with the RT).
    pub(crate) streaming_pending_total_frames: AtomicU64,

    /// Load generation the pending windowed session was installed for. The callback
    /// compares it against `load_generation` before swapping.
    pub(crate) streaming_pending_generation: AtomicU64,

    /// Set by the callback when windowed playback ends without a consumable pending
    /// slot (end-of-queue); the audio thread then retires the staged preload
    /// session so the ledger does not keep charging a dead 128 MiB window.
    pub(crate) streaming_pending_abandon_generation: AtomicU64,

    /// Channel count of the pending windowed session (source-resolved). The callback
    /// must publish it alongside the RT swap because the window engine renders
    /// at the source channel count (no channel resampling).
    pub(crate) streaming_pending_channels: AtomicU64,

    pub pending_total_frames: AtomicU64,

    pub pending_sample_rate: AtomicU64,

    pub pending_channels: AtomicU64,

    pub pending_file_path: RwLock<Option<String>>,

    pub(super) pending_queue_entry_id: AtomicI64,

    pub needs_preload: AtomicBool,

    pub(crate) queue_preload_disabled: AtomicBool,

    pub dsp_reset_pending: AtomicBool,

    /// Signal to cancel ongoing preload thread (Defect 31 fix)
    pub cancel_preload_signal: AtomicBool,

    /// Pending target gain for next track (set during gapless preload, applied after buffer swap)
    /// Fixes Defect 22: Prevents premature gain update during gapless preload
    pub pending_target_gain_db: std::sync::atomic::AtomicU64, // Stored as bits of f64

    pub gapless_swap_pending: AtomicBool,

    pub(crate) gapless_swap_preload_generation: AtomicU64,

    pub(crate) gapless_published_generation: AtomicU64,

    /// Monotonic generation for gapless preload jobs. Cancelling or starting a
    /// new preload invalidates older preload worker threads.
    pub preload_generation: AtomicU64,

    pub preload_inflight_generation: AtomicU64,

    pub(super) preload_failed_load_generation: AtomicU64,

    pub(super) preload_failed_preload_generation: AtomicU64,

    pub(super) preload_failed_entry_id: AtomicI64,

    pub(super) preload_failure_entry: Mutex<Option<(i64, u64)>>,

    /// Who owns the staged preload: see [`SharedState::claim_staged_preload`].
    pub(super) preload_claim: AtomicU64,

    /// Off-RT publication/cancellation barrier. Never acquired by a callback.
    pub(crate) preload_publication: parking_lot::Mutex<()>,
}

pub(crate) struct LoadState {
    pub is_loading: AtomicBool,

    pub load_progress: AtomicU64, // Percentage (0-100)

    pub load_error: RwLock<Option<String>>,

    /// Monotonic generation for explicit track loads. Async decode results must
    /// match this value before they are allowed to replace current playback.
    pub load_generation: AtomicU64,

    /// Off-RT commit boundary for track loads: `load_generation` changes and
    /// every publication guarded by it happen under this lock. Never acquired
    /// by a callback. Taken before `preload_publication` when both are held.
    pub(crate) load_publication: parking_lot::Mutex<()>,
}

pub(crate) struct OutputRuntimeState {
    pub active_stream_source_sample_rate: AtomicU64,

    pub active_stream_output_sample_rate: AtomicU64,

    pub active_stream_source_channels: AtomicU64,

    pub active_stream_channels: AtomicU64,

    pub active_stream_device_id: std::sync::atomic::AtomicI64,

    pub active_stream_exclusive_mode: AtomicBool,

    pub(super) active_stream_requested_device_id: std::sync::atomic::AtomicI64,

    pub(super) active_stream_requested_exclusive_mode: AtomicBool,

    pub active_stream_prefer_default_output_config: AtomicBool,

    pub active_stream_running: AtomicBool,

    pub parked_output_stream_count: AtomicU64,

    pub parked_output_stream_release_count: AtomicU64,

    pub output_bits: std::sync::atomic::AtomicU32,

    /// Resampler quality consumed when a new output stream is built. This is
    /// an actuator cache, not a persistence source of truth.
    pub(super) resample_quality: AtomicU8,
}

#[repr(C, align(64))]
pub(crate) struct RealtimePlaybackMetrics {
    pub manual_next_promote_activated_count: AtomicU64,

    pub manual_next_promote_abandoned_count: AtomicU64,

    /// Callback-side visibility of an armed request. `seen > requested` means a
    /// request stayed armed across callbacks; `seen == 0` means the callback
    /// never reached the promote branch at all, which is a different bug from a
    /// swap that declined.
    pub manual_next_promote_seen_count: AtomicU64,

    pub manual_next_promote_waiting_count: AtomicU64,

    pub output_callback_activity_count: AtomicU64,

    pub output_callback_after_play_ms: AtomicU64,

    pub output_callback_silenced_inactive_count: AtomicU64,

    pub output_callback_silenced_loading_count: AtomicU64,

    pub output_callback_silenced_stream_mismatch_count: AtomicU64,

    pub first_callback_after_play_ms: AtomicU64,

    pub first_position_advanced_ms: AtomicU64,

    pub playback_progress_generation: AtomicU64,

    pub audio_underrun_count: AtomicU64,

    /// Count of DSP stage failures observed on the audio thread. The callback
    /// must never panic, so a rejected rate/reset/process is counted here and
    /// surfaced through the diagnostics plane instead.
    pub dsp_stage_error_count: AtomicU64,

    pub audio_underrun_silence_frames: AtomicU64,

    pub streaming_output_shortfall_count: AtomicU64,

    pub streaming_output_shortfall_frames: AtomicU64,

    pub ws_spectrum_event_count: AtomicU64,

    pub ws_position_event_count: AtomicU64,

    /// Diagnostics: times the graveyard was full and a resource had to be dropped
    /// on the realtime thread as a last resort.
    pub retired_resource_drop_in_rt_count: AtomicU64,
}

#[repr(C, align(64))]
pub(crate) struct PlaybackDiagnostics {
    /// Cumulative manual-next outcomes. A promote that "worked" is only
    /// believable if the activated counter moved; the abandoned counter names
    /// the honest fallback instead of leaving a fast number unexplained.
    pub manual_next_promote_requested_count: AtomicU64,

    /// How many manual-next waits returned because the preload was genuinely
    /// ready, versus returning immediately because it could not be.
    pub manual_next_ready_count: AtomicU64,

    pub manual_next_unavailable_count: AtomicU64,

    pub streaming_first_chunk_ms: AtomicU64,

    pub streaming_ready_sent_ms: AtomicU64,

    pub streaming_ready_ms: AtomicU64,

    pub streaming_finished_ms: AtomicU64,

    pub load_error_count: AtomicU64,

    pub last_decode_duration_ms: AtomicU64,

    pub last_decode_input_frames: AtomicU64,

    pub last_decode_output_samples: AtomicU64,

    pub last_decode_chunk_count: AtomicU64,

    pub last_decode_throughput_frames_per_sec: AtomicU64,

    pub load_request_started_ms: AtomicU64,

    pub load_request_returned_ms: AtomicU64,

    pub decode_started_ms: AtomicU64,

    pub decode_finished_ms: AtomicU64,

    pub loudness_started_ms: AtomicU64,

    pub loudness_finished_ms: AtomicU64,

    pub background_loudness_started_ms: AtomicU64,

    pub background_loudness_finished_ms: AtomicU64,

    pub background_loudness_applied_ms: AtomicU64,

    pub load_complete_applied_ms: AtomicU64,

    pub output_prepare_started_ms: AtomicU64,

    pub output_prepare_finished_ms: AtomicU64,

    pub stream_build_started_ms: AtomicU64,

    pub stream_build_finished_ms: AtomicU64,

    pub stream_play_returned_ms: AtomicU64,

    pub stream_play_generation: AtomicU64,

    pub seek_phase_generation: AtomicU64,

    /// Accepted control seeks, retained across loads for snapshot recovery.
    pub seek_revision: AtomicU64,

    pub seek_request_started_ms: AtomicU64,

    pub seek_request_returned_ms: AtomicU64,

    pub seek_generation_applied_ms: AtomicU64,

    pub seek_decoder_open_started_ms: AtomicU64,

    pub seek_decoder_open_finished_ms: AtomicU64,

    pub seek_decoder_seek_started_ms: AtomicU64,

    pub seek_decoder_seek_finished_ms: AtomicU64,

    pub seek_first_chunk_ms: AtomicU64,

    pub seek_ready_sent_ms: AtomicU64,

    pub seek_ready_ms: AtomicU64,

    pub seek_first_position_advanced_ms: AtomicU64,

    pub streaming_ready_play_requested_ms: AtomicU64,

    pub streaming_ready_play_completed_ms: AtomicU64,

    pub streaming_ready_play_start_playback_ms: AtomicU64,

    pub streaming_ready_play_skipped_ms: AtomicU64,

    pub audio_command_stop_received_ms: AtomicU64,

    pub audio_command_stop_completed_ms: AtomicU64,

    pub audio_command_stop_for_load_received_ms: AtomicU64,

    pub audio_command_stop_for_load_completed_ms: AtomicU64,

    pub audio_command_streaming_ready_received_ms: AtomicU64,

    pub audio_command_streaming_ready_completed_ms: AtomicU64,

    pub audio_command_ensure_progress_received_ms: AtomicU64,

    pub audio_command_ensure_progress_completed_ms: AtomicU64,

    pub playback_recovery_requested_ms: AtomicU64,

    pub playback_recovery_count: AtomicU64,

    pub audio_command_received_count: AtomicU64,

    pub audio_command_completed_count: AtomicU64,

    pub audio_command_last_received_code: AtomicU64,

    pub audio_command_last_completed_code: AtomicU64,

    /// Cumulative device-format negotiation cache lookups. A hit means the
    /// 660-827 ms `supported_output_configs()` enumeration was skipped for this
    /// load; surfaced through diagnostics so the improvement is provable from a
    /// real run instead of inferred from wall time.
    pub output_negotiation_cache_hit_count: AtomicU64,

    pub output_negotiation_cache_miss_count: AtomicU64,

    pub decode_budget_rejection_count: AtomicU64,
}

#[repr(C, align(64))]
pub(crate) struct PlaybackEvents {
    pub event_flags: std::sync::atomic::AtomicU32,

    /// Monotonic EOF signal for backend supervisors. This is separate from
    /// event_flags because WebSocket handlers consume event_flags with swap().
    pub playback_end_count: AtomicU64,
}

pub(crate) struct DspState {
    pub eq_type: RwLock<String>,

    pub noise_shaper_curve: RwLock<NoiseShaperCurve>,

    pub dsp_needs_rebuild: AtomicBool,

    pub pending_dsp_chain: ArrayQueue<DspChain>,
}

pub(crate) struct RetiredAudioState {
    pub(crate) retired_resources: ArrayQueue<RetiredAudioEntry>,
    pub(crate) owner_retired_resources: ArrayQueue<RetiredAudioEntry>,
    pub(super) callback_credits: Arc<AtomicUsize>,
    pub(super) owner_credits: Arc<AtomicUsize>,
}
