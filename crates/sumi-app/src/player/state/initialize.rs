use super::*;

impl SharedState {
    pub fn new() -> Self {
        playback_clock_epoch();

        Self {
            state: AtomicPlayerState::new(PlayerState::Stopped),
            stretch: super::super::stretch::playback::State::default(),
            playback_clock: PlaybackClock::new(),
            sample_rate: AtomicU64::new(44100),
            channels: AtomicU64::new(2),
            total_frames: AtomicU64::new(0),
            exclusive_mode: AtomicBool::new(false),
            settings_runtime: super::super::settings_runtime::RuntimeSettingsState::default(),
            prefer_default_output_config: AtomicBool::new(false),
            device_id: std::sync::atomic::AtomicI64::new(-1),
            volume: std::sync::atomic::AtomicU64::new(1_000_000),
            file_path: RwLock::new(None),
            cache_writes: parking_lot::RwLock::new(()),
            output: RwLock::new(None),
            current_track_path: RwLock::new(None),
            current_queue_entry_id: AtomicI64::new(NO_QUEUE_ENTRY_ID),
            repeat_mode: AtomicU8::new(RepeatMode::Off as u8),
            shuffle_mode: AtomicU8::new(ShuffleMode::Off as u8),
            track_metadata: RwLock::new(crate::decoder::TrackMetadata::default()),
            pending_metadata: RwLock::new(None),
            current_cached_loudness: RwLock::new(None),
            pending_cached_loudness: RwLock::new(None),
            #[cfg(test)]
            before_publish_hooks: parking_lot::Mutex::new(Vec::new()),
            streaming: StreamingState::new(),
            preload: GaplessPreloadState::new(),
            loading: LoadState::new(),
            output_runtime: OutputRuntimeState::new(),
            realtime_metrics: RealtimePlaybackMetrics::new(),
            diagnostics: PlaybackDiagnostics::new(),
            events: PlaybackEvents::new(),
            dsp: DspState::new(),
            retired: RetiredAudioState::new(),
        }
    }
}

// Streaming publication and callback-visible stream state.
impl StreamingState {
    fn new() -> Self {
        Self {
            spectrum_data: ArcSwap::new(Arc::new(super::super::spectrum::SpectrumFrame {
                sample_rate: 0,
                data: vec![0.0; super::super::spectrum::SPECTRUM_BINS],
            })),
            spectrum_wanted: AtomicBool::new(false),
            spectrum_requested_at: AtomicU64::new(0),
            windowed_session_rt: ArcSwapOption::empty(),
            windowed_streaming_enabled: AtomicBool::new(false),
            streaming_active: AtomicBool::new(false),
            streaming_decode_finished: AtomicBool::new(false),
        }
    }
}

// Preload state includes the generation-tagged claim and publication barriers.
impl GaplessPreloadState {
    fn new() -> Self {
        Self {
            windowed_pending_rt: ArcSwapOption::empty(),
            streaming_pending_ready: AtomicBool::new(false),
            streaming_swap_requested: AtomicBool::new(false),
            streaming_promote_requested: AtomicBool::new(false),
            streaming_promote_outcome: AtomicU64::new(OUTCOME_IDLE),
            streaming_promote_generation: AtomicU64::new(0),
            manual_promote_receipt: tokio::sync::watch::channel((0, OUTCOME_IDLE)).0,
            streaming_pending_total_frames: AtomicU64::new(0),
            streaming_pending_generation: AtomicU64::new(0),
            streaming_pending_abandon_generation: AtomicU64::new(0),
            streaming_pending_channels: AtomicU64::new(0),
            pending_total_frames: AtomicU64::new(0),
            pending_sample_rate: AtomicU64::new(44100),
            pending_channels: AtomicU64::new(2),
            pending_file_path: RwLock::new(None),
            pending_queue_entry_id: AtomicI64::new(NO_QUEUE_ENTRY_ID),
            needs_preload: AtomicBool::new(false),
            queue_preload_disabled: AtomicBool::new(false),
            dsp_reset_pending: AtomicBool::new(false),
            cancel_preload_signal: AtomicBool::new(false),
            pending_target_gain_db: std::sync::atomic::AtomicU64::new(0_f64.to_bits()),
            gapless_swap_pending: AtomicBool::new(false),
            gapless_swap_preload_generation: AtomicU64::new(0),
            gapless_published_generation: AtomicU64::new(0),
            preload_generation: AtomicU64::new(0),
            preload_inflight_generation: AtomicU64::new(0),
            preload_failed_load_generation: AtomicU64::new(u64::MAX),
            preload_failed_preload_generation: AtomicU64::new(0),
            preload_failed_entry_id: AtomicI64::new(NO_QUEUE_ENTRY_ID),
            preload_failure_entry: Mutex::new(None),
            preload_claim: AtomicU64::new(encode_preload_claim(0, PreloadClaimPhase::Idle)),
            preload_publication: parking_lot::Mutex::new(()),
        }
    }
}

// Loading and output runtime are separately published by the control thread.
impl LoadState {
    fn new() -> Self {
        Self {
            is_loading: AtomicBool::new(false),
            load_progress: AtomicU64::new(0),
            load_error: RwLock::new(None),
            load_generation: AtomicU64::new(0),
            load_publication: parking_lot::Mutex::new(()),
        }
    }
}

impl OutputRuntimeState {
    fn new() -> Self {
        Self {
            active_stream_source_sample_rate: AtomicU64::new(0),
            active_stream_output_sample_rate: AtomicU64::new(0),
            active_stream_source_channels: AtomicU64::new(0),
            active_stream_channels: AtomicU64::new(0),
            active_stream_device_id: std::sync::atomic::AtomicI64::new(-1),
            active_stream_exclusive_mode: AtomicBool::new(false),
            active_stream_requested_device_id: std::sync::atomic::AtomicI64::new(-1),
            active_stream_requested_exclusive_mode: AtomicBool::new(false),
            active_stream_prefer_default_output_config: AtomicBool::new(false),
            active_stream_running: AtomicBool::new(false),
            parked_output_stream_count: AtomicU64::new(0),
            parked_output_stream_release_count: AtomicU64::new(0),
            output_bits: std::sync::atomic::AtomicU32::new(24),
            resample_quality: AtomicU8::new(resample_quality_to_u8(ResampleQuality::default())),
        }
    }
}

// Callback counters are kept distinct from control-side diagnostics.
impl RealtimePlaybackMetrics {
    fn new() -> Self {
        Self {
            manual_next_promote_activated_count: AtomicU64::new(0),
            manual_next_promote_abandoned_count: AtomicU64::new(0),
            manual_next_promote_seen_count: AtomicU64::new(0),
            manual_next_promote_waiting_count: AtomicU64::new(0),
            output_callback_activity_count: AtomicU64::new(0),
            output_callback_after_play_ms: AtomicU64::new(0),
            output_callback_silenced_inactive_count: AtomicU64::new(0),
            output_callback_silenced_loading_count: AtomicU64::new(0),
            output_callback_silenced_stream_mismatch_count: AtomicU64::new(0),
            first_callback_after_play_ms: AtomicU64::new(0),
            first_position_advanced_ms: AtomicU64::new(0),
            playback_progress_generation: AtomicU64::new(0),
            audio_underrun_count: AtomicU64::new(0),
            dsp_stage_error_count: AtomicU64::new(0),
            audio_underrun_silence_frames: AtomicU64::new(0),
            streaming_output_shortfall_count: AtomicU64::new(0),
            streaming_output_shortfall_frames: AtomicU64::new(0),
            ws_spectrum_event_count: AtomicU64::new(0),
            ws_position_event_count: AtomicU64::new(0),
            retired_resource_drop_in_rt_count: AtomicU64::new(0),
        }
    }
}

impl PlaybackDiagnostics {
    fn new() -> Self {
        Self {
            manual_next_promote_requested_count: AtomicU64::new(0),
            manual_next_ready_count: AtomicU64::new(0),
            manual_next_unavailable_count: AtomicU64::new(0),
            streaming_first_chunk_ms: AtomicU64::new(0),
            streaming_ready_sent_ms: AtomicU64::new(0),
            streaming_ready_ms: AtomicU64::new(0),
            streaming_finished_ms: AtomicU64::new(0),
            load_error_count: AtomicU64::new(0),
            last_decode_duration_ms: AtomicU64::new(0),
            last_decode_input_frames: AtomicU64::new(0),
            last_decode_output_samples: AtomicU64::new(0),
            last_decode_chunk_count: AtomicU64::new(0),
            last_decode_throughput_frames_per_sec: AtomicU64::new(0),
            load_request_started_ms: AtomicU64::new(0),
            load_request_returned_ms: AtomicU64::new(0),
            decode_started_ms: AtomicU64::new(0),
            decode_finished_ms: AtomicU64::new(0),
            loudness_started_ms: AtomicU64::new(0),
            loudness_finished_ms: AtomicU64::new(0),
            background_loudness_started_ms: AtomicU64::new(0),
            background_loudness_finished_ms: AtomicU64::new(0),
            background_loudness_applied_ms: AtomicU64::new(0),
            load_complete_applied_ms: AtomicU64::new(0),
            output_prepare_started_ms: AtomicU64::new(0),
            output_prepare_finished_ms: AtomicU64::new(0),
            stream_build_started_ms: AtomicU64::new(0),
            stream_build_finished_ms: AtomicU64::new(0),
            stream_play_returned_ms: AtomicU64::new(0),
            stream_play_generation: AtomicU64::new(0),
            seek_phase_generation: AtomicU64::new(0),
            seek_revision: AtomicU64::new(0),
            seek_request_started_ms: AtomicU64::new(0),
            seek_request_returned_ms: AtomicU64::new(0),
            seek_generation_applied_ms: AtomicU64::new(0),
            seek_decoder_open_started_ms: AtomicU64::new(0),
            seek_decoder_open_finished_ms: AtomicU64::new(0),
            seek_decoder_seek_started_ms: AtomicU64::new(0),
            seek_decoder_seek_finished_ms: AtomicU64::new(0),
            seek_first_chunk_ms: AtomicU64::new(0),
            seek_ready_sent_ms: AtomicU64::new(0),
            seek_ready_ms: AtomicU64::new(0),
            seek_first_position_advanced_ms: AtomicU64::new(0),
            streaming_ready_play_requested_ms: AtomicU64::new(0),
            streaming_ready_play_completed_ms: AtomicU64::new(0),
            streaming_ready_play_start_playback_ms: AtomicU64::new(0),
            streaming_ready_play_skipped_ms: AtomicU64::new(0),
            audio_command_stop_received_ms: AtomicU64::new(0),
            audio_command_stop_completed_ms: AtomicU64::new(0),
            audio_command_stop_for_load_received_ms: AtomicU64::new(0),
            audio_command_stop_for_load_completed_ms: AtomicU64::new(0),
            audio_command_streaming_ready_received_ms: AtomicU64::new(0),
            audio_command_streaming_ready_completed_ms: AtomicU64::new(0),
            audio_command_ensure_progress_received_ms: AtomicU64::new(0),
            audio_command_ensure_progress_completed_ms: AtomicU64::new(0),
            playback_recovery_requested_ms: AtomicU64::new(0),
            playback_recovery_count: AtomicU64::new(0),
            audio_command_received_count: AtomicU64::new(0),
            audio_command_completed_count: AtomicU64::new(0),
            audio_command_last_received_code: AtomicU64::new(0),
            audio_command_last_completed_code: AtomicU64::new(0),
            output_negotiation_cache_hit_count: AtomicU64::new(0),
            output_negotiation_cache_miss_count: AtomicU64::new(0),
            decode_budget_rejection_count: AtomicU64::new(0),
        }
    }
}

// Small state groups retain their own initialization policy here as well.
impl PlaybackEvents {
    fn new() -> Self {
        Self {
            event_flags: std::sync::atomic::AtomicU32::new(0),
            playback_end_count: AtomicU64::new(0),
        }
    }
}

impl DspState {
    fn new() -> Self {
        Self {
            eq_type: RwLock::new("IIR".to_string()),
            noise_shaper_curve: RwLock::new(NoiseShaperCurve::Lipshitz5),
            dsp_needs_rebuild: AtomicBool::new(false),
            pending_dsp_chain: ArrayQueue::new(1),
        }
    }
}

impl RetiredAudioState {
    fn new() -> Self {
        Self {
            retired_resources: ArrayQueue::new(RETIRED_AUDIO_RESOURCE_CAPACITY),
            owner_retired_resources: ArrayQueue::new(OWNER_RETIREMENT_ALLOWANCE),
            callback_credits: Arc::new(AtomicUsize::new(0)),
            owner_credits: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl Default for SharedState {
    fn default() -> Self {
        Self::new()
    }
}
