//! Runtime equalizer application for the settings control plane.
//!
//! FIR targets build an impulse response from `processor::FirEq` and forward it
//! via `AudioCommand::ApplyEqualizer`, letting the lock-free EQ stage fall idle
//! while convolution takes over.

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
    gains: &[f64; 10],
    channels: usize,
    preamp_db: f64,
) -> Vec<f64> {
    let mut fir = crate::processor::FirEq::new(sample_rate, taps);
    fir.set_phase_mode(crate::processor::FirPhaseMode::Linear);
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
            fir: settings.eq_type == crate::config::EqType::Fir,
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
        *self.shared_state.dsp.eq_type.write() = if target.fir {
            crate::config::EqType::Fir
        } else {
            crate::config::EqType::Iir
        };
        self.eq_runtime_configuration = Some(target);
        Ok(())
    }

    fn current_output_channels(&self) -> usize {
        self.shared_state.channels.load(Ordering::Relaxed).max(1) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineSettings;

    #[test]
    fn fir_runtime_impulse_applies_preamp_scale() {
        let sample_rate = 48_000.0;
        let channels = 2;
        let gains = [0.0; 10];
        let impulse = build_fir_impulse_response(sample_rate, 63, &gains, channels, 6.0);
        let mut reference = crate::processor::FirEq::new(sample_rate, 63);
        reference.set_phase_mode(crate::processor::FirPhaseMode::Linear);
        reference.set_bands(&gains);
        let unscaled = reference.get_ir(channels);

        assert_eq!(impulse.len(), unscaled.len());
        for (actual, unit) in impulse.iter().zip(&unscaled) {
            assert!((actual - unit * 1.995_262_314_968_879_5).abs() < 1.0e-12);
        }
    }

    #[test]
    fn eq_rejects_sample_rate_outside_processor_domain_before_mutation() {
        let mut player = AudioPlayer::new(EngineSettings::default()).unwrap();
        let request = player.eq_request_id();
        player
            .shared_state
            .sample_rate
            .store(u64::from(u32::MAX) + 1, Ordering::Relaxed);
        assert!(
            player
                .apply_eq_settings(&EngineSettings::default())
                .is_err()
        );
        assert_eq!(player.eq_request_id(), request);
    }
}
