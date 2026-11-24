//! Audio Engine Settings Persistence
//!
//! Handles saving and loading user preferences to a JSON file.

use crate::config::{
    noise_shaper_curve_to_string, normalization_mode_to_string, parse_noise_shaper_curve,
    parse_normalization_mode, parse_resample_quality, resample_quality_to_string, EngineSettings,
    EngineSettingsUpdate, DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;

pub type PersistentSettingsUpdate = EngineSettingsUpdate;

/// Persisted shape of the settings JSON file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistentSettings {
    pub volume: f32,
    pub device_id: Option<usize>,
    pub exclusive_mode: bool,
    pub eq_type: String,
    #[serde(default = "crate::config::default_eq_enabled")]
    pub eq_enabled: bool,
    #[serde(default)]
    pub eq_preamp_db: f64,
    pub eq_bands: Option<HashMap<String, f64>>,
    pub fir_taps: Option<usize>,
    pub dither_enabled: bool,
    pub output_bits: u32,
    pub noise_shaper_curve: String,
    pub loudness_enabled: bool,
    pub loudness_mode: String,
    pub target_lufs: f64,
    pub preamp_db: f64,
    pub saturation_enabled: bool,
    pub saturation_drive: f64,
    pub saturation_mix: f64,
    pub crossfeed_enabled: bool,
    pub crossfeed_mix: f64,
    pub dynamic_loudness_enabled: bool,
    pub dynamic_loudness_strength: f64,
    pub target_samplerate: Option<u32>,
    pub resample_quality: String,
    pub use_cache: bool,
    pub preemptive_resample: bool,
    #[serde(default = "default_streaming_first_buffer")]
    pub streaming_first_buffer: bool,
    #[serde(
        default = "default_streaming_pcm_window_limit_mib",
        alias = "streaming_full_buffer_limit_mib"
    )]
    pub streaming_pcm_window_limit_mib: u64,
    pub use_next_prefetch: bool,
}

impl From<EngineSettings> for PersistentSettings {
    fn from(settings: EngineSettings) -> Self {
        Self {
            volume: settings.volume,
            device_id: settings.device_id,
            exclusive_mode: settings.exclusive_mode,
            eq_type: settings.eq_type,
            eq_enabled: settings.eq_enabled,
            eq_preamp_db: settings.eq_preamp_db,
            eq_bands: settings.eq_bands,
            fir_taps: settings.fir_taps,
            dither_enabled: settings.dither.enabled,
            output_bits: settings.output_bits,
            noise_shaper_curve: noise_shaper_curve_to_string(settings.dither.noise_shaper_curve),
            loudness_enabled: settings.loudness.enabled,
            loudness_mode: normalization_mode_to_string(settings.loudness.mode),
            target_lufs: settings.loudness.target_lufs,
            preamp_db: settings.dynamic_loudness.pre_gain_db,
            saturation_enabled: settings.saturation.enabled,
            saturation_drive: settings.saturation.drive,
            saturation_mix: settings.saturation.mix,
            crossfeed_enabled: settings.crossfeed.enabled,
            crossfeed_mix: settings.crossfeed.mix,
            dynamic_loudness_enabled: settings.dynamic_loudness.enabled,
            dynamic_loudness_strength: settings.dynamic_loudness.strength,
            target_samplerate: settings.target_samplerate,
            resample_quality: resample_quality_to_string(settings.resample_quality),
            use_cache: settings.use_cache,
            preemptive_resample: settings.preemptive_resample,
            streaming_first_buffer: settings.streaming_first_buffer,
            streaming_pcm_window_limit_mib: settings.streaming_pcm_window_limit_mib,
            use_next_prefetch: settings.use_next_prefetch,
        }
    }
}

impl From<PersistentSettings> for EngineSettings {
    fn from(settings: PersistentSettings) -> Self {
        let mut engine = EngineSettings {
            volume: settings.volume,
            device_id: settings.device_id,
            exclusive_mode: settings.exclusive_mode,
            eq_type: settings.eq_type,
            eq_enabled: settings.eq_enabled,
            eq_preamp_db: settings.eq_preamp_db,
            eq_bands: settings.eq_bands,
            fir_taps: settings.fir_taps,
            ..Default::default()
        };
        engine.dither.enabled = settings.dither_enabled;
        engine.dither.noise_shaper_curve = parse_noise_shaper_curve(&settings.noise_shaper_curve);
        engine.output_bits = settings.output_bits;
        engine.loudness.enabled = settings.loudness_enabled;
        engine.loudness.mode = parse_normalization_mode(&settings.loudness_mode);
        engine.loudness.target_lufs = settings.target_lufs;
        engine.dynamic_loudness.pre_gain_db = settings.preamp_db;
        engine.saturation.enabled = settings.saturation_enabled;
        engine.saturation.drive = settings.saturation_drive;
        engine.saturation.mix = settings.saturation_mix;
        engine.crossfeed.enabled = settings.crossfeed_enabled;
        engine.crossfeed.mix = settings.crossfeed_mix;
        engine.dynamic_loudness.enabled = settings.dynamic_loudness_enabled;
        engine.dynamic_loudness.strength = settings.dynamic_loudness_strength;
        engine.target_samplerate = settings.target_samplerate;
        engine.resample_quality = parse_resample_quality(&settings.resample_quality);
        engine.use_cache = settings.use_cache;
        engine.preemptive_resample = settings.preemptive_resample;
        engine.streaming_first_buffer = settings.streaming_first_buffer;
        engine.streaming_pcm_window_limit_mib = settings.streaming_pcm_window_limit_mib;
        engine.use_next_prefetch = settings.use_next_prefetch;
        engine.normalized()
    }
}

fn default_streaming_pcm_window_limit_mib() -> u64 {
    DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB
}

/// Persisted settings written before this field existed must still decode
/// windowed: a plain `#[serde(default)]` resolves an absent key to `false`,
/// which silently selects legacy full-buffer decoding.
fn default_streaming_first_buffer() -> bool {
    true
}

impl Default for PersistentSettings {
    fn default() -> Self {
        EngineSettings::default().into()
    }
}

/// Settings manager that handles persistence
pub struct SettingsManager {
    settings: EngineSettings,
    file_path: PathBuf,
}

impl SettingsManager {
    /// Create a new settings manager with the given file path
    pub fn new(file_path: PathBuf) -> Self {
        let loaded = EngineSettings::load_from_file(&file_path);
        Self::from_loaded(file_path, loaded, EngineSettings::from_env_defaults())
    }

    pub fn with_defaults(file_path: PathBuf, defaults: EngineSettings) -> Self {
        let loaded = EngineSettings::load_with_defaults(&file_path, defaults.clone());
        Self::from_loaded(file_path, loaded, defaults)
    }

    fn from_loaded(
        file_path: PathBuf,
        loaded: Result<EngineSettings, String>,
        defaults: EngineSettings,
    ) -> Self {
        let settings = loaded.unwrap_or_else(|e| {
            log::error!("Failed to load settings; recovering with defaults: {}", e);
            if file_path.exists() {
                let backup_path = corrupt_backup_path(&file_path);
                match std::fs::copy(&file_path, &backup_path) {
                    Ok(_) => log::warn!(
                        "Preserved unreadable settings as '{}'",
                        backup_path.display()
                    ),
                    Err(copy_error) => log::warn!(
                        "Failed to preserve unreadable settings '{}': {}",
                        file_path.display(),
                        copy_error
                    ),
                }
            }
            if let Err(save_error) = defaults.save(&file_path) {
                log::error!(
                    "Failed to persist recovered default settings '{}': {}",
                    file_path.display(),
                    save_error
                );
            }
            defaults
        });

        Self {
            settings,
            file_path,
        }
    }

    /// Save settings to file
    pub fn save(&self) -> Result<(), String> {
        self.settings.save(&self.file_path)?;
        log::debug!("Saved settings to {}", self.file_path.display());
        Ok(())
    }

    /// Get current settings
    pub fn get(&self) -> &EngineSettings {
        &self.settings
    }

    /// Update settings and save to file
    pub fn update(&mut self, update: EngineSettingsUpdate) -> Result<EngineSettings, String> {
        self.update_with_persist(update, |candidate, path| candidate.save(path))
    }

    fn update_with_persist(
        &mut self,
        update: EngineSettingsUpdate,
        persist: impl FnOnce(&EngineSettings, &Path) -> Result<(), String>,
    ) -> Result<EngineSettings, String> {
        let mut candidate = self.settings.clone();
        candidate.apply_update(update);
        persist(&candidate, &self.file_path)?;
        self.settings = candidate.clone();
        log::debug!("Saved settings to {}", self.file_path.display());
        Ok(candidate)
    }

    /// Get current engine settings
    pub fn get_settings(&self) -> EngineSettings {
        self.settings.clone()
    }
}

fn corrupt_backup_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("settings.json");
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0);
    path.with_file_name(format!("{}.{}.corrupt", file_name, timestamp))
}

/// Thread-safe settings manager wrapper
pub type SharedSettingsManager = Arc<Mutex<SettingsManager>>;

/// Create a shared settings manager
pub fn create_settings_manager(settings_path: &Path) -> SharedSettingsManager {
    Arc::new(Mutex::new(SettingsManager::new(
        settings_path.to_path_buf(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::MAX_STREAMING_PCM_WINDOW_LIMIT_MIB;

    fn unique_test_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "audio-player-settings-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock should be after epoch")
                .as_nanos()
        ))
    }

    #[test]
    fn legacy_eq_defaults_and_disabled_preamp_survive_reopen() {
        let mut value = serde_json::to_value(PersistentSettings::default()).unwrap();
        let object = value.as_object_mut().unwrap();
        object.remove("eq_enabled");
        object.remove("eq_preamp_db");
        let legacy: PersistentSettings = serde_json::from_value(value).unwrap();
        assert!(legacy.eq_enabled);
        assert_eq!(legacy.eq_preamp_db, 0.0);
        let path = unique_test_path("eq-reopen");
        let mut manager = SettingsManager::with_defaults(path.clone(), legacy.into());
        manager
            .update(EngineSettingsUpdate {
                eq_enabled: Some(false),
                eq_type: Some("FIR".into()),
                eq_preamp_db: Some(-12.0),
                eq_bands: Some(HashMap::from([
                    ("31".into(), 15.0),
                    ("16000".into(), -15.0),
                ])),
                ..Default::default()
            })
            .unwrap();
        drop(manager);
        let reopened =
            SettingsManager::with_defaults(path.clone(), EngineSettings::default()).get_settings();
        assert!(!reopened.eq_enabled);
        assert_eq!(reopened.eq_type, "FIR");
        assert_eq!(reopened.eq_preamp_db, -12.0);
        assert_eq!(reopened.eq_bands.as_ref().unwrap()["31"], 15.0);
        assert_eq!(reopened.eq_bands.as_ref().unwrap()["16000"], -15.0);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn persistent_settings_round_trips_streaming_buffer_fields() {
        let engine = EngineSettings {
            streaming_first_buffer: true,
            streaming_pcm_window_limit_mib: 128,
            ..EngineSettings::default()
        };

        let persistent = PersistentSettings::from(engine);
        assert!(persistent.streaming_first_buffer);
        assert_eq!(persistent.streaming_pcm_window_limit_mib, 128);

        let restored = EngineSettings::from(persistent);
        assert!(restored.streaming_first_buffer);
        assert_eq!(restored.streaming_pcm_window_limit_mib, 128);
    }

    #[test]
    fn persistent_settings_default_legacy_streaming_fields_to_windowed_decode() {
        let mut value = serde_json::to_value(PersistentSettings::default())
            .expect("default settings should serialize");
        let object = value
            .as_object_mut()
            .expect("settings should serialize as object");
        object.remove("streaming_first_buffer");
        object.remove("streaming_pcm_window_limit_mib");

        let settings: PersistentSettings =
            serde_json::from_value(value).expect("legacy settings should deserialize");

        // A settings file written before the field existed must keep windowed
        // decoding on: resolving an absent key to `false` would silently switch
        // every track to whole-file f64 decoding.
        assert!(settings.streaming_first_buffer);
        assert_eq!(
            settings.streaming_pcm_window_limit_mib,
            DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB
        );
    }

    #[test]
    fn persistent_settings_migrates_legacy_full_buffer_limit() {
        let mut value = serde_json::to_value(PersistentSettings::default())
            .expect("default settings should serialize");
        let object = value
            .as_object_mut()
            .expect("settings should serialize as object");
        object.remove("streaming_pcm_window_limit_mib");
        object.insert(
            "streaming_full_buffer_limit_mib".to_string(),
            serde_json::Value::from(96),
        );

        let settings: PersistentSettings =
            serde_json::from_value(value).expect("legacy settings should migrate");

        assert_eq!(settings.streaming_pcm_window_limit_mib, 96);
        let serialized =
            serde_json::to_value(settings).expect("migrated settings should serialize");
        assert_eq!(serialized["streaming_pcm_window_limit_mib"], 96);
        assert!(serialized.get("streaming_full_buffer_limit_mib").is_none());
    }

    #[test]
    fn persistent_settings_normalizes_streaming_pcm_window_limit() {
        let restored = EngineSettings::from(PersistentSettings {
            streaming_pcm_window_limit_mib: MAX_STREAMING_PCM_WINDOW_LIMIT_MIB + 1,
            ..PersistentSettings::default()
        });

        assert_eq!(
            restored.streaming_pcm_window_limit_mib,
            MAX_STREAMING_PCM_WINDOW_LIMIT_MIB.min(
                (crate::diagnostics::decode_memory_budget().limit_bytes / (1024 * 1024)) as u64
            )
        );
    }

    #[test]
    fn failed_update_keeps_in_memory_settings_unchanged() {
        let blocking_parent = unique_test_path("blocked-parent");
        std::fs::write(&blocking_parent, b"not a directory")
            .expect("blocking file should be created");
        let settings_path = blocking_parent.join("settings.json");
        let mut manager = SettingsManager::new(settings_path);
        let before = manager.get_settings();

        let result = manager.update(EngineSettingsUpdate {
            volume: Some(0.13),
            ..EngineSettingsUpdate::default()
        });

        assert!(result.is_err());
        assert!((manager.get().volume - before.volume).abs() < f32::EPSILON);
        let _ = std::fs::remove_file(blocking_parent);
    }

    #[test]
    fn failed_persist_keeps_existing_file_and_memory_unchanged() {
        let settings_path = unique_test_path("injected-persist-failure");
        let mut manager = SettingsManager::new(settings_path.clone());
        let before_settings = manager.get_settings();
        let before_file = std::fs::read(&settings_path).expect("settings file should exist");

        let result = manager.update_with_persist(
            EngineSettingsUpdate {
                volume: Some(0.13),
                ..EngineSettingsUpdate::default()
            },
            |_candidate, _path| Err("injected persistence failure".to_string()),
        );

        assert!(result.is_err());
        assert!((manager.get().volume - before_settings.volume).abs() < f32::EPSILON);
        assert_eq!(
            std::fs::read(&settings_path).expect("previous file should remain"),
            before_file
        );
        let _ = std::fs::remove_file(settings_path);
    }
}
