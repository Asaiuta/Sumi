//! FIR EQ control surface — high-level 10-band gain configuration, phase-mode
//! selection, and the bookkeeping for shipping a freshly-built impulse response
//! to the audio thread.
//!
//! Mirrors the IIR EQ API but builds a Vec<f64> impulse response from
//! `processor::FirEq` and forwards it via `AudioCommand::ApplyEqualizer`,
//! letting the lock-free EQ stage fall idle while convolution takes over.

use std::sync::atomic::Ordering;

use super::{AudioCommand, AudioPlayer};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct EqRuntimeConfiguration {
    gains: [f64; 10],
    preamp_db: f64,
    enabled: bool,
    fir: bool,
    taps: usize,
    channels: usize,
    sample_rate: u32,
}

fn build_fir_impulse_response(
    sample_rate: f64,
    taps: usize,
    phase: crate::processor::FirPhaseMode,
    gains: &[f64; 10],
    channels: usize,
    preamp_db: f64,
) -> Vec<f64> {
    let mut fir = crate::processor::FirEq::new(sample_rate, taps);
    fir.set_phase_mode(phase);
    fir.set_bands(gains);
    let mut impulse = fir.get_ir(channels);
    let scale = 10.0_f64.powf(preamp_db / 20.0);
    for sample in &mut impulse {
        *sample *= scale;
    }
    impulse
}
impl AudioPlayer {
    pub(crate) fn eq_request_id(&self) -> u64 {
        self.shared_state
            .settings_runtime
            .eq_requested
            .load(Ordering::Acquire)
    }

    pub(super) fn apply_eq_runtime_configuration(
        &mut self,
        settings: &crate::config::EngineSettings,
    ) -> Result<(), String> {
        let gains = std::array::from_fn(|index| {
            settings
                .eq_bands
                .as_ref()
                .and_then(|bands| bands.get(crate::config::EQ_BAND_KEYS[index]))
                .copied()
                .unwrap_or(0.0)
        });
        let taps = settings.fir_taps.unwrap_or(1023);
        let target = EqRuntimeConfiguration {
            gains,
            preamp_db: settings.eq_preamp_db,
            enabled: settings.eq_enabled,
            fir: settings.eq_type.eq_ignore_ascii_case("FIR"),
            taps: if taps.is_multiple_of(2) {
                taps.saturating_add(1)
            } else {
                taps
            },
            channels: self.current_output_channels(),
            sample_rate: u32::try_from(
                self.shared_state.sample_rate.load(Ordering::Relaxed).max(1),
            )
            .map_err(|_| "EQ sample rate exceeds the supported u32 domain".to_string())?,
        };
        if self.eq_runtime_configuration.as_ref() == Some(&target)
            && !matches!(
                self.shared_state
                    .settings_runtime
                    .eq_acknowledgement(self.eq_request_id()),
                Some(Err(_))
            )
        {
            return Ok(());
        }
        let had_fir = self.fir_eq_enabled;
        let previous_pending = self.eq_request_id() != 0
            && self
                .shared_state
                .settings_runtime
                .eq_acknowledgement(self.eq_request_id())
                .is_none();
        let request_id = self
            .shared_state
            .settings_runtime
            .eq_requested
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        let fir_enabled = target.fir && target.enabled;
        let iir_enabled = !target.fir && target.enabled;
        let preamp_gain = if iir_enabled {
            10.0_f64.powf(target.preamp_db / 20.0) as f32
        } else {
            1.0
        };
        let result = if fir_enabled || had_fir || previous_pending {
            let ir_data = if fir_enabled {
                Some(build_fir_impulse_response(
                    target.sample_rate as f64,
                    target.taps,
                    self.fir_phase_mode,
                    &gains,
                    target.channels,
                    target.preamp_db,
                ))
            } else {
                None
            };
            self.cmd_tx
                .send(AudioCommand::ApplyEqualizer {
                    request_id,
                    ir_data,
                    channels: target.channels,
                    gains,
                    iir_enabled,
                    preamp_gain,
                })
                .map_err(|error| format!("Queue equalizer application: {error}"))
        } else {
            self.lockfree_eq_preamp_params.set_gain(preamp_gain);
            self.lockfree_eq_preamp_params.set_active(iir_enabled);
            self.lockfree_eq_params.write(&gains, iir_enabled);
            self.shared_state
                .settings_runtime
                .acknowledge_eq(request_id, Ok(()));
            Ok(())
        };
        if let Err(error) = result {
            self.shared_state
                .settings_runtime
                .acknowledge_eq(request_id, Err(error.clone()));
            return Err(error);
        }
        self.fir_eq_enabled = fir_enabled;
        self.fir_taps = target.taps;
        for (band, gain) in self.fir_bands.iter_mut().zip(gains) {
            band.1 = gain;
        }
        *self.shared_state.dsp.eq_type.write() = if target.fir { "FIR" } else { "IIR" }.into();
        self.eq_runtime_configuration = Some(target);
        Ok(())
    }

    /// Enable FIR EQ through the same per-chain handoff as settings updates.
    pub fn enable_fir_eq(&mut self, num_taps: usize) -> Result<(), String> {
        let mut settings = self.config.clone();
        settings.eq_type = "FIR".into();
        settings.eq_enabled = true;
        settings.fir_taps = Some(if num_taps == 0 { 1023 } else { num_taps });
        settings.eq_bands = Some(
            crate::config::EQ_BAND_KEYS
                .into_iter()
                .zip(self.fir_bands.iter().map(|band| band.1))
                .map(|(key, gain)| (key.into(), gain))
                .collect(),
        );
        self.apply_eq_settings(&settings)
    }

    /// Unload FIR without changing the selected EQ mode or curve.
    pub fn disable_fir_eq(&mut self) {
        let mut settings = self.config.clone();
        settings.eq_enabled = false;
        if let Err(error) = self.apply_eq_settings(&settings) {
            log::warn!("Failed to unload FIR EQ: {error}");
        }
    }

    /// Check if FIR EQ is enabled
    pub fn is_fir_eq_enabled(&self) -> bool {
        self.fir_eq_enabled
    }

    /// Set FIR EQ band gain.
    pub fn set_fir_band_gain(&mut self, band_idx: usize, gain_db: f64) -> Result<(), String> {
        if band_idx >= self.fir_bands.len() {
            return Err(format!("FIR band index out of range: {}", band_idx));
        }
        let mut gains = std::array::from_fn(|index| self.fir_bands[index].1);
        gains[band_idx] = gain_db;
        self.set_fir_bands(&gains)
    }

    /// Set all FIR EQ band gains at once
    pub fn set_fir_bands(&mut self, gains_db: &[f64; 10]) -> Result<(), String> {
        if gains_db.iter().any(|gain| !gain.is_finite()) {
            return Err("FIR band gains must be finite".into());
        }
        self.eq_runtime_configuration = None;
        for (idx, gain) in gains_db.iter().enumerate() {
            let clamped = gain.clamp(-15.0, 15.0);
            self.fir_bands[idx].1 = clamped;
        }
        self.config.eq_bands = Some(
            crate::config::EQ_BAND_KEYS
                .into_iter()
                .zip(self.fir_bands.iter().map(|band| band.1))
                .map(|(key, gain)| (key.into(), gain))
                .collect(),
        );
        if self.fir_eq_enabled {
            self.apply_fir_convolver()?;
        }
        Ok(())
    }

    /// Get current FIR EQ band gains
    pub fn get_fir_bands(&self) -> Option<[(f64, f64); 10]> {
        Some(self.fir_bands)
    }

    /// Set FIR EQ phase mode
    pub fn set_fir_phase_mode(
        &mut self,
        mode: crate::processor::FirPhaseMode,
    ) -> Result<(), String> {
        self.fir_phase_mode = mode;
        self.eq_runtime_configuration = None;
        if self.fir_eq_enabled {
            self.apply_fir_convolver()?;
        }
        log::info!("FIR phase mode set to {:?}", self.fir_phase_mode);
        Ok(())
    }

    /// Reset FIR convolver state
    pub fn reset_fir_convolver(&self) {
        if self.fir_eq_enabled {
            if let Err(e) = self.apply_fir_convolver() {
                log::warn!("Failed to reset FIR convolver: {}", e);
            }
        }
    }

    fn current_output_channels(&self) -> usize {
        self.shared_state.channels.load(Ordering::Relaxed).max(1) as usize
    }

    fn build_fir_ir(&self, channels: usize) -> Vec<f64> {
        let sample_rate = self.shared_state.sample_rate.load(Ordering::Relaxed).max(1) as f64;
        let gains = std::array::from_fn(|i| self.fir_bands[i].1);
        build_fir_impulse_response(
            sample_rate,
            self.fir_taps,
            self.fir_phase_mode,
            &gains,
            channels,
            self.config.eq_preamp_db,
        )
    }

    fn apply_fir_convolver(&self) -> Result<(), String> {
        let channels = self.current_output_channels();
        let ir_data = self.build_fir_ir(channels);
        let request_id = self
            .shared_state
            .settings_runtime
            .eq_requested
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        let result = self
            .cmd_tx
            .send(AudioCommand::ApplyEqualizer {
                request_id,
                ir_data: Some(ir_data),
                channels,
                gains: std::array::from_fn(|index| self.fir_bands[index].1),
                iir_enabled: false,
                preamp_gain: 1.0,
            })
            .map_err(|error| format!("Queue legacy FIR rebuild: {error}"));
        if let Err(error) = &result {
            self.shared_state
                .settings_runtime
                .acknowledge_eq(request_id, Err(error.clone()));
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineSettings;

    #[test]
    fn legacy_fir_phase_and_reset_keep_preamp_and_issue_protected_requests() {
        let mut player = AudioPlayer::new(EngineSettings {
            eq_preamp_db: 6.0,
            ..Default::default()
        })
        .unwrap();
        player.set_fir_bands(&[0.0; 10]).unwrap();
        player.enable_fir_eq(63).unwrap();
        let channels = player.current_output_channels();
        let impulse = player.build_fir_ir(channels);
        let mut reference = crate::processor::FirEq::new(
            player.shared_state.sample_rate.load(Ordering::Relaxed) as f64,
            63,
        );
        reference.set_phase_mode(player.fir_phase_mode);
        reference.set_bands(&[0.0; 10]);
        let unscaled = reference.get_ir(channels);
        assert_eq!(impulse.len(), unscaled.len());
        for (actual, unit) in impulse.iter().zip(&unscaled) {
            assert!((actual - unit * 1.995_262_314_968_879_5).abs() < 1.0e-12);
        }
        let enabled = player.eq_request_id();
        player.set_fir_phase_mode(player.fir_phase_mode).unwrap();
        assert_eq!(player.eq_request_id(), enabled + 1);
        player.reset_fir_convolver();
        assert_eq!(player.eq_request_id(), enabled + 2);
        assert_eq!(player.build_fir_ir(channels), impulse);
        assert_eq!(player.config.eq_preamp_db, 6.0);
        player.disable_fir_eq();
        assert!(!player.is_fir_eq_enabled());
        assert_eq!(player.config.eq_type, "FIR");
        assert_eq!(player.config.eq_preamp_db, 6.0);
    }

    #[test]
    fn eq_rejects_sample_rate_outside_processor_domain_before_mutation() {
        let mut player = AudioPlayer::new(EngineSettings::default()).unwrap();
        let request = player.eq_request_id();
        player
            .shared_state
            .sample_rate
            .store(u64::from(u32::MAX) + 1, Ordering::Relaxed);
        assert!(player
            .apply_eq_settings(&EngineSettings::default())
            .is_err());
        assert_eq!(player.eq_request_id(), request);
    }
}
