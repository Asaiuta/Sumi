//! Configuration access and application for player-owned settings.

use std::sync::atomic::Ordering;

use super::AudioPlayer;
use crate::config::{EngineSettings, SettingField, TransitionMode};

fn effective_exclusive_mode(enabled: bool) -> bool {
    crate::player::SUPPORTS_WASAPI_EXCLUSIVE_OUTPUT && enabled
}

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

    pub fn set_streaming_pcm_window_limit_mib(&mut self, limit_mib: u64) {
        self.config.streaming_pcm_window_limit_mib = limit_mib;
    }

    pub fn set_use_next_prefetch(&mut self, enabled: bool) {
        self.config.use_next_prefetch = enabled;
    }

    pub fn set_exclusive_mode(&mut self, enabled: bool) {
        let enabled = effective_exclusive_mode(enabled);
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
        self.config.dither.enabled = enabled;
        self.lockfree_noise_shaper_params.set_enabled(enabled);
    }

    /// Only settings without a live patch are initialized separately. All editable
    /// fields use the same actuator dispatch as subsequent commits.
    pub(super) fn initialize_settings(&mut self, settings: &EngineSettings) -> Result<(), String> {
        self.lockfree_saturation_params
            .set_sat_type(settings.saturation.sat_type.into());
        self.lockfree_saturation_params
            .set_quality(settings.saturation.quality.into());
        self.lockfree_saturation_params
            .set_threshold(settings.saturation.threshold);
        self.lockfree_saturation_params
            .set_input_gain(settings.saturation.input_gain_db);
        self.lockfree_saturation_params
            .set_output_gain(settings.saturation.output_gain_db);
        self.lockfree_crossfeed_params
            .set_cutoff(settings.crossfeed.cutoff_hz);
        self.lockfree_dynamic_loudness_params
            .set_compensation_ref_db(settings.dynamic_loudness.ref_volume_db);
        self.lockfree_dynamic_loudness_params
            .set_transition_db(settings.dynamic_loudness.transition_db);
        self.apply_settings_fields(SettingField::ALL, settings)?;
        self.publish_settings_revision(self.settings_revision, false, true);
        Ok(())
    }

    pub(crate) fn apply_settings_fields(
        &mut self,
        fields: impl IntoIterator<Item = SettingField>,
        desired: &EngineSettings,
    ) -> Result<(), String> {
        let mut apply_eq = false;
        let mut apply_fade = false;
        let mut apply_crossfade = false;
        for field in fields {
            match field {
                SettingField::Volume => self.set_volume(desired.volume as f64),
                SettingField::DeviceId => self.select_device(desired.device_id)?,
                SettingField::RememberDeviceVolume | SettingField::DeviceVolumes => {}
                SettingField::PauseOnDeviceSwitch => self
                    .shared_state
                    .output_runtime
                    .pause_on_device_switch
                    .store(desired.pause_on_device_switch, Ordering::Release),
                SettingField::ExclusiveMode => self.set_exclusive_mode(desired.exclusive_mode),
                SettingField::FadeEnabled | SettingField::FadeDurationMs => apply_fade = true,
                SettingField::TransitionMode | SettingField::CrossfadeDurationMs => {
                    apply_crossfade = true
                }
                SettingField::EqType
                | SettingField::EqBands
                | SettingField::EqEnabled
                | SettingField::EqPreampDb
                | SettingField::FirTaps => apply_eq = true,
                SettingField::DitherEnabled => self.set_dither_enabled(desired.dither.enabled),
                SettingField::OutputBits => self.set_output_bits(desired.output_bits),
                SettingField::NoiseShaperCurve => {
                    self.set_noise_shaper_curve(desired.dither.noise_shaper_curve)?
                }
                SettingField::LoudnessEnabled => {
                    self.set_loudness_enabled(desired.loudness.enabled)
                }
                SettingField::LoudnessMode => self.set_normalization_mode(desired.loudness.mode),
                SettingField::TargetLufs => self.set_target_lufs(desired.loudness.target_lufs),
                SettingField::PreampDb => {
                    self.set_preamp_gain(desired.dynamic_loudness.pre_gain_db)
                }
                SettingField::SaturationEnabled => {
                    self.set_saturation_enabled(desired.saturation.enabled)
                }
                SettingField::SaturationDrive => {
                    self.set_saturation_drive(desired.saturation.drive)
                }
                SettingField::SaturationMix => self.set_saturation_mix(desired.saturation.mix),
                SettingField::CrossfeedEnabled => {
                    self.set_crossfeed_enabled(desired.crossfeed.enabled)
                }
                SettingField::CrossfeedMix => self.set_crossfeed_mix(desired.crossfeed.mix),
                SettingField::DynamicLoudnessEnabled => {
                    self.set_dynamic_loudness_enabled(desired.dynamic_loudness.enabled)
                }
                SettingField::DynamicLoudnessStrength => {
                    self.set_dynamic_loudness_strength(desired.dynamic_loudness.strength)
                }
                SettingField::TargetSamplerate => {
                    self.set_target_sample_rate(desired.target_samplerate)
                }
                SettingField::ResampleQuality => {
                    self.set_resample_quality(desired.resample_quality)
                }
                SettingField::PreemptiveResample => {
                    self.set_preemptive_resample(desired.preemptive_resample)
                }
                SettingField::StreamingPcmWindowLimitMib => {
                    self.set_streaming_pcm_window_limit_mib(desired.streaming_pcm_window_limit_mib)
                }
                SettingField::UseNextPrefetch => {
                    self.set_use_next_prefetch(desired.use_next_prefetch);
                    apply_crossfade = true;
                }
            }
        }
        if apply_eq {
            self.apply_eq_runtime_configuration(desired)?;
        }
        if apply_fade {
            self.shared_state
                .fade
                .configure(desired.fade_enabled, desired.fade_duration_ms);
        }
        if apply_crossfade {
            self.shared_state
                .crossfade_duration_ms
                .store(u64::from(desired.crossfade_duration_ms), Ordering::Release);
            self.shared_state.crossfade_enabled.store(
                desired.use_next_prefetch && desired.transition_mode == TransitionMode::Crossfade,
                Ordering::Release,
            );
        }
        self.config = desired.clone();
        self.config.exclusive_mode = effective_exclusive_mode(self.config.exclusive_mode);
        Ok(())
    }

    pub(crate) fn settings(&self) -> &EngineSettings {
        &self.config
    }

    pub fn apply_eq_settings(&mut self, settings: &EngineSettings) -> Result<(), String> {
        self.apply_eq_runtime_configuration(settings)?;
        for field in SettingField::ALL.into_iter().filter(|field| field.is_eq()) {
            field.copy_value(settings, &mut self.config);
        }
        Ok(())
    }

    pub fn set_output_bits(&mut self, bits: u32) {
        let clamped = bits.clamp(8, 32);
        self.config.output_bits = clamped;
        self.lockfree_noise_shaper_params.set_bits(clamped);
        self.shared_state
            .output_runtime
            .output_bits
            .store(clamped, Ordering::Relaxed);
        log::info!("Output bit depth set to {} bits", clamped);
    }

    /// Get output bit depth
    pub fn get_output_bits(&self) -> u32 {
        self.shared_state
            .output_runtime
            .output_bits
            .load(Ordering::Relaxed)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EqType;
    use std::collections::HashMap;

    #[test]
    fn player_construction_hydrates_engine_visible_audio_settings() {
        let settings = EngineSettings {
            volume: 0.23,
            eq_enabled: true,
            eq_type: EqType::Iir,
            eq_bands: Some(HashMap::from([
                ("31".to_string(), -1.5),
                ("1000".to_string(), 2.5),
            ])),
            dither: crate::config::DitherConfig {
                enabled: false,
                noise_shaper_curve: crate::processor::NoiseShaperCurve::TpdfOnly,
            },
            crossfeed: crate::config::CrossfeedConfig {
                enabled: true,
                mix: 0.35,
                cutoff_hz: 950.0,
            },
            dynamic_loudness: crate::config::DynamicLoudnessConfig {
                enabled: true,
                ref_volume_db: -21.0,
                transition_db: 32.0,
                strength: 0.65,
                ..Default::default()
            },
            output_bits: 32,
            target_samplerate: Some(96_000),
            resample_quality: crate::config::ResampleQuality::UltraHigh,
            transition_mode: TransitionMode::Crossfade,
            crossfade_duration_ms: 1_500,
            pause_on_device_switch: true,
            ..EngineSettings::default()
        };

        let player = AudioPlayer::new(settings).expect("player");
        let volume = player.shared_state.volume();
        let eq = player.lockfree_eq_params.read();
        let noise_shaper = player.lockfree_noise_shaper_params.read();

        let crossfeed = player.get_crossfeed_info();
        assert!(crossfeed.enabled);
        assert_eq!(crossfeed.mix, 0.35);
        assert_eq!(crossfeed.cutoff_hz, 950.0);
        let dynamic = player.lockfree_dynamic_loudness_params.read();
        let tuning = player.lockfree_dynamic_loudness_params.read_tuning();
        assert!(dynamic.enabled);
        assert_eq!(dynamic.strength, 0.65);
        assert!((dynamic.volume - 0.23).abs() < 1e-6);
        assert_eq!(tuning.compensation_ref_db, -21.0);
        assert_eq!(tuning.transition_db, 32.0);
        assert!((volume - 0.23).abs() < 1e-6);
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
        assert_eq!(
            player
                .shared_state()
                .crossfade_duration_ms
                .load(Ordering::Acquire),
            1_500
        );
        assert!(
            player
                .shared_state()
                .output_runtime
                .pause_on_device_switch
                .load(Ordering::Acquire)
        );
    }

    #[test]
    fn eq_preamp_targets_match_independent_decibel_reference() {
        let mut player = AudioPlayer::new(EngineSettings::default()).unwrap();
        for (db, expected) in [(-12.0, 0.25118864_f32), (0.0, 1.0), (12.0, 3.9810717)] {
            player
                .apply_eq_settings(&EngineSettings {
                    eq_enabled: true,
                    eq_preamp_db: db,
                    ..Default::default()
                })
                .unwrap();
            assert!((player.lockfree_eq_preamp_params.gain() - expected).abs() < 1.0e-6);
        }
        player
            .apply_eq_settings(&EngineSettings {
                eq_enabled: false,
                eq_type: EqType::Fir,
                eq_preamp_db: 12.0,
                ..Default::default()
            })
            .unwrap();
        assert!(!player.fir_eq_enabled);
        assert_eq!(player.lockfree_eq_preamp_params.gain(), 1.0);
        assert_eq!(player.config.eq_type, EqType::Fir);
        assert!(!player.config.eq_enabled);
    }

    #[test]
    fn switching_from_fir_to_iir_disables_fir_and_applies_iir_bands() {
        let fir_settings = EngineSettings {
            eq_enabled: true,
            eq_type: EqType::Fir,
            eq_bands: Some(HashMap::from([("1000".to_string(), 4.0)])),
            fir_taps: Some(511),
            ..EngineSettings::default()
        };
        let mut player = AudioPlayer::new(fir_settings.clone()).expect("player");
        assert!(player.fir_eq_enabled);
        assert_eq!(*player.shared_state.dsp.eq_type.read(), EqType::Fir);
        let fir_request_id = player.eq_request_id();
        player.wait_for_commands();
        assert!(
            player
                .shared_state
                .settings_runtime
                .eq_acknowledgement(fir_request_id)
                .unwrap()
                .is_ok()
        );

        let mut iir_settings = fir_settings;
        iir_settings.eq_type = EqType::Iir;
        iir_settings.eq_bands = Some(HashMap::from([("1000".to_string(), -2.0)]));
        player
            .apply_settings_fields([SettingField::EqType, SettingField::EqBands], &iir_settings)
            .expect("FIR to IIR transition should apply");

        assert!(!player.fir_eq_enabled);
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
        assert!(
            player
                .shared_state
                .settings_runtime
                .eq_acknowledgement(request_id)
                .unwrap()
                .is_ok()
        );
        let eq = player.lockfree_eq_params.read();
        assert!(eq.enabled);
        assert!((eq.gains[5] - -2.0).abs() < f64::EPSILON);
    }
}
