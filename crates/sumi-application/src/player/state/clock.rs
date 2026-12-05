use super::*;

impl SharedState {
    pub fn current_time_secs(&self) -> f64 {
        let sr = self.sample_rate.load(Ordering::Relaxed).max(1);
        let state = self.state.load();
        let pos = self.playback_clock.position();
        // A track loaded into a paused state has no callback to consume its
        // initial position. Keep the callback as the sole clock writer.
        if state == PlayerState::Paused {
            return self.playback_clock.pending_position().unwrap_or(pos) as f64 / sr as f64;
        }

        if state != PlayerState::Playing
            || (self.loading.is_loading.load(Ordering::Acquire)
                && !self.streaming.streaming_active.load(Ordering::Acquire))
        {
            return pos as f64 / sr as f64;
        }

        let Some((start_frame, end_frame, anchor_ms, rate)) = self.render_clock_snapshot() else {
            return pos as f64 / sr as f64;
        };

        let generation = self.loading.load_generation.load(Ordering::Acquire);

        if !self.is_seek_phase_generation(generation)
            || end_frame <= start_frame
            || pos < start_frame
        {
            return pos as f64 / sr as f64;
        }

        let elapsed_ms = playback_phase_time_ms().saturating_sub(anchor_ms);

        let elapsed_frames = (elapsed_ms as f64 * sr as f64 * rate / 1000.0) as u64;

        let display_frame = start_frame.saturating_add(elapsed_frames).min(end_frame);

        display_frame as f64 / sr as f64
    }

    #[inline]
    pub fn position_frames(&self) -> u64 {
        self.playback_clock.position()
    }

    pub fn duration_secs(&self) -> f64 {
        let total = self.total_frames.load(Ordering::Relaxed);

        let sr = self.sample_rate.load(Ordering::Relaxed).max(1);

        total as f64 / sr as f64
    }

    pub fn reset_render_clock(&self, frame: u64) {
        self.publish_render_clock(frame, frame, 0, false);
    }

    pub fn mark_render_clock_span(&self, start_frame: u64, end_frame: u64) {
        if end_frame <= start_frame {
            return;
        }

        self.publish_render_clock(start_frame, end_frame, playback_phase_time_ms(), true);
    }

    pub(super) fn publish_render_clock(
        &self,
        start_frame: u64,
        end_frame: u64,
        anchor_ms: u64,
        valid: bool,
    ) {
        self.playback_clock
            .render
            .render_clock_sequence
            .fetch_add(1, Ordering::AcqRel);

        self.playback_clock
            .render
            .render_clock_rate
            .store(self.stretch.rate().to_bits(), Ordering::Relaxed);

        self.playback_clock
            .render
            .render_clock_start_frame
            .store(start_frame, Ordering::Relaxed);

        self.playback_clock
            .render
            .render_clock_end_frame
            .store(end_frame, Ordering::Relaxed);

        self.playback_clock
            .render
            .render_clock_anchor_ms
            .store(anchor_ms, Ordering::Relaxed);

        self.playback_clock
            .render
            .render_clock_valid
            .store(valid, Ordering::Relaxed);

        self.playback_clock
            .render
            .render_clock_sequence
            .fetch_add(1, Ordering::Release);
    }

    pub(super) fn render_clock_snapshot(&self) -> Option<(u64, u64, u64, f64)> {
        for _ in 0..4 {
            let before = self
                .playback_clock
                .render
                .render_clock_sequence
                .load(Ordering::Acquire);

            if before & 1 != 0 {
                std::hint::spin_loop();

                continue;
            }

            let start_frame = self
                .playback_clock
                .render
                .render_clock_start_frame
                .load(Ordering::Relaxed);

            let end_frame = self
                .playback_clock
                .render
                .render_clock_end_frame
                .load(Ordering::Relaxed);

            let anchor_ms = self
                .playback_clock
                .render
                .render_clock_anchor_ms
                .load(Ordering::Relaxed);

            let valid = self
                .playback_clock
                .render
                .render_clock_valid
                .load(Ordering::Relaxed);

            let rate = f64::from_bits(
                self.playback_clock
                    .render
                    .render_clock_rate
                    .load(Ordering::Relaxed),
            );

            let after = self
                .playback_clock
                .render
                .render_clock_sequence
                .load(Ordering::Acquire);

            if before == after {
                return valid.then_some((start_frame, end_frame, anchor_ms, rate));
            }
        }

        None
    }

    /// Mark a gapless track boundary without publishing a control seek.
    ///
    /// The callback advances the shared seek epoch so delayed render spans from
    /// the previous track are invalidated. It snapshots the latest stable
    /// control request before the boundary. A request published after that
    /// snapshot remains pending and takes precedence over the new track's zero
    /// position.
    pub(crate) fn begin_gapless_track(&self, after_request: impl FnOnce()) -> u64 {
        let request_generation = self.playback_clock.seek_request_snapshot().map_or_else(
            || {
                self.playback_clock
                    .callback
                    .seek_slot_consumed_request_generation
                    .load(Ordering::Acquire)
            },
            |(generation, _, _, _)| generation,
        );
        let serial = self.playback_clock.advance_seek_epoch();

        after_request();

        self.playback_clock
            .callback
            .seek_slot_consumed_request_generation
            .store(request_generation, Ordering::Release);

        self.playback_clock
            .callback
            .seek_slot_consumed_serial
            .store(serial, Ordering::Release);

        let latest_request_generation = self
            .playback_clock
            .seek_request_snapshot()
            .map(|(generation, _, _, _)| generation);
        if latest_request_generation != Some(request_generation) {
            self.playback_clock.publish_latest_seek_position();
            return serial;
        }

        if self
            .playback_clock
            .publish_callback_position_after_precheck(0, serial, || {})
        {
            self.reset_render_clock(0);
        }

        serial
    }

    pub fn request_seek_to_frame(&self, target_frame: u64) {
        self.playback_clock.request_seek(target_frame);

        self.reset_render_clock(target_frame);
    }
}
