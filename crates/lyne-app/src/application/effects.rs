//! Runtime output/effect reads and transient operations. Persistent intent stays
//! in AudioSettingsCoordinator; heavy IR decode runs on owned analysis workers.
use super::{changes::Domain, jobs::Ticket, state::AppState, AppError, AppServices};
use crate::audio_settings::{AudioSettingsCommitError, AudioSettingsSnapshot};
use crate::config::EngineSettingsUpdate;
use std::{
    collections::HashMap,
    sync::{atomic::Ordering, Arc},
};

#[derive(Clone, Debug, serde::Serialize)]
pub struct LoadingStatus {
    pub is_loading: bool,
    pub progress: u64,
    pub error: Option<String>,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct DynamicLoudness {
    pub enabled: bool,
    pub strength: f64,
    pub factor: f64,
    pub band_gains: [f64; 7],
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct NoiseShaper {
    pub curve: String,
    pub enabled: bool,
    pub bits: u32,
}
#[derive(Clone, Default, serde::Deserialize)]
pub struct SaturationUpdate {
    pub enabled: Option<bool>,
    pub drive: Option<f64>,
    pub mix: Option<f64>,
    pub threshold: Option<f64>,
    pub input_gain_db: Option<f64>,
    pub output_gain_db: Option<f64>,
    pub highpass_mode: Option<bool>,
    pub highpass_cutoff: Option<f64>,
}

#[derive(Clone)]
pub struct EffectService(AppServices);

impl EffectService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }
    pub fn devices(&self) -> Result<Ticket<Vec<crate::player::AudioDeviceInfo>>, AppError> {
        {
            let state = self.0.state()?;
            state.db_jobs.spawn_blocking(|cancel| {
                cancel.check()?;
                Ok(crate::player::AudioPlayer::list_devices())
            })
        }
    }
    pub fn loading(&self) -> Result<Ticket<LoadingStatus>, AppError> {
        self.control(|state| {
            let player = state.player.lock();
            Ok(LoadingStatus {
                is_loading: player.is_loading(),
                progress: player.load_progress(),
                error: player.load_error(),
            })
        })
    }
    pub fn album_gain(&self, gain: f64) -> Result<Ticket<()>, AppError> {
        if !gain.is_finite() {
            return Err(AppError::InvalidInput("Album gain must be finite".into()));
        }
        self.control(move |state| {
            state.player.lock().set_album_gain(gain);
            state.changes.publish(&[Domain::Settings]);
            Ok(())
        })
    }
    pub fn ir_loaded(&self) -> Result<Ticket<bool>, AppError> {
        self.control(|state| Ok(state.player.lock().is_ir_loaded()))
    }
    pub fn crossfeed(&self) -> Result<Ticket<crate::processor::CrossfeedSettings>, AppError> {
        self.control(|state| Ok(state.player.lock().get_crossfeed_info()))
    }
    pub fn saturation(&self) -> Result<Ticket<crate::processor::SaturationSettings>, AppError> {
        self.control(|state| Ok(state.player.lock().get_saturation_info()))
    }
    pub fn dynamic_loudness(&self) -> Result<Ticket<DynamicLoudness>, AppError> {
        self.control(|state| {
            let player = state.player.lock();
            Ok(DynamicLoudness {
                enabled: player.is_dynamic_loudness_enabled(),
                strength: player.get_dynamic_loudness_strength(),
                factor: player.get_dynamic_loudness_factor(),
                band_gains: player.get_dynamic_loudness_gains(),
            })
        })
    }
    pub fn noise_shaper(&self) -> Result<Ticket<NoiseShaper>, AppError> {
        self.control(|state| {
            let player = state.player.lock();
            Ok(NoiseShaper {
                curve: player.get_noise_shaper_curve(),
                enabled: player.dither_enabled,
                bits: player.get_output_bits(),
            })
        })
    }
    pub fn device_config(
        &self,
    ) -> Result<Ticket<Option<crate::app_database::DeviceConfigRecord>>, AppError> {
        self.control(|state| {
            state
                .app_db
                .get_device_config("active_output")
                .map_err(AppError::Failed)
        })
    }
    // This archived persistence view is consumed only by the optional HTTP adapter.
    #[cfg(feature = "http-adapter")]
    pub fn stored_dsp_configs(
        &self,
    ) -> Result<Ticket<Vec<crate::app_database::DspConfigRecord>>, AppError> {
        self.control(|state| state.app_db.list_dsp_configs().map_err(AppError::Failed))
    }
    pub fn set_equalizer(
        &self,
        bands: Option<HashMap<String, f64>>,
        enabled: Option<bool>,
    ) -> Result<Ticket<Result<AudioSettingsSnapshot, AudioSettingsCommitError>>, AppError> {
        self.control(move |state| {
            let mut player = state.player.lock();
            if let Some(bands) = bands {
                let update = EngineSettingsUpdate {
                    eq_bands: Some(crate::config::normalize_eq_bands(bands, |_| {})),
                    ..Default::default()
                };
                if let Err(error) = state.audio_settings.commit(&mut player, update, None, None) {
                    return Ok(Err(error));
                }
            }
            if let Some(enabled) = enabled {
                if player.is_fir_eq_enabled() {
                    if !enabled {
                        player.disable_fir_eq();
                    }
                } else {
                    player.lockfree_eq_params.set_enabled(enabled);
                }
                state.changes.publish(&[Domain::Settings]);
            }
            Ok(Ok(state.audio_settings.snapshot()))
        })
    }
    pub fn set_saturation(
        &self,
        patch: SaturationUpdate,
    ) -> Result<Ticket<Result<AudioSettingsSnapshot, AudioSettingsCommitError>>, AppError> {
        for value in [
            patch.threshold,
            patch.input_gain_db,
            patch.output_gain_db,
            patch.highpass_cutoff,
        ]
        .into_iter()
        .flatten()
        {
            if !value.is_finite() {
                return Err(AppError::InvalidInput(
                    "Effect values must be finite".into(),
                ));
            }
        }
        self.control(move |state| {
            let mut player = state.player.lock();
            let update = EngineSettingsUpdate {
                saturation_enabled: patch.enabled,
                saturation_drive: patch.drive,
                saturation_mix: patch.mix,
                ..Default::default()
            };
            if !update.is_empty() {
                if let Err(error) = state.audio_settings.commit(&mut player, update, None, None) {
                    return Ok(Err(error));
                }
            }
            if let Some(value) = patch.threshold {
                player.lockfree_saturation_params.set_threshold(value);
            }
            if let Some(value) = patch.input_gain_db {
                player.lockfree_saturation_params.set_input_gain(value);
            }
            if let Some(value) = patch.output_gain_db {
                player.lockfree_saturation_params.set_output_gain(value);
            }
            if let Some(value) = patch.highpass_mode {
                player.lockfree_saturation_params.set_highpass_mode(value);
            }
            if let Some(value) = patch.highpass_cutoff {
                player.lockfree_saturation_params.set_highpass_cutoff(value);
            }
            state.changes.publish(&[Domain::Settings]);
            Ok(Ok(state.audio_settings.snapshot()))
        })
    }
    pub fn load_ir(&self, path: String) -> Result<Ticket<()>, AppError> {
        let state = self.0.state()?;
        let (start, prepared) =
            tokio::sync::oneshot::channel::<Result<Ticket<(String, u64)>, AppError>>();
        let owned = state.clone();
        let ticket = state.analysis.background_jobs.spawn_drain(async move {
            let (path, intent) = prepared
                .await
                .map_err(|_| AppError::Failed("IR admission terminated".into()))??
                .result()
                .await?;
            let decode_path = path.clone();
            let (samples, channels) = super::analysis::run_analysis_job(&owned, move |cancel| {
                let mut decoder =
                    crate::decoder::StreamingDecoder::open_with_credentials_and_cancel(
                        crate::decoder::MediaLocation::local(&decode_path),
                        None,
                        Some(cancel.decode_token()),
                    )
                    .map_err(|e| format!("Open IR: {e}"))?;
                let channels = decoder.info().channels.max(1);
                let mut samples = Vec::new();
                let mut chunk = Vec::new();
                const MAX_SAMPLES: usize = 64 * 1024 * 1024 / std::mem::size_of::<f64>();
                loop {
                    cancel.check()?;
                    chunk.clear();
                    if decoder
                        .decode_next_into(&mut chunk)
                        .map_err(|e| format!("Decode IR: {e}"))?
                        .is_none()
                    {
                        break;
                    }
                    if samples.len() + chunk.len() > MAX_SAMPLES {
                        return Err("IR data exceeds 64 MiB limit".into());
                    }
                    samples.extend_from_slice(&chunk);
                }
                if samples.is_empty() {
                    return Err("IR file decoded to empty buffer".into());
                }
                Ok((samples, channels))
            })
            .await
            .map_err(super::analysis::analysis_error)?;
            let commit = owned.clone();
            owned
                .control
                .submit_wait(move || {
                    if commit.closing.is_cancelled() {
                        return Err(AppError::Closing);
                    }
                    if commit.playback.ir_intent.load(Ordering::Acquire) != intent {
                        return Err(AppError::Conflict("IR request was superseded".into()));
                    }
                    commit
                        .player
                        .lock()
                        .install_ir(path, samples, channels)
                        .map_err(AppError::Failed)?;
                    commit.changes.publish(&[Domain::Settings]);
                    Ok(())
                })
                .await?
                .result()
                .await
        })?;
        let prepared = state.clone();
        let captured = state.control.submit(move || {
            let path =
                crate::source_policy::validate_path(&path).map_err(AppError::InvalidInput)?;
            if super::analysis::library_root::is_http_url(&path) {
                return Err(AppError::InvalidInput("IR must be a local file".into()));
            }
            let intent = prepared.playback.ir_intent.fetch_add(1, Ordering::AcqRel) + 1;
            Ok((path, intent))
        });
        let _ = start.send(captured);
        Ok(ticket)
    }
    pub fn unload_ir(&self) -> Result<Ticket<()>, AppError> {
        self.control(|state| {
            state.playback.ir_intent.fetch_add(1, Ordering::AcqRel);
            state.player.lock().unload_ir();
            state.changes.publish(&[Domain::Settings]);
            Ok(())
        })
    }
    fn control<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Arc<AppState>) -> Result<T, AppError> + Send + 'static,
    ) -> Result<Ticket<T>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || operation(&owned))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{test_support::test_app_state_for_analysis, AppOptions, AppRuntime};
    use std::time::Duration;

    #[test]
    fn invalid_transient_patch_is_atomic_and_success_publishes_settings() {
        let dir = std::env::temp_dir().join(format!("lyne-effects-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
        let effects = services.effects();
        let before = effects.saturation().unwrap().blocking_result().unwrap();
        let revision = services
            .settings()
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap()
            .revision;
        assert!(matches!(
            effects.set_saturation(SaturationUpdate {
                enabled: Some(!before.enabled),
                threshold: Some(f64::NAN),
                ..Default::default()
            }),
            Err(AppError::InvalidInput(_))
        ));
        assert_eq!(
            effects
                .saturation()
                .unwrap()
                .blocking_result()
                .unwrap()
                .enabled,
            before.enabled
        );
        assert_eq!(
            services
                .settings()
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .revision,
            revision
        );
        let initial = services.subscribe().unwrap().initial;
        effects
            .set_saturation(SaturationUpdate {
                threshold: Some(0.7),
                ..Default::default()
            })
            .unwrap()
            .blocking_result()
            .unwrap()
            .unwrap();
        assert!(services.subscribe().unwrap().initial.settings > initial.settings);
        assert_eq!(
            effects
                .saturation()
                .unwrap()
                .blocking_result()
                .unwrap()
                .threshold,
            0.7
        );
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn unload_supersedes_held_ir_decode_without_blocking_control() {
        let dir = std::env::temp_dir().join(format!("lyne-ir-{}", rand::random::<u64>()));
        let state = test_app_state_for_analysis(&dir, 30, 1);
        let file = dir.join("ir.wav");
        // One mono PCM sample is enough to exercise the actual IR decoder.
        let mut wave = b"RIFF".to_vec();
        wave.extend_from_slice(&38_u32.to_le_bytes());
        wave.extend_from_slice(b"WAVEfmt ");
        wave.extend_from_slice(&16_u32.to_le_bytes());
        wave.extend_from_slice(&1_u16.to_le_bytes());
        wave.extend_from_slice(&1_u16.to_le_bytes());
        wave.extend_from_slice(&48_000_u32.to_le_bytes());
        wave.extend_from_slice(&96_000_u32.to_le_bytes());
        wave.extend_from_slice(&2_u16.to_le_bytes());
        wave.extend_from_slice(&16_u16.to_le_bytes());
        wave.extend_from_slice(b"data");
        wave.extend_from_slice(&2_u32.to_le_bytes());
        wave.extend_from_slice(&8192_i16.to_le_bytes());
        std::fs::write(&file, wave).unwrap();
        let (entered, started) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let blocked = state
            .analysis
            .analysis_runtime
            .handle()
            .unwrap()
            .spawn_blocking(move || {
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
            });
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let effects = AppServices::from_state(&state).effects();
        let pending = effects
            .load_ir(file.to_string_lossy().into_owned())
            .unwrap();
        tokio::time::timeout(
            Duration::from_secs(1),
            effects.unload_ir().unwrap().result(),
        )
        .await
        .unwrap()
        .unwrap();
        release.send(()).unwrap();
        blocked.await.unwrap();
        assert!(matches!(pending.result().await, Err(AppError::Conflict(_))));
        assert!(!effects.ir_loaded().unwrap().result().await.unwrap());
        state.analysis.background_jobs.drain().await.unwrap();
        state.control.drain().unwrap();
        drop(state);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
