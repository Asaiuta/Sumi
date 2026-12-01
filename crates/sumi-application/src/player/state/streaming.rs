use super::*;

impl SharedState {
    pub fn reset_streaming_state(&self) {
        self.reset_render_clock(
            self.playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed),
        );

        self.streaming
            .streaming_active
            .store(false, Ordering::Release);

        self.streaming
            .streaming_decode_finished
            .store(false, Ordering::Release);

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

    pub(crate) fn request_spectrum(&self) {
        self.streaming
            .spectrum_requested_at
            .store(playback_phase_time_ms(), Ordering::Release);

        self.streaming
            .spectrum_wanted
            .store(true, Ordering::Release);
    }
}
