//! Configuration setters/getters for resampling, cache, IR convolution,
//! gapless queue, and output bit depth / loudness mode introspection.
//!
//! These methods only touch fields and channels already owned by the player;
//! grouping them here keeps `mod.rs` focused on the core lifecycle (new,
//! load, transport, Drop) while keeping the public API surface unchanged.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::{AudioCommand, AudioPlayer, GaplessManager};
use crate::config::{EngineSettings, EngineSettingsUpdate};
use crate::player::state::{
    PlayerState, SharedState, EVENT_NEEDS_PRELOAD_RESET, EVENT_PLAYBACK_STARTED,
    EVENT_TRACK_CHANGED,
};
use crate::processor::AtomicLoudnessState;

impl AudioPlayer {
    pub fn get_target_sample_rate(&self) -> Option<u32> {
        self.config.target_samplerate
    }

    pub fn set_target_sample_rate(&mut self, sample_rate: Option<u32>) {
        self.config.target_samplerate = sample_rate;
    }

    /// Get resample quality as string
    pub fn get_resample_quality(&self) -> String {
        crate::config::resample_quality_to_string(self.config.resample_quality)
    }

    /// Get use_cache setting
    pub fn get_use_cache(&self) -> bool {
        self.config.use_cache
    }

    /// Get preemptive_resample setting
    pub fn get_preemptive_resample(&self) -> bool {
        self.config.preemptive_resample
    }

    /// Set resample quality
    pub fn set_resample_quality(&mut self, quality: crate::config::ResampleQuality) {
        self.config.resample_quality = quality;
        self.shared_state.set_resample_quality(quality);
        log::info!("Resample quality set to: {:?}", quality);
    }

    /// Toggle the persistent resample cache.
    ///
    /// The cache only exists inside the legacy whole-track decode path, so an
    /// enabled cache is skipped for tracks that stream (see
    /// `should_use_streaming_first_buffer`). It never forces a track back onto
    /// the whole-track path.
    pub fn set_use_cache(&mut self, enabled: bool) {
        self.config.use_cache = enabled;
        log::info!(
            "Resample cache {}",
            if enabled { "enabled" } else { "disabled" }
        );
    }

    /// Set preemptive_resample setting
    pub fn set_preemptive_resample(&mut self, enabled: bool) {
        self.config.preemptive_resample = enabled;
        self.shared_state
            .prefer_default_output_config
            .store(!enabled, Ordering::Relaxed);
        log::info!(
            "Preemptive resample {}",
            if enabled { "enabled" } else { "disabled" }
        );
    }

    pub fn set_streaming_first_buffer(&mut self, enabled: bool) {
        self.config.streaming_first_buffer = enabled;
    }

    pub fn set_streaming_pcm_window_limit_mib(&mut self, limit_mib: u64) {
        self.config.streaming_pcm_window_limit_mib = limit_mib;
    }

    pub fn set_use_next_prefetch(&mut self, enabled: bool) {
        self.config.use_next_prefetch = enabled;
    }

    pub fn set_exclusive_mode(&mut self, enabled: bool) {
        self.exclusive_mode = enabled;
        self.config.exclusive_mode = enabled;
        self.shared_state
            .settings_runtime
            .output_requested
            .write()
            .exclusive_mode = enabled;
        self.shared_state
            .exclusive_mode
            .store(enabled, Ordering::Relaxed);
    }

    pub fn set_dither_enabled(&mut self, enabled: bool) {
        self.dither_enabled = enabled;
        self.config.dither.enabled = enabled;
        self.lockfree_noise_shaper_params.set_enabled(enabled);
    }

    pub fn synchronize_engine_settings(&mut self, settings: &EngineSettings) -> Result<(), String> {
        self.set_volume(settings.volume as f64);
        self.select_device(settings.device_id)?;
        self.set_exclusive_mode(settings.exclusive_mode);
        self.apply_eq_configuration(settings)?;
        self.set_dither_enabled(settings.dither.enabled);
        self.set_output_bits(settings.output_bits);
        self.set_noise_shaper_curve(settings.dither.noise_shaper_curve)?;
        self.set_loudness_enabled(settings.loudness.enabled);
        self.set_target_lufs(settings.loudness.target_lufs);
        self.set_preamp_gain(settings.dynamic_loudness.pre_gain_db);
        self.set_normalization_mode(settings.loudness.mode);

        self.lockfree_saturation_params
            .set_sat_type(settings.saturation.sat_type.into());
        self.lockfree_saturation_params
            .set_quality(settings.saturation.quality.into());
        self.lockfree_saturation_params
            .set_drive(settings.saturation.drive);
        self.lockfree_saturation_params
            .set_threshold(settings.saturation.threshold);
        self.lockfree_saturation_params
            .set_mix(settings.saturation.mix);
        self.lockfree_saturation_params
            .set_input_gain(settings.saturation.input_gain_db);
        self.lockfree_saturation_params
            .set_output_gain(settings.saturation.output_gain_db);
        self.lockfree_saturation_params
            .set_enabled(settings.saturation.enabled);

        self.set_crossfeed_enabled(settings.crossfeed.enabled);
        self.set_crossfeed_mix(settings.crossfeed.mix);
        self.set_dynamic_loudness_enabled(settings.dynamic_loudness.enabled);
        self.set_dynamic_loudness_strength(settings.dynamic_loudness.strength);

        self.set_target_sample_rate(settings.target_samplerate);
        self.set_resample_quality(settings.resample_quality);
        self.set_use_cache(settings.use_cache);
        self.set_preemptive_resample(settings.preemptive_resample);
        self.set_streaming_first_buffer(settings.streaming_first_buffer);
        self.set_streaming_pcm_window_limit_mib(settings.streaming_pcm_window_limit_mib);
        self.set_use_next_prefetch(settings.use_next_prefetch);
        self.config = settings.clone();
        self.publish_settings_revision(self.settings_revision, false, true);
        Ok(())
    }

    pub fn apply_engine_settings_update(
        &mut self,
        update: &EngineSettingsUpdate,
        desired: &EngineSettings,
    ) -> Result<(), String> {
        if update.device_id.is_some() {
            self.select_device(desired.device_id)?;
        }
        if update.exclusive_mode.is_some() {
            self.set_exclusive_mode(desired.exclusive_mode);
        }
        if update.volume.is_some() {
            self.set_volume(desired.volume as f64);
        }
        if update.eq_type.is_some()
            || update.eq_bands.is_some()
            || update.fir_taps.is_some()
            || update.eq_enabled.is_some()
            || update.eq_preamp_db.is_some()
        {
            self.apply_eq_configuration(desired)?;
        }
        if update.dither_enabled.is_some() {
            self.set_dither_enabled(desired.dither.enabled);
        }
        if update.output_bits.is_some() {
            self.set_output_bits(desired.output_bits);
        }
        if update.noise_shaper_curve.is_some() {
            self.set_noise_shaper_curve(desired.dither.noise_shaper_curve)?;
        }
        if update.loudness_enabled.is_some() {
            self.set_loudness_enabled(desired.loudness.enabled);
        }
        if update.target_lufs.is_some() {
            self.set_target_lufs(desired.loudness.target_lufs);
        }
        if update.preamp_db.is_some() {
            self.set_preamp_gain(desired.dynamic_loudness.pre_gain_db);
        }
        if update.loudness_mode.is_some() {
            self.set_normalization_mode(desired.loudness.mode);
        }
        if update.saturation_enabled.is_some() {
            self.set_saturation_enabled(desired.saturation.enabled);
        }
        if update.saturation_drive.is_some() {
            self.set_saturation_drive(desired.saturation.drive);
        }
        if update.saturation_mix.is_some() {
            self.set_saturation_mix(desired.saturation.mix);
        }
        if update.crossfeed_enabled.is_some() {
            self.set_crossfeed_enabled(desired.crossfeed.enabled);
        }
        if update.crossfeed_mix.is_some() {
            self.set_crossfeed_mix(desired.crossfeed.mix);
        }
        if update.dynamic_loudness_enabled.is_some() {
            self.set_dynamic_loudness_enabled(desired.dynamic_loudness.enabled);
        }
        if update.dynamic_loudness_strength.is_some() {
            self.set_dynamic_loudness_strength(desired.dynamic_loudness.strength);
        }
        if update.target_samplerate.is_some() {
            self.set_target_sample_rate(desired.target_samplerate);
        }
        if update.resample_quality.is_some() {
            self.set_resample_quality(desired.resample_quality);
        }
        if update.use_cache.is_some() {
            self.set_use_cache(desired.use_cache);
        }
        if update.preemptive_resample.is_some() {
            self.set_preemptive_resample(desired.preemptive_resample);
        }
        if update.streaming_first_buffer.is_some() {
            self.set_streaming_first_buffer(desired.streaming_first_buffer);
        }
        if update.streaming_pcm_window_limit_mib.is_some() {
            self.set_streaming_pcm_window_limit_mib(desired.streaming_pcm_window_limit_mib);
        }
        if update.use_next_prefetch.is_some() {
            self.set_use_next_prefetch(desired.use_next_prefetch);
        }
        self.config = desired.clone();
        Ok(())
    }

    pub fn apply_eq_settings(&mut self, settings: &EngineSettings) -> Result<(), String> {
        self.apply_eq_configuration(settings)?;
        self.config.eq_type = settings.eq_type.clone();
        self.config.eq_enabled = settings.eq_enabled;
        self.config.eq_preamp_db = settings.eq_preamp_db;
        self.config.eq_bands = settings.eq_bands.clone();
        self.config.fir_taps = settings.fir_taps;
        Ok(())
    }

    fn apply_eq_configuration(&mut self, settings: &EngineSettings) -> Result<(), String> {
        self.apply_eq_runtime_configuration(settings)
    }

    pub(crate) fn install_ir(
        &mut self,
        path: String,
        ir_data: Vec<f64>,
        channels: usize,
    ) -> Result<(), String> {
        self.cmd_tx
            .send(AudioCommand::SetExternalIrConvolver { ir_data, channels })
            .map_err(|e| format!("Failed to send IR command to audio thread: {}", e))?;

        self.ir_loaded = true;
        log::info!("IR loaded and activated: '{}'", path);
        self.ir_path = Some(path);
        Ok(())
    }

    pub fn unload_ir(&mut self) {
        if let Err(e) = self.cmd_tx.send(AudioCommand::ClearExternalIrConvolver) {
            log::warn!("Failed to send ClearExternalIrConvolver command: {}", e);
        }
        self.ir_loaded = false;
        self.ir_path = None;
        log::info!("IR unloaded");
    }

    pub fn is_ir_loaded(&self) -> bool {
        self.ir_loaded
    }

    pub fn queue_next(&self, path: &str) -> Result<(), String> {
        self.queue_next_with_source_access(path, &super::MediaSourceAccess::public_only(), None)
    }

    pub(crate) fn queue_next_with_source_access(
        &self,
        path: &str,
        source_access: &super::MediaSourceAccess,
        pending_queue_entry_id: Option<i64>,
    ) -> Result<(), String> {
        self.queue_next_with_source_identity_and_range(
            path,
            path,
            source_access,
            None,
            pending_queue_entry_id,
        )
    }

    pub(crate) fn queue_next_with_source_identity_and_range(
        &self,
        path: &str,
        identity_path: &str,
        source_access: &super::MediaSourceAccess,
        frame_range_ticks: Option<(u64, Option<u64>)>,
        pending_queue_entry_id: Option<i64>,
    ) -> Result<(), String> {
        if !self.can_preload_next_track() {
            return Err("Preload disabled or awaiting a fresh load for audio settings".to_string());
        }
        // Streaming-v2 playback: preload through a second windowed session
        // (gapless pending swap) instead of the legacy full-buffer decode.
        if self.config.streaming_first_buffer
            && self
                .shared_state
                .streaming_v2_enabled
                .load(Ordering::Acquire)
        {
            return self.queue_next_streaming_v2(
                path,
                identity_path,
                source_access.clone(),
                frame_range_ticks,
                pending_queue_entry_id,
            );
        }
        let mode = self.config.loudness.mode;
        GaplessManager::queue_next(
            &self.workers,
            &self.shared_state,
            &self.loudness_normalizer,
            &self.config,
            super::gapless::PreloadRequest {
                path,
                identity_path,
                frame_range_ticks,
                source_access: source_access.clone(),
                pending_queue_entry_id,
                loudness_enabled: self.loudness_enabled,
                normalization_mode: mode,
                loudness_db: self.loudness_db.clone(),
            },
        )
    }

    /// Gapless preload for the streaming-v2 engine: opens the next track as a
    /// windowed session at the current output format and hands it to the audio
    /// thread as the pending swap target (consumed at the current track's EOF).
    fn queue_next_streaming_v2(
        &self,
        path: &str,
        identity_path: &str,
        source_access: super::MediaSourceAccess,
        frame_range_ticks: Option<(u64, Option<u64>)>,
        pending_queue_entry_id: Option<i64>,
    ) -> Result<(), String> {
        if self
            .shared_state
            .streaming_pending_ready
            .load(Ordering::Acquire)
        {
            return Err("Gapless(v2) preload is already ready for another request".to_string());
        }
        let reservation = self.workers.reserve(super::workers::Kind::Preload)?;
        let cancel = reservation.cancellation();
        let path = path.to_string();
        let identity_path = identity_path.to_string();
        let generation = self.shared_state.load_generation.load(Ordering::Acquire);
        let preload_generation = self
            .shared_state
            .begin_preload(identity_path.clone(), pending_queue_entry_id)?;
        let config = self.config.clone();
        let cmd_tx = self.cmd_tx.clone();
        let shared_state = Arc::clone(&self.shared_state);
        // Hand the upcoming track path + metadata to the gapless chain early —
        // the same slots legacy preload uses; the WS coordinator publishes them
        // when the callback fires EVENT_TRACK_CHANGED at the swap. The lofty
        // parse is blocking file I/O, so it runs inside the preload thread.
        // Force the preload session to the active output format (the callback
        // does not channel-resample on swap; it only switches `channels`).
        let active_sample_rate = self.shared_state.sample_rate.load(Ordering::Acquire) as u32;
        let active_channels = self.shared_state.channels.load(Ordering::Acquire).max(1) as usize;
        reservation.spawn(move || {
            use crate::player::streaming::source::{StreamFetchPolicy, StreamSourceFactory};
            log::info!("Gapless preload(v2) started: {}", path);
            let open_request = crate::player::streaming::source::OpenRequest {
                generation,
                intent: crate::player::streaming::source::StreamOpenIntent::GaplessPreload,
                path: std::path::Path::new(&path),
                cancel: crate::decoder::DecodeCancelToken::from_flag(Arc::clone(&cancel)),
                source_access: &source_access,
                expected_identity: None,
                fetch_policy: if super::is_remote_http_path(&path) {
                    StreamFetchPolicy::AllowRemote
                } else {
                    StreamFetchPolicy::LocalOnly
                },
            };
            let result = if super::is_remote_http_path(&path) {
                crate::player::streaming::source::RemoteHttpSourceFactory.open(open_request)
            } else {
                crate::player::streaming::source::LocalFileSourceFactory.open(open_request)
            }
            .map_err(|error| error.to_string());
            let opened = match result {
                Ok(opened) => opened,
                Err(error) => {
                    clear_failed_streaming_v2_preload(
                        &shared_state,
                        generation,
                        preload_generation,
                        &identity_path,
                        pending_queue_entry_id,
                    );
                    log::warn!("Gapless preload(v2) open failed: {}", error);
                    return;
                }
            };
            let capacity_bytes = usize::try_from(config.streaming_pcm_window_limit_mib)
                .ok()
                .and_then(|mib| mib.checked_mul(1024 * 1024))
                .unwrap_or(64 * 1024 * 1024);
            // Publish basic metadata for the upcoming track so the WS gapless
            // chain can hand over title/artist instead of leaving stale data.
            let mut preload_metadata = crate::decoder::TrackMetadata::default();
            if let Some(lofty) = crate::metadata::extract_lofty_metadata(&path) {
                crate::metadata::merge_lofty_into(&mut preload_metadata, &lofty);
            }
            if cancel.load(Ordering::Acquire)
                || shared_state.preload_generation.load(Ordering::Acquire) != preload_generation
            {
                return;
            }
            let session = match crate::player::streaming::session::PersistentStreamingSession::
                start_local_with_capacity_and_range(
                    opened,
                    capacity_bytes,
                    crate::player::streaming::session::LocalSessionConfig {
                        target_output_sample_rate: Some(active_sample_rate),
                        epoch: 1,
                        origin_frame: 0,
                        phase_response: config.phase_response,
                        resample_quality: config.resample_quality,
                        window_owner: crate::player::streaming::memory::DecodedMemoryOwner::PendingPlayback,
                    },
                    frame_range_ticks,
                )
            {
                Ok(session) => session,
                Err(error) => {
                    clear_failed_streaming_v2_preload(
                        &shared_state,
                        generation,
                        preload_generation,
                        &identity_path,
                        pending_queue_entry_id,
                    );
                    log::warn!("Gapless preload(v2) session failed: {}", error);
                    return;
                }
            };
            if session.channels != active_channels {
                clear_failed_streaming_v2_preload(
                    &shared_state,
                    generation,
                    preload_generation,
                    &identity_path,
                    pending_queue_entry_id,
                );
                log::warn!(
                    "Gapless preload(v2) channel mismatch (pending {} vs active {}), dropping preload",
                    session.channels,
                    active_channels
                );
                return;
            }
            if cancel.load(Ordering::Acquire)
                || shared_state.preload_generation.load(Ordering::Acquire) != preload_generation
                || shared_state.cancel_preload_signal.load(Ordering::Acquire)
            {
                log::debug!("Gapless preload(v2) cancelled before install: {}", path);
                return;
            }
            log::info!(
                "Gapless preload(v2) installed: {} (gen {})",
                path,
                generation
            );
            if let Err(error) = cmd_tx.send(AudioCommand::InstallPendingStreamingV2Session {
                generation,
                preload_generation,
                metadata: preload_metadata,
                session: Box::new(session),
            }) {
                clear_failed_streaming_v2_preload(
                    &shared_state,
                    generation,
                    preload_generation,
                    &identity_path,
                    pending_queue_entry_id,
                );
                log::warn!("Gapless preload(v2) install failed: {}", error);
            }
        })?;
        Ok(())
    }

    pub fn cancel_preload(&self) {
        self.workers.cancel(super::workers::Kind::Preload);
        GaplessManager::cancel_preload(&self.shared_state);
        // Streaming-v2 playback keeps its preload as a second windowed session;
        // drop it alongside the legacy path.
        let _ = self
            .cmd_tx
            .send(AudioCommand::CancelPendingStreamingV2Session);
    }

    /// Promote a preloaded gapless buffer for a manual next-track action.
    ///
    /// Natural gapless transitions happen inside the audio callback at EOF.
    /// Manual queue next needs the same prepared buffer immediately, but only
    /// when playback is active and the pending buffer exactly matches the
    /// requested queue entry. Other cases return `Ok(false)` so callers can
    /// fall back to the normal load path.
    pub fn promote_pending_if_matching(
        &mut self,
        expected_path: &str,
        expected_queue_entry_id: Option<i64>,
    ) -> Result<bool, String> {
        if !self.can_preload_next_track() {
            return Ok(false);
        }
        let loudness_state = self.loudness_normalizer.lock().atomic_state();
        promote_pending_buffer_if_matching(
            &self.shared_state,
            &loudness_state,
            expected_path,
            expected_queue_entry_id,
        )
    }

    /// Set output bit depth for NoiseShaper
    pub fn set_output_bits(&mut self, bits: u32) {
        let clamped = bits.clamp(8, 32);
        self.config.output_bits = clamped;
        self.lockfree_noise_shaper_params.set_bits(clamped);
        self.shared_state
            .output_bits
            .store(clamped, Ordering::Relaxed);
        log::info!("Output bit depth set to {} bits", clamped);
    }

    /// Get output bit depth
    pub fn get_output_bits(&self) -> u32 {
        self.shared_state.output_bits.load(Ordering::Relaxed)
    }

    /// Get normalization mode
    pub fn get_normalization_mode(&self) -> crate::config::NormalizationMode {
        self.config.loudness.mode
    }

    /// Get target LUFS
    pub fn get_target_lufs(&self) -> f64 {
        self.config.loudness.target_lufs
    }
}

fn comparable_media_path(value: &str) -> String {
    strip_extended_windows_path_prefix(value)
        .replace('\\', "/")
        .to_lowercase()
}

fn strip_extended_windows_path_prefix(value: &str) -> &str {
    value
        .strip_prefix(r"\\?\UNC\")
        .map(strip_leading_path_separator)
        .or_else(|| {
            value
                .strip_prefix("//?/UNC/")
                .map(strip_leading_path_separator)
        })
        .or_else(|| value.strip_prefix(r"\\?\"))
        .or_else(|| value.strip_prefix("//?/"))
        .unwrap_or(value)
}

fn strip_leading_path_separator(value: &str) -> &str {
    value
        .strip_prefix('\\')
        .or_else(|| value.strip_prefix('/'))
        .unwrap_or(value)
}

fn pending_path_matches(pending: &str, expected: &str) -> bool {
    comparable_media_path(pending) == comparable_media_path(expected)
}

fn clear_failed_streaming_v2_preload(
    shared: &SharedState,
    load_generation: u64,
    preload_generation: u64,
    path: &str,
    pending_queue_entry_id: Option<i64>,
) -> bool {
    let Some(_publication) = shared.lock_preload_publication(preload_generation) else {
        return false;
    };
    if shared.preload_generation.load(Ordering::Acquire) != preload_generation {
        return false;
    }
    if shared.load_generation.load(Ordering::Acquire) != load_generation {
        return false;
    }
    if !shared.clear_pending_preload_if_matches(path, pending_queue_entry_id) {
        return false;
    }
    *shared.pending_metadata.write() = None;
    *shared.pending_cached_loudness.write() = None;
    shared.report_preload_failure_locked(
        load_generation,
        preload_generation,
        pending_queue_entry_id,
    );
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingPromotionReadiness {
    Ready,
    Waiting,
    Mismatch,
    Unavailable,
}

pub(crate) fn pending_promotion_readiness(
    shared: &SharedState,
    expected_path: &str,
    expected_queue_entry_id: Option<i64>,
) -> PendingPromotionReadiness {
    if shared.state.load() != PlayerState::Playing || shared.is_loading.load(Ordering::Acquire) {
        return PendingPromotionReadiness::Unavailable;
    }

    let Some(pending_path) = shared.pending_file_path.read().clone() else {
        return PendingPromotionReadiness::Unavailable;
    };
    if !pending_path_matches(&pending_path, expected_path) {
        return PendingPromotionReadiness::Mismatch;
    }
    if shared.pending_queue_entry_id() != expected_queue_entry_id {
        return PendingPromotionReadiness::Mismatch;
    }

    // Two engines can serve a manual next. The legacy full-buffer preload sets
    // `pending_ready`; the windowed v2 preload sets `streaming_pending_ready`
    // and never touches `pending_ready`. Checking only the first made a fully
    // ready v2 preload look like "still decoding", so every manual next inside
    // the last five seconds burned the whole wait budget and then loaded cold.
    current_preload_readiness(shared)
}

pub(crate) fn current_preload_readiness(shared: &SharedState) -> PendingPromotionReadiness {
    if shared.pending_ready.load(Ordering::Acquire) {
        return PendingPromotionReadiness::Ready;
    }
    match windowed_preload_readiness(shared) {
        WindowedReadiness::Renderable => PendingPromotionReadiness::Ready,
        WindowedReadiness::Decoding => PendingPromotionReadiness::Waiting,
        WindowedReadiness::Absent => {
            if shared.cancel_preload_signal.load(Ordering::Acquire) {
                PendingPromotionReadiness::Unavailable
            } else {
                PendingPromotionReadiness::Waiting
            }
        }
    }
}

enum WindowedReadiness {
    Renderable,
    Decoding,
    Absent,
}

/// Mirror exactly what `try_activate_pending_v2` accepts.
///
/// `streaming_pending_ready` is published when the pending slot is installed,
/// which happens before its producer has a renderable window. Reporting that as
/// ready made the caller stop waiting and then watch the swap decline with
/// `Waiting` — a ready flag, a full budget spent, and a cold load anyway. Any
/// divergence between this predicate and the swap's own checks reintroduces
/// that gap, so the two must be changed together.
fn windowed_preload_readiness(shared: &SharedState) -> WindowedReadiness {
    use crate::player::streaming::rt_view::StreamingDecodeState;
    if !shared.streaming_pending_ready.load(Ordering::Acquire) {
        return WindowedReadiness::Absent;
    }
    let Some(rt) = shared.streaming_pending_v2_rt.load_full() else {
        return WindowedReadiness::Absent;
    };
    if shared.streaming_pending_generation.load(Ordering::Acquire)
        != shared.load_generation.load(Ordering::Acquire)
    {
        return WindowedReadiness::Absent;
    }
    // The window engine renders at the source channel/rate and does not resample
    // on swap, so a preload for a different format cannot be promoted at all. It
    // is not "almost ready": claiming otherwise makes every format change pay the
    // promote handshake before loading cold anyway.
    let pending_channels = shared.streaming_pending_channels.load(Ordering::Acquire);
    let current_channels = shared.channels.load(Ordering::Acquire);
    if pending_channels != 0 && pending_channels != current_channels {
        return WindowedReadiness::Absent;
    }
    match rt.producer().decode_state {
        StreamingDecodeState::Ready | StreamingDecodeState::EndOfStream => {
            WindowedReadiness::Renderable
        }
        StreamingDecodeState::Loading | StreamingDecodeState::Inactive => {
            WindowedReadiness::Decoding
        }
        StreamingDecodeState::Failed => WindowedReadiness::Absent,
    }
}

fn promote_pending_buffer_if_matching(
    shared: &Arc<SharedState>,
    loudness_state: &AtomicLoudnessState,
    expected_path: &str,
    expected_queue_entry_id: Option<i64>,
) -> Result<bool, String> {
    let _publication = shared.preload_publication.lock();
    if pending_promotion_readiness(shared, expected_path, expected_queue_entry_id)
        != PendingPromotionReadiness::Ready
    {
        return Ok(false);
    }

    let pending_path = shared
        .pending_file_path
        .read()
        .clone()
        .ok_or_else(|| "Pending preload path disappeared before promotion".to_string())?;

    let pending_sample_rate = shared.pending_sample_rate.load(Ordering::Relaxed);
    let pending_channels = shared.pending_channels.load(Ordering::Relaxed);
    let current_sample_rate = shared.sample_rate.load(Ordering::Relaxed);
    let current_channels = shared.channels.load(Ordering::Relaxed);
    if pending_sample_rate != current_sample_rate || pending_channels != current_channels {
        log::info!(
            "Pending preload format mismatch for manual next: pending={}Hz/{}ch current={}Hz/{}ch",
            pending_sample_rate,
            pending_channels,
            current_sample_rate,
            current_channels
        );
        return Ok(false);
    }

    // Only a legacy full buffer is promoted here; a windowed preload stays
    // staged for the callback. The callback may be swapping the same buffer in
    // at the track boundary.
    if !shared.pending_ready.load(Ordering::Acquire) || !shared.withdraw_staged_preload() {
        return Ok(false);
    }
    shared.pending_ready.store(false, Ordering::Release);

    let Some(samples) = shared.pending_buffer.swap(None) else {
        log::warn!(
            "Pending preload marked ready for '{}' but buffer was missing",
            pending_path
        );
        clear_pending_after_manual_promote(shared);
        return Ok(false);
    };
    let reservation = shared.pending_buffer_reservation.swap(None);

    let pending_total_frames = shared.pending_total_frames.load(Ordering::Relaxed);
    let pending_metadata = shared.pending_metadata.write().take().unwrap_or_default();
    let pending_cached_loudness = shared.pending_cached_loudness.write().take();
    let pending_gain_db = f64::from_bits(shared.pending_target_gain_db.load(Ordering::Relaxed));

    shared.state.store(PlayerState::Paused);
    shared.preload_generation.fetch_add(1, Ordering::AcqRel);
    shared.cancel_preload_signal.store(true, Ordering::Release);
    shared.needs_preload.store(false, Ordering::Release);

    // Slot-published reset: supersedes any unconsumed seek request from the
    // outgoing track (M1 protocol; see `SharedState::request_seek_to_frame`).
    shared.request_seek_to_frame(0);
    shared
        .total_frames
        .store(pending_total_frames, Ordering::Relaxed);
    shared
        .sample_rate
        .store(pending_sample_rate, Ordering::Relaxed);
    shared.channels.store(pending_channels, Ordering::Relaxed);
    shared.publish_audio_buffer_with_reservation(samples, reservation);
    shared.is_loading.store(false, Ordering::Release);
    shared.load_progress.store(100, Ordering::Relaxed);
    *shared.load_error.write() = None;
    *shared.file_path.write() = Some(pending_path.clone());
    *shared.current_track_path.write() = Some(pending_path.clone());
    *shared.track_metadata.write() = pending_metadata;
    *shared.current_cached_loudness.write() = pending_cached_loudness;
    shared.set_current_queue_entry_id(shared.take_pending_queue_entry_id());
    loudness_state.set_target_gain(pending_gain_db);

    clear_pending_after_manual_promote(shared);
    shared.dsp_reset_pending.store(true, Ordering::Release);
    shared.state.store(PlayerState::Playing);
    shared.event_flags.fetch_or(
        EVENT_TRACK_CHANGED | EVENT_PLAYBACK_STARTED | EVENT_NEEDS_PRELOAD_RESET,
        Ordering::Release,
    );
    log::info!(
        "Promoted pending preload for manual next: '{}' ({} frames)",
        pending_path,
        pending_total_frames
    );
    Ok(true)
}

fn clear_pending_after_manual_promote(shared: &SharedState) {
    shared.pending_buffer.store(None);
    shared.pending_buffer_reservation.store(None);
    shared.pending_total_frames.store(0, Ordering::Relaxed);
    shared.pending_sample_rate.store(44100, Ordering::Relaxed);
    shared.pending_channels.store(2, Ordering::Relaxed);
    *shared.pending_file_path.write() = None;
    shared.set_pending_queue_entry_id(None);
    *shared.pending_metadata.write() = None;
    *shared.pending_cached_loudness.write() = None;
    shared.pending_ready.store(false, Ordering::Release);
    shared
        .pending_target_gain_db
        .store(0.0_f64.to_bits(), Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::processor::AtomicLoudnessState;
    use std::collections::HashMap;

    #[test]
    fn player_construction_hydrates_engine_visible_audio_settings() {
        let settings = EngineSettings {
            volume: 0.23,
            eq_type: "IIR".to_string(),
            eq_bands: Some(HashMap::from([
                ("31".to_string(), -1.5),
                ("1000".to_string(), 2.5),
            ])),
            dither: crate::config::DitherConfig {
                enabled: false,
                noise_shaper_curve: crate::processor::NoiseShaperCurve::TpdfOnly,
            },
            output_bits: 32,
            target_samplerate: Some(96_000),
            resample_quality: crate::config::ResampleQuality::UltraHigh,
            ..EngineSettings::default()
        };

        let player = AudioPlayer::new(settings).expect("player");
        let volume = player.lockfree_volume_params.read();
        let eq = player.lockfree_eq_params.read();
        let noise_shaper = player.lockfree_noise_shaper_params.read();

        assert!((volume.volume - 0.23).abs() < 1e-6);
        assert!((player.get_volume() - 0.23).abs() < 1e-6);
        assert!(eq.enabled);
        assert!((eq.gains[0] - -1.5).abs() < f64::EPSILON);
        assert!((eq.gains[5] - 2.5).abs() < f64::EPSILON);
        assert!(!noise_shaper.enabled);
        assert_eq!(noise_shaper.bits, 32);
        assert_eq!(
            noise_shaper.curve,
            crate::processor::NoiseShaperCurve::TpdfOnly
        );
        assert_eq!(player.get_output_bits(), 32);
        assert_eq!(player.get_target_sample_rate(), Some(96_000));
        assert_eq!(player.get_resample_quality(), "uhq");
        assert_eq!(
            player.shared_state().resample_quality(),
            crate::config::ResampleQuality::UltraHigh
        );
    }

    #[test]
    fn eq_preamp_targets_match_independent_decibel_reference() {
        let mut player = AudioPlayer::new(EngineSettings::default()).unwrap();
        for (db, expected) in [(-12.0, 0.25118864_f32), (0.0, 1.0), (12.0, 3.9810717)] {
            player
                .apply_eq_settings(&EngineSettings {
                    eq_preamp_db: db,
                    ..Default::default()
                })
                .unwrap();
            assert!((player.lockfree_eq_preamp_params.gain() - expected).abs() < 1.0e-6);
        }
        player
            .apply_eq_settings(&EngineSettings {
                eq_enabled: false,
                eq_type: "FIR".into(),
                eq_preamp_db: 12.0,
                ..Default::default()
            })
            .unwrap();
        assert!(!player.is_fir_eq_enabled());
        assert_eq!(player.lockfree_eq_preamp_params.gain(), 1.0);
        assert_eq!(player.config.eq_type, "FIR");
        assert!(!player.config.eq_enabled);
    }

    #[test]
    fn switching_from_fir_to_iir_disables_fir_and_applies_iir_bands() {
        let fir_settings = EngineSettings {
            eq_type: "FIR".to_string(),
            eq_bands: Some(HashMap::from([("1000".to_string(), 4.0)])),
            fir_taps: Some(511),
            ..EngineSettings::default()
        };
        let mut player = AudioPlayer::new(fir_settings.clone()).expect("player");
        assert!(player.is_fir_eq_enabled());

        let mut iir_settings = fir_settings;
        iir_settings.eq_type = "IIR".to_string();
        iir_settings.eq_bands = Some(HashMap::from([("1000".to_string(), -2.0)]));
        player
            .apply_engine_settings_update(
                &EngineSettingsUpdate {
                    eq_type: Some("IIR".to_string()),
                    eq_bands: iir_settings.eq_bands.clone(),
                    ..EngineSettingsUpdate::default()
                },
                &iir_settings,
            )
            .expect("FIR to IIR transition should apply");

        assert!(!player.is_fir_eq_enabled());
        // Kernel removal is asynchronous; verify the receipt before observing IIR atomics.
        let request_id = player.eq_request_id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while player
            .shared_state
            .settings_runtime
            .eq_acknowledgement(request_id)
            .is_none()
        {
            assert!(std::time::Instant::now() < deadline, "EQ receipt timed out");
            std::thread::yield_now();
        }
        assert!(player
            .shared_state
            .settings_runtime
            .eq_acknowledgement(request_id)
            .unwrap()
            .is_ok());
        let eq = player.lockfree_eq_params.read();
        assert!(eq.enabled);
        assert!((eq.gains[5] - -2.0).abs() < f64::EPSILON);
    }

    #[test]
    fn manual_promote_moves_matching_pending_buffer_to_current_track() {
        let shared = Arc::new(SharedState::new());
        let loudness_state = AtomicLoudnessState::default();
        let pending = Arc::new(vec![0.25, 0.5, 0.75, 1.0]);
        let pending_ptr = Arc::as_ptr(&pending);

        shared.state.store(PlayerState::Playing);
        shared.sample_rate.store(48_000, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.pending_buffer.store(Some(pending));
        shared.pending_total_frames.store(2, Ordering::Relaxed);
        shared.pending_sample_rate.store(48_000, Ordering::Relaxed);
        shared.pending_channels.store(2, Ordering::Relaxed);
        *shared.pending_file_path.write() = Some(r"D:\Music\next.flac".to_string());
        shared.pending_ready.store(true, Ordering::Release);
        shared
            .pending_target_gain_db
            .store(3.5_f64.to_bits(), Ordering::Relaxed);

        let promoted = promote_pending_buffer_if_matching(
            &shared,
            &loudness_state,
            r"\\?\D:\Music\next.flac",
            None,
        )
        .expect("promotion should not error");

        assert!(promoted);
        let current = shared.audio_buffer.load_full();
        assert_eq!(Arc::as_ptr(&current), pending_ptr);
        assert_eq!(
            shared
                .playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed),
            0
        );
        assert_eq!(shared.total_frames.load(Ordering::Relaxed), 2);
        assert_eq!(
            shared.current_track_path.read().as_deref(),
            Some(r"D:\Music\next.flac")
        );
        assert!(shared.pending_buffer.load_full().is_none());
        assert!(!shared.pending_ready.load(Ordering::Acquire));
        assert_eq!(loudness_state.target_gain_db(), 3.5);
    }

    #[test]
    fn pending_path_matches_extended_windows_path_variants() {
        assert!(pending_path_matches(
            r"D:\Music\Artist\Track.FLAC",
            "//?/D:/Music/Artist/Track.flac"
        ));
        assert!(pending_path_matches(
            r"\\?\UNC\Server\Share\Artist\Track.FLAC",
            "//?/UNC/Server/Share/Artist/Track.flac"
        ));
    }

    #[test]
    fn manual_promote_falls_back_when_pending_path_differs() {
        let shared = Arc::new(SharedState::new());
        let loudness_state = AtomicLoudnessState::default();
        shared.state.store(PlayerState::Playing);
        shared.sample_rate.store(48_000, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.pending_buffer.store(Some(Arc::new(vec![0.0, 1.0])));
        shared.pending_total_frames.store(1, Ordering::Relaxed);
        shared.pending_sample_rate.store(48_000, Ordering::Relaxed);
        shared.pending_channels.store(2, Ordering::Relaxed);
        *shared.pending_file_path.write() = Some(r"D:\Music\other.flac".to_string());
        shared.pending_ready.store(true, Ordering::Release);

        let promoted = promote_pending_buffer_if_matching(
            &shared,
            &loudness_state,
            r"D:\Music\next.flac",
            None,
        )
        .expect("promotion should not error");

        assert!(!promoted);
        assert!(shared.pending_ready.load(Ordering::Acquire));
        assert!(shared.pending_buffer.load_full().is_some());
    }

    #[test]
    fn manual_promote_rejects_same_path_for_a_different_queue_entry() {
        let shared = Arc::new(SharedState::new());
        let loudness_state = AtomicLoudnessState::default();
        shared.state.store(PlayerState::Playing);
        shared.sample_rate.store(48_000, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.pending_buffer.store(Some(Arc::new(vec![0.0, 1.0])));
        shared.pending_total_frames.store(1, Ordering::Relaxed);
        shared.pending_sample_rate.store(48_000, Ordering::Relaxed);
        shared.pending_channels.store(2, Ordering::Relaxed);
        *shared.pending_file_path.write() = Some("https://nas.test/song.flac".to_string());
        shared.set_pending_queue_entry_id(Some(42));
        shared.pending_ready.store(true, Ordering::Release);

        let promoted = promote_pending_buffer_if_matching(
            &shared,
            &loudness_state,
            "https://nas.test/song.flac",
            Some(43),
        )
        .expect("identity mismatch should fall back");

        assert!(!promoted);
        assert_eq!(shared.pending_queue_entry_id(), Some(42));
        assert!(shared.pending_buffer.load_full().is_some());
    }

    #[test]
    fn failed_v2_preload_clears_only_its_owned_pending_identity() {
        let shared = Arc::new(SharedState::new());
        shared.preload_generation.store(7, Ordering::Release);
        shared.load_generation.store(3, Ordering::Release);
        shared.publish_pending_preload("https://nas.test/song.flac".to_string(), Some(42));
        shared.needs_preload.store(false, Ordering::Release);

        assert!(clear_failed_streaming_v2_preload(
            &shared,
            3,
            7,
            "https://nas.test/song.flac",
            Some(42),
        ));
        assert_eq!(shared.pending_queue_entry_id(), None);
        assert_eq!(*shared.pending_file_path.read(), None);
        assert!(!shared.needs_preload.load(Ordering::Acquire));
        assert!(shared.preload_failed_for_load(3));
        assert_eq!(shared.failed_preload_entry_for_load(3), Some(42));
        assert_ne!(
            shared.event_flags.load(Ordering::Acquire) & super::super::state::EVENT_PRELOAD_FAILED,
            0
        );

        shared.preload_generation.store(8, Ordering::Release);
        shared.publish_pending_preload("https://nas.test/song.flac".to_string(), Some(43));
        assert!(!clear_failed_streaming_v2_preload(
            &shared,
            3,
            7,
            "https://nas.test/song.flac",
            Some(42),
        ));
        assert_eq!(shared.pending_queue_entry_id(), Some(43));
        assert_eq!(
            shared.pending_file_path.read().as_deref(),
            Some("https://nas.test/song.flac")
        );
    }

    /// Publish a pending v2 slot whose producer reports `decode_state`.
    ///
    /// Readiness consults the producer, not just the published-slot flag,
    /// because those two move at different times: the slot is published as soon
    /// as the session is installed, while the window is only renderable once the
    /// producer has decoded into it.
    fn streaming_preload_fixture(
        decode_state: crate::player::streaming::rt_view::StreamingDecodeState,
    ) -> Arc<SharedState> {
        use crate::player::streaming::memory::DecodedMemoryOwner;
        use crate::player::streaming::pcm_window::{PcmWindow, PcmWindowGeometry};
        use crate::player::streaming::rt_view::{
            ProducerSnapshot, StreamingRtView, WindowIdentitySnapshot,
        };

        let shared = Arc::new(SharedState::new());
        shared.state.store(PlayerState::Playing);
        shared.sample_rate.store(48_000, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.load_generation.store(1, Ordering::Release);
        shared.publish_pending_preload(r"D:\Music\next.flac".to_string(), Some(7));

        let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");
        let parts =
            PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow).expect("window");
        let rt = Arc::new(StreamingRtView::new());
        rt.install_window(Some(parts.window));
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: 0,
            decode_state,
        });
        shared.streaming_pending_v2_rt.store(Some(Arc::clone(&rt)));
        shared
            .streaming_pending_ready
            .store(true, Ordering::Release);
        shared
            .streaming_pending_generation
            .store(1, Ordering::Release);
        shared
    }

    fn streaming_ready_fixture() -> Arc<SharedState> {
        use crate::player::streaming::rt_view::StreamingDecodeState;
        streaming_preload_fixture(StreamingDecodeState::Ready)
    }

    #[test]
    fn a_published_but_still_decoding_windowed_preload_is_waiting_not_ready() {
        use crate::player::streaming::rt_view::StreamingDecodeState;
        // Observed on 2026-11-12: `streaming_pending_ready` was already true when
        // the manual next arrived, but the producer held no renderable window
        // yet. Readiness said Ready, the caller stopped waiting, the swap declined
        // with Waiting, and the request was cleared at its own bound — a flag that
        // lied, a budget spent, and a cold load anyway.
        let shared = streaming_preload_fixture(StreamingDecodeState::Loading);
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\next.flac", Some(7)),
            PendingPromotionReadiness::Waiting
        );

        // It becomes Ready as soon as the window is actually renderable.
        let shared = streaming_preload_fixture(StreamingDecodeState::EndOfStream);
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\next.flac", Some(7)),
            PendingPromotionReadiness::Ready
        );
    }

    #[test]
    fn a_ready_windowed_preload_is_ready_without_the_legacy_buffer_flag() {
        let shared = streaming_ready_fixture();
        // The regression: `streaming_pending_ready` is the ONLY readiness the
        // windowed engine publishes. Treating `pending_ready == false` as
        // "still decoding" made every manual next inside the last five seconds
        // wait out the whole budget and then load cold.
        assert!(
            !shared.pending_ready.load(Ordering::Acquire),
            "the legacy flag must stay false for this fixture to be meaningful"
        );
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\next.flac", Some(7)),
            PendingPromotionReadiness::Ready
        );
    }

    #[test]
    fn legacy_promote_leaves_a_ready_windowed_preload_to_the_callback() {
        let shared = streaming_ready_fixture();
        // The windowed engine never writes the legacy pending format, so it
        // matches the current one exactly when a 44.1 kHz stereo track plays.
        shared.sample_rate.store(44_100, Ordering::Relaxed);

        let promoted = promote_pending_buffer_if_matching(
            &shared,
            &AtomicLoudnessState::default(),
            r"D:\Music\next.flac",
            Some(7),
        )
        .expect("a windowed preload is not an error");

        assert!(!promoted);
        assert_eq!(shared.pending_queue_entry_id(), Some(7));
        assert!(shared.pending_file_path.read().is_some());
        assert!(
            shared.claim_staged_preload(),
            "the callback can no longer swap the windowed preload in"
        );
    }

    #[test]
    fn readiness_still_rejects_a_preload_for_a_different_entry() {
        let shared = streaming_ready_fixture();
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\other.flac", Some(7)),
            PendingPromotionReadiness::Mismatch
        );
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\next.flac", Some(8)),
            PendingPromotionReadiness::Mismatch
        );
        // Cancelled preloads are final, not slow: reporting Waiting here is what
        // made the caller sit through the timeout before doing the obvious thing.
        shared.cancel_preload_signal.store(true, Ordering::Release);
        shared
            .streaming_pending_ready
            .store(false, Ordering::Release);
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\next.flac", Some(7)),
            PendingPromotionReadiness::Unavailable
        );
    }

    #[test]
    fn a_paused_player_never_advertises_a_promotable_preload() {
        let shared = streaming_ready_fixture();
        shared.state.store(PlayerState::Paused);
        assert_eq!(
            pending_promotion_readiness(&shared, r"D:\Music\next.flac", Some(7)),
            PendingPromotionReadiness::Unavailable
        );
    }
}
