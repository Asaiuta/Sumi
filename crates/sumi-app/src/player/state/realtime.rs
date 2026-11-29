use super::*;

impl SharedState {
    /// Record a DSP stage failure observed on the audio thread.
    ///
    ///
    ///
    /// The realtime callback cannot log, allocate, or propagate an error, so a
    ///
    /// failed rate change, reset, or process call is counted here and read by
    ///
    /// the diagnostics plane off the audio thread.
    pub fn mark_dsp_stage_error(&self) {
        self.realtime_metrics
            .dsp_stage_error_count
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn mark_streaming_output_shortfall(&self, silence_frames: u64) {
        self.realtime_metrics
            .streaming_output_shortfall_count
            .fetch_add(1, Ordering::Relaxed);

        self.realtime_metrics
            .streaming_output_shortfall_frames
            .fetch_add(silence_frames, Ordering::Relaxed);
    }

    pub fn mark_output_callback_activity(&self) {
        self.realtime_metrics
            .output_callback_activity_count
            .fetch_add(1, Ordering::Relaxed);

        if !self.current_generation_stream_play_returned()
            || self
                .realtime_metrics
                .output_callback_after_play_ms
                .load(Ordering::Relaxed)
                != 0
        {
            return;
        }

        let _ = self
            .realtime_metrics
            .output_callback_after_play_ms
            .compare_exchange(
                0,
                playback_phase_time_ms(),
                Ordering::AcqRel,
                Ordering::Acquire,
            );
    }

    pub fn mark_output_callback_silenced_inactive(&self) {
        self.realtime_metrics
            .output_callback_silenced_inactive_count
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn mark_output_callback_silenced_loading(&self) {
        self.realtime_metrics
            .output_callback_silenced_loading_count
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn mark_output_callback_silenced_stream_mismatch(&self) {
        self.realtime_metrics
            .output_callback_silenced_stream_mismatch_count
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn output_callback_observed_after_current_play(&self) -> bool {
        self.current_generation_stream_play_returned()
            && self
                .realtime_metrics
                .output_callback_after_play_ms
                .load(Ordering::Acquire)
                != 0
    }

    pub fn mark_first_callback_after_play(&self) {
        if !self.current_generation_stream_play_returned()
            || self
                .realtime_metrics
                .first_callback_after_play_ms
                .load(Ordering::Relaxed)
                != 0
        {
            return;
        }

        let _ = self
            .realtime_metrics
            .first_callback_after_play_ms
            .compare_exchange(
                0,
                playback_phase_time_ms(),
                Ordering::AcqRel,
                Ordering::Acquire,
            );

        self.mark_playback_progress_generation();
    }

    pub fn mark_first_position_advanced_after_play(&self) {
        if !self.current_generation_stream_play_returned() {
            return;
        }

        self.mark_seek_first_position_advanced();

        if self
            .realtime_metrics
            .first_position_advanced_ms
            .load(Ordering::Relaxed)
            != 0
        {
            return;
        }

        let _ = self
            .realtime_metrics
            .first_position_advanced_ms
            .compare_exchange(
                0,
                playback_phase_time_ms(),
                Ordering::AcqRel,
                Ordering::Acquire,
            );

        self.mark_playback_progress_generation();
    }

    fn mark_seek_first_position_advanced(&self) {
        let generation = self.loading.load_generation.load(Ordering::Acquire);

        if !self.is_seek_phase_generation(generation) {
            return;
        }

        let _ = self
            .diagnostics
            .seek_first_position_advanced_ms
            .compare_exchange(
                0,
                playback_phase_time_ms(),
                Ordering::AcqRel,
                Ordering::Acquire,
            );
    }

    fn current_generation_stream_play_returned(&self) -> bool {
        let generation = self.loading.load_generation.load(Ordering::Acquire);

        if generation == 0 {
            return false;
        }

        self.diagnostics
            .stream_play_generation
            .load(Ordering::Acquire)
            == generation
            && self
                .diagnostics
                .stream_play_returned_ms
                .load(Ordering::Acquire)
                != 0
    }

    fn mark_playback_progress_generation(&self) {
        let generation = self.loading.load_generation.load(Ordering::Acquire);

        if generation == 0 {
            return;
        }

        if self
            .realtime_metrics
            .playback_progress_generation
            .load(Ordering::Relaxed)
            != generation
        {
            self.realtime_metrics
                .playback_progress_generation
                .store(generation, Ordering::Release);
        }
    }
}
