//! Audio Engine Settings Persistence
//!
//! Handles saving and loading user preferences to a JSON file.

use crate::config::{EngineSettings, EngineSettingsUpdate};
use parking_lot::Mutex;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub fn load_or_create(path: &Path, defaults: EngineSettings) -> Result<EngineSettings, String> {
    if !path.exists() {
        let settings = defaults.normalized();
        save(path, &settings)?;
        return Ok(settings);
    }
    let content = fs::read_to_string(path)
        .map_err(|error| format!("Read engine settings '{}': {error}", path.display()))?;
    let settings: EngineSettings = serde_json::from_str(&content)
        .map_err(|error| format!("Parse engine settings '{}': {error}", path.display()))?;
    Ok(settings.normalized())
}

pub fn save(path: &Path, settings: &EngineSettings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "Failed to create settings directory '{}': {}",
                parent.display(),
                e
            )
        })?;
    }

    let mut content = serde_json::to_string_pretty(&settings.clone().normalized())
        .map_err(|e| format!("Failed to serialize engine settings: {}", e))?;
    content.push('\n');
    crate::atomic_file::write(path, content.as_bytes())
}

/// Settings manager that handles persistence
pub struct SettingsManager {
    settings: EngineSettings,
    file_path: PathBuf,
}

impl SettingsManager {
    pub fn with_defaults(file_path: PathBuf, defaults: EngineSettings) -> Self {
        let defaults = defaults.normalized();
        let loaded = load_or_create(&file_path, defaults.clone());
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
            if let Err(save_error) = save(&file_path, &defaults) {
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
        save(&self.file_path, &self.settings)?;
        log::debug!("Saved settings to {}", self.file_path.display());
        Ok(())
    }

    /// Get current settings
    pub fn get(&self) -> &EngineSettings {
        &self.settings
    }

    /// Update settings and save to file
    pub fn update(&mut self, update: EngineSettingsUpdate) -> Result<EngineSettings, String> {
        self.update_with_persist(update, |candidate, path| save(path, candidate))
    }

    fn update_with_persist(
        &mut self,
        update: EngineSettingsUpdate,
        persist: impl FnOnce(&EngineSettings, &Path) -> Result<(), String>,
    ) -> Result<EngineSettings, String> {
        let mut candidate = self.settings.clone();
        candidate.apply_update(update)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{EngineSettings, EqType};
    use std::{collections::HashMap, env, fs};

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
    fn disabled_eq_and_preamp_survive_reopen() {
        assert!(!EngineSettings::default().eq_enabled);
        assert!(!EngineSettings::application_defaults().eq_enabled);
        let path = unique_test_path("eq-reopen");
        let mut manager = SettingsManager::with_defaults(path.clone(), EngineSettings::default());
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
        assert_eq!(reopened.eq_type, EqType::Fir);
        assert_eq!(reopened.eq_preamp_db, -12.0);
        assert_eq!(reopened.eq_bands.as_ref().unwrap()["31"], 15.0);
        assert_eq!(reopened.eq_bands.as_ref().unwrap()["16000"], -15.0);
        let mut manager = SettingsManager::with_defaults(path.clone(), EngineSettings::default());
        manager
            .update(EngineSettingsUpdate {
                eq_enabled: Some(true),
                ..Default::default()
            })
            .unwrap();
        drop(manager);
        assert!(
            SettingsManager::with_defaults(path.clone(), EngineSettings::default())
                .get_settings()
                .eq_enabled
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn bootstrap_defaults_seed_recovery_but_existing_settings_win() {
        let path = unique_test_path("environment-precedence");
        let defaults = EngineSettings {
            streaming_pcm_window_limit_mib: 321,
            ..EngineSettings::application_defaults()
        }
        .normalized();
        let missing_expected = defaults.clone().normalized().streaming_pcm_window_limit_mib;

        let seeded = SettingsManager::with_defaults(path.clone(), defaults.clone());
        assert_eq!(
            seeded.get().streaming_pcm_window_limit_mib,
            missing_expected
        );
        drop(seeded);

        save(
            &path,
            &EngineSettings {
                volume: 0.42,
                streaming_pcm_window_limit_mib: 0,
                ..EngineSettings::default()
            },
        )
        .expect("persist explicit settings fixture");
        let existing = SettingsManager::with_defaults(path.clone(), defaults.clone());
        assert_eq!(existing.get().volume, 0.42);
        assert_eq!(existing.get().streaming_pcm_window_limit_mib, 0);
        drop(existing);

        std::fs::write(&path, b"not valid JSON").expect("corrupt settings fixture");
        let recovered = SettingsManager::with_defaults(path.clone(), defaults.clone());
        assert_eq!(
            recovered.get().streaming_pcm_window_limit_mib,
            defaults.streaming_pcm_window_limit_mib
        );
        drop(recovered);

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(corrupt_backup_path(&path));
    }

    #[test]
    fn failed_update_keeps_in_memory_settings_unchanged() {
        let blocking_parent = unique_test_path("blocked-parent");
        std::fs::write(&blocking_parent, b"not a directory")
            .expect("blocking file should be created");
        let settings_path = blocking_parent.join("settings.json");
        let mut manager =
            SettingsManager::with_defaults(settings_path, EngineSettings::application_defaults());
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
        let mut manager = SettingsManager::with_defaults(
            settings_path.clone(),
            EngineSettings::application_defaults(),
        );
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
    fn unique_settings_path(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time should be after UNIX_EPOCH")
            .as_nanos();
        env::temp_dir().join(format!("audio_engine_{name}_{nanos}.json"))
    }

    #[test]
    fn old_eq_json_defaults_disabled_and_keeps_curve_on_restart() {
        let path = unique_settings_path("legacy-eq");
        let mut value = serde_json::to_value(EngineSettings {
            eq_bands: Some(HashMap::from([
                ("31".into(), 15.0),
                ("16000".into(), -15.0),
            ])),
            ..Default::default()
        })
        .unwrap();
        let object = value.as_object_mut().unwrap();
        object.remove("eq_enabled");
        object.remove("eq_preamp_db");
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let loaded = load_or_create(&path, EngineSettings::application_defaults()).unwrap();
        assert!(!loaded.eq_enabled);
        assert_eq!(loaded.eq_preamp_db, 0.0);
        assert_eq!(loaded.eq_bands.as_ref().unwrap()["31"], 15.0);
        assert_eq!(loaded.eq_bands.as_ref().unwrap()["16000"], -15.0);
        save(&path, &loaded).unwrap();
        assert!(
            !load_or_create(&path, EngineSettings::application_defaults())
                .unwrap()
                .eq_enabled
        );
        fs::remove_file(path).expect("remove legacy EQ settings fixture");
    }

    #[test]
    fn engine_settings_round_trips_json() {
        let path = unique_settings_path("roundtrip");
        let mut settings = EngineSettings {
            volume: 0.42,
            ..Default::default()
        };
        settings.dynamic_loudness.enabled = true;

        save(&path, &settings).expect("settings should save");
        let loaded = load_or_create(&path, EngineSettings::application_defaults())
            .expect("settings should load");
        fs::remove_file(&path).expect("remove settings round-trip fixture");

        assert!((loaded.volume - 0.42).abs() < f32::EPSILON);
        assert!(loaded.dynamic_loudness.enabled);
    }

    #[test]
    fn engine_settings_missing_file_bootstraps_default_file() {
        let path = unique_settings_path("missing");
        let settings = load_or_create(&path, EngineSettings::application_defaults())
            .expect("missing settings should bootstrap");
        let exists = path.exists();
        fs::remove_file(&path).expect("remove bootstrapped settings fixture");

        assert!(exists);
        assert_eq!(settings.output_bits, 24);
    }
}
