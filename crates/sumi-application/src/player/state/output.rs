use super::*;

impl SharedState {
    pub fn set_resample_quality(&self, quality: ResampleQuality) {
        self.output_runtime
            .resample_quality
            .store(resample_quality_to_u8(quality), Ordering::Release);
    }

    pub fn resample_quality(&self) -> ResampleQuality {
        resample_quality_from_u8(self.output_runtime.resample_quality.load(Ordering::Acquire))
    }

    pub fn mark_active_output_stream(
        &self,

        source_sample_rate: u32,

        output_sample_rate: u32,

        source_channels: usize,

        output_channels: usize,
    ) {
        self.mark_active_output_stream_with_settings(
            source_sample_rate,
            output_sample_rate,
            source_channels,
            output_channels,
            super::super::settings_runtime::OutputSettingsRequest {
                revision: 0,

                device_id: usize::try_from(self.device_id.load(Ordering::Relaxed)).ok(),

                exclusive_mode: self.exclusive_mode.load(Ordering::Relaxed),
            },
        );
    }

    pub(in crate::player) fn mark_active_output_stream_with_settings(
        &self,

        source_sample_rate: u32,

        output_sample_rate: u32,

        source_channels: usize,

        output_channels: usize,

        output_settings: super::super::settings_runtime::OutputSettingsRequest,
    ) {
        self.output_runtime
            .active_stream_source_sample_rate
            .store(u64::from(source_sample_rate), Ordering::Release);

        self.output_runtime
            .active_stream_output_sample_rate
            .store(u64::from(output_sample_rate), Ordering::Release);

        self.output_runtime
            .active_stream_source_channels
            .store(source_channels as u64, Ordering::Release);

        self.output_runtime
            .active_stream_channels
            .store(output_channels as u64, Ordering::Release);

        self.output_runtime.active_stream_device_id.store(
            output_settings.device_id.map(|id| id as i64).unwrap_or(-1),
            Ordering::Release,
        );

        self.output_runtime
            .active_stream_exclusive_mode
            .store(output_settings.exclusive_mode, Ordering::Release);

        self.accept_active_output_request(output_settings);

        self.output_runtime
            .active_stream_prefer_default_output_config
            .store(
                self.prefer_default_output_config.load(Ordering::Relaxed),
                Ordering::Release,
            );

        self.output_runtime
            .active_stream_running
            .store(true, Ordering::Release);
    }

    /// Bind an accepted fallback to the request that opened it. Actual device
    ///
    /// and mode remain in the output readback; later edits still invalidate it.
    pub(in crate::player) fn accept_active_output_request(
        &self,

        request: super::super::settings_runtime::OutputSettingsRequest,
    ) {
        self.output_runtime.active_stream_requested_device_id.store(
            request.device_id.map(|id| id as i64).unwrap_or(-1),
            Ordering::Release,
        );

        self.output_runtime
            .active_stream_requested_exclusive_mode
            .store(request.exclusive_mode, Ordering::Release);
    }

    /// Publish a complete accepted format on the output control thread.
    pub(crate) fn publish_output(&self, output: Option<OutputInfo>) {
        let mut current = self.output.write();

        if *current == output {
            return;
        }

        *current = output;

        drop(current);

        self.events
            .event_flags
            .fetch_or(EVENT_TRANSPORT_INVALIDATED, Ordering::Release);
    }

    pub fn clear_active_output_stream(&self) {
        self.publish_output(None);

        self.output_runtime
            .active_stream_source_sample_rate
            .store(0, Ordering::Release);

        self.output_runtime
            .active_stream_output_sample_rate
            .store(0, Ordering::Release);

        self.output_runtime
            .active_stream_source_channels
            .store(0, Ordering::Release);

        self.output_runtime
            .active_stream_channels
            .store(0, Ordering::Release);

        self.output_runtime
            .active_stream_device_id
            .store(-1, Ordering::Release);

        self.output_runtime
            .active_stream_exclusive_mode
            .store(false, Ordering::Release);

        self.output_runtime
            .active_stream_requested_device_id
            .store(-1, Ordering::Release);

        self.output_runtime
            .active_stream_requested_exclusive_mode
            .store(false, Ordering::Release);

        self.output_runtime
            .active_stream_prefer_default_output_config
            .store(false, Ordering::Release);

        self.output_runtime
            .active_stream_running
            .store(false, Ordering::Release);
    }

    pub fn publish_output_negotiation_counts(&self, hits: u64, misses: u64) {
        self.diagnostics
            .output_negotiation_cache_hit_count
            .store(hits, Ordering::Relaxed);

        self.diagnostics
            .output_negotiation_cache_miss_count
            .store(misses, Ordering::Relaxed);
    }

    pub fn set_parked_output_stream_count(&self, count: usize) {
        self.output_runtime
            .parked_output_stream_count
            .store(count as u64, Ordering::Release);
    }

    pub fn mark_parked_output_streams_released(&self, count: usize) {
        self.output_runtime
            .parked_output_stream_count
            .store(0, Ordering::Release);

        self.output_runtime
            .parked_output_stream_release_count
            .fetch_add(count as u64, Ordering::Relaxed);
    }

    pub fn mark_active_output_stream_running(&self) {
        self.output_runtime
            .active_stream_running
            .store(true, Ordering::Release);
    }

    pub fn mark_active_output_stream_paused(&self) {
        self.output_runtime
            .active_stream_running
            .store(false, Ordering::Release);
    }

    pub fn active_output_stream_matches_current(&self) -> bool {
        self.output_runtime
            .active_stream_source_sample_rate
            .load(Ordering::Acquire)
            == self.sample_rate.load(Ordering::Relaxed)
            && self
                .output_runtime
                .active_stream_source_channels
                .load(Ordering::Acquire)
                == self.channels.load(Ordering::Relaxed)
            && self
                .output_runtime
                .active_stream_requested_device_id
                .load(Ordering::Acquire)
                == self.device_id.load(Ordering::Relaxed)
            && self
                .output_runtime
                .active_stream_requested_exclusive_mode
                .load(Ordering::Acquire)
                == self.exclusive_mode.load(Ordering::Relaxed)
            && self
                .output_runtime
                .active_stream_prefer_default_output_config
                .load(Ordering::Acquire)
                == self.prefer_default_output_config.load(Ordering::Relaxed)
    }
}
