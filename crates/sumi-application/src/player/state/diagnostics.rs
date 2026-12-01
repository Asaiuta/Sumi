use super::*;

impl SharedState {
    pub fn audio_underrun_count(&self) -> u64 {
        self.realtime_metrics
            .audio_underrun_count
            .load(Ordering::Acquire)
    }

    pub fn dsp_stage_error_count(&self) -> u64 {
        self.realtime_metrics
            .dsp_stage_error_count
            .load(Ordering::Acquire)
    }

    pub fn reset_load_phase_timestamps(&self) {
        self.reset_load_phase_timestamps_inner(true);
    }

    pub fn reset_load_phase_timestamps_for_seek(&self) {
        self.reset_load_phase_timestamps_inner(false);
    }

    fn reset_load_phase_timestamps_inner(&self, clear_seek_phase: bool) {
        if clear_seek_phase {
            self.clear_seek_phase_timestamps();
        }

        self.diagnostics
            .load_request_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);

        self.diagnostics
            .load_request_returned_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .decode_started_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .decode_finished_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .loudness_started_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .loudness_finished_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .background_loudness_started_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .background_loudness_finished_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .background_loudness_applied_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .load_complete_applied_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .output_prepare_started_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .output_prepare_finished_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .stream_build_started_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .stream_build_finished_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .stream_play_returned_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .stream_play_generation
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .streaming_ready_play_requested_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .streaming_ready_play_completed_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .streaming_ready_play_start_playback_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .streaming_ready_play_skipped_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .audio_command_ensure_progress_received_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .audio_command_ensure_progress_completed_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .playback_recovery_requested_ms
            .store(0, Ordering::Relaxed);

        self.realtime_metrics
            .first_callback_after_play_ms
            .store(0, Ordering::Relaxed);

        self.realtime_metrics
            .output_callback_after_play_ms
            .store(0, Ordering::Relaxed);

        self.realtime_metrics
            .first_position_advanced_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .streaming_first_chunk_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .streaming_ready_sent_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .streaming_ready_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .streaming_finished_ms
            .store(0, Ordering::Relaxed);
    }

    fn clear_seek_phase_timestamps(&self) {
        self.diagnostics
            .seek_phase_generation
            .store(0, Ordering::Release);

        self.diagnostics
            .seek_request_started_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .seek_request_returned_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .seek_generation_applied_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .seek_decoder_open_started_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .seek_decoder_open_finished_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .seek_decoder_seek_started_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .seek_decoder_seek_finished_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .seek_first_chunk_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .seek_ready_sent_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics.seek_ready_ms.store(0, Ordering::Relaxed);

        self.diagnostics
            .seek_first_position_advanced_ms
            .store(0, Ordering::Relaxed);
    }

    pub fn mark_load_request_returned(&self) {
        self.diagnostics
            .load_request_returned_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn reset_seek_phase_timestamps(&self) {
        self.clear_seek_phase_timestamps();

        self.diagnostics
            .seek_request_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_seek_request_returned(&self) {
        self.diagnostics
            .seek_request_returned_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_seek_generation_applied(&self, generation: u64) {
        self.diagnostics
            .seek_phase_generation
            .store(generation, Ordering::Release);

        self.diagnostics
            .seek_generation_applied_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn is_seek_phase_generation(&self, generation: u64) -> bool {
        generation != 0
            && self
                .diagnostics
                .seek_phase_generation
                .load(Ordering::Acquire)
                == generation
    }

    pub fn mark_seek_decoder_open_started(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            self.diagnostics
                .seek_decoder_open_started_ms
                .store(playback_phase_time_ms(), Ordering::Relaxed);
        }
    }

    pub fn mark_seek_decoder_open_finished(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            self.diagnostics
                .seek_decoder_open_finished_ms
                .store(playback_phase_time_ms(), Ordering::Relaxed);
        }
    }

    pub fn mark_seek_decoder_seek_started(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            self.diagnostics
                .seek_decoder_seek_started_ms
                .store(playback_phase_time_ms(), Ordering::Relaxed);
        }
    }

    pub fn mark_seek_decoder_seek_finished(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            self.diagnostics
                .seek_decoder_seek_finished_ms
                .store(playback_phase_time_ms(), Ordering::Relaxed);
        }
    }

    pub fn mark_seek_first_chunk(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            let _ = self.diagnostics.seek_first_chunk_ms.compare_exchange(
                0,
                playback_phase_time_ms(),
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }

    pub fn mark_seek_ready_sent(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            self.diagnostics
                .seek_ready_sent_ms
                .store(playback_phase_time_ms(), Ordering::Relaxed);
        }
    }

    pub fn mark_seek_ready(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            self.diagnostics
                .seek_ready_ms
                .store(playback_phase_time_ms(), Ordering::Relaxed);
        }
    }

    pub fn mark_decode_started(&self) {
        self.diagnostics
            .decode_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_decode_finished(&self) {
        self.diagnostics
            .decode_finished_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_streaming_first_chunk(&self) {
        let _ = self.diagnostics.streaming_first_chunk_ms.compare_exchange(
            0,
            playback_phase_time_ms(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    pub fn mark_streaming_ready_sent(&self) {
        self.diagnostics
            .streaming_ready_sent_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_streaming_ready(&self) {
        self.diagnostics
            .streaming_ready_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_streaming_finished(&self) {
        self.diagnostics
            .streaming_finished_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_loudness_started(&self) {
        self.diagnostics
            .loudness_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_loudness_finished(&self) {
        self.diagnostics
            .loudness_finished_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_background_loudness_started(&self) {
        self.diagnostics
            .background_loudness_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_background_loudness_finished(&self) {
        self.diagnostics
            .background_loudness_finished_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_background_loudness_applied(&self) {
        self.diagnostics
            .background_loudness_applied_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_load_complete_applied(&self) {
        self.diagnostics
            .load_complete_applied_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_output_prepare_started(&self) {
        self.diagnostics
            .output_prepare_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_output_prepare_finished(&self) {
        self.diagnostics
            .output_prepare_finished_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_stream_build_started(&self) {
        self.diagnostics
            .stream_build_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_stream_build_finished(&self) {
        self.diagnostics
            .stream_build_finished_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_stream_play_returned(&self) {
        self.realtime_metrics
            .first_callback_after_play_ms
            .store(0, Ordering::Relaxed);

        self.realtime_metrics
            .output_callback_after_play_ms
            .store(0, Ordering::Relaxed);

        self.realtime_metrics
            .first_position_advanced_ms
            .store(0, Ordering::Relaxed);

        self.diagnostics
            .stream_play_returned_ms
            .store(playback_phase_time_ms(), Ordering::Release);

        self.diagnostics.stream_play_generation.store(
            self.loading.load_generation.load(Ordering::Acquire),
            Ordering::Release,
        );
    }

    pub fn mark_streaming_ready_play_requested(&self) {
        self.diagnostics
            .streaming_ready_play_requested_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_streaming_ready_play_completed(&self) {
        self.diagnostics
            .streaming_ready_play_completed_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_streaming_ready_play_start_playback(&self) {
        self.diagnostics
            .streaming_ready_play_start_playback_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_streaming_ready_play_skipped(&self) {
        self.diagnostics
            .streaming_ready_play_skipped_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    fn mark_audio_command_received(&self, code: u64) {
        self.diagnostics
            .audio_command_received_count
            .fetch_add(1, Ordering::Relaxed);

        self.diagnostics
            .audio_command_last_received_code
            .store(code, Ordering::Relaxed);
    }

    fn mark_audio_command_completed(&self, code: u64) {
        self.diagnostics
            .audio_command_completed_count
            .fetch_add(1, Ordering::Relaxed);

        self.diagnostics
            .audio_command_last_completed_code
            .store(code, Ordering::Relaxed);
    }

    pub fn mark_audio_command_stop_received(&self) {
        self.mark_audio_command_received(AUDIO_COMMAND_CODE_STOP);

        self.diagnostics
            .audio_command_stop_received_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_stop_completed(&self) {
        self.mark_audio_command_completed(AUDIO_COMMAND_CODE_STOP);

        self.diagnostics
            .audio_command_stop_completed_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_stop_for_load_received(&self) {
        self.mark_audio_command_received(AUDIO_COMMAND_CODE_STOP_FOR_LOAD);

        self.diagnostics
            .audio_command_stop_for_load_received_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_stop_for_load_completed(&self) {
        self.mark_audio_command_completed(AUDIO_COMMAND_CODE_STOP_FOR_LOAD);

        self.diagnostics
            .audio_command_stop_for_load_completed_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_streaming_ready_received(&self) {
        self.mark_audio_command_received(AUDIO_COMMAND_CODE_STREAMING_LOAD_READY);

        self.diagnostics
            .audio_command_streaming_ready_received_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_streaming_ready_completed(&self) {
        self.mark_audio_command_completed(AUDIO_COMMAND_CODE_STREAMING_LOAD_READY);

        self.diagnostics
            .audio_command_streaming_ready_completed_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_ensure_progress_received(&self) {
        self.mark_audio_command_received(AUDIO_COMMAND_CODE_ENSURE_PLAYBACK_PROGRESS);

        self.diagnostics
            .audio_command_ensure_progress_received_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_ensure_progress_completed(&self) {
        self.mark_audio_command_completed(AUDIO_COMMAND_CODE_ENSURE_PLAYBACK_PROGRESS);

        self.diagnostics
            .audio_command_ensure_progress_completed_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_playback_recovery_requested(&self) {
        self.diagnostics
            .playback_recovery_count
            .fetch_add(1, Ordering::Relaxed);

        self.diagnostics
            .playback_recovery_requested_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }
}
