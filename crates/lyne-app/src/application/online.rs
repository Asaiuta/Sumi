//! Application-level online settings (NetEase Cloud Music resolve/cache).
//!
//! Deliberately separate from `EngineSettings` / `PersistentSettings`, which map
//! to the audio-engine-core DSP config (a git dependency). These knobs are app
//! concerns — online audio cache, quality fallback, trial playback — so they
//! live in their own JSON file and manager.

use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnlineSettings {
    /// Cache resolved NCM streams to disk for instant re-play.
    pub cache_enabled: bool,
    /// Byte budget for the online audio cache (LRU eviction beyond this).
    pub cache_max_bytes: u64,
    /// Descend the quality ladder when the requested tier is unavailable.
    pub quality_fallback_enabled: bool,
    /// Allow playing trial-only (grey) previews instead of treating them as
    /// unavailable.
    pub allow_trial_playback: bool,
    /// Quality tier used when a resolve request does not specify one.
    pub default_level: String,
}

impl Default for OnlineSettings {
    fn default() -> Self {
        Self {
            cache_enabled: true,
            cache_max_bytes: audio_cache::DEFAULT_NCM_AUDIO_CACHE_MAX_BYTES,
            quality_fallback_enabled: true,
            allow_trial_playback: false,
            default_level: "exhigh".to_string(),
        }
    }
}

impl OnlineSettings {
    fn load_from_file(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
                log::warn!("Invalid online settings ({}); using defaults", err);
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize online settings: {e}"))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "Failed to create online settings directory '{}': {e}",
                    parent.display()
                )
            })?;
        }
        crate::config::atomic_write_settings(path, text.as_bytes())
    }
}

/// Thread-safe holder that persists changes to disk.
pub struct OnlineSettingsManager {
    settings: Mutex<OnlineSettings>,
    path: PathBuf,
}

impl OnlineSettingsManager {
    pub fn load(path: PathBuf) -> Self {
        let settings = OnlineSettings::load_from_file(&path);
        Self {
            settings: Mutex::new(settings),
            path,
        }
    }

    pub fn get(&self) -> OnlineSettings {
        self.settings.lock().clone()
    }

    /// Serialize persistence and runtime publication so a slower writer cannot
    /// publish an older cache configuration after a newer successful write.
    pub fn update(
        &self,
        next: OnlineSettings,
        apply: impl FnOnce(&OnlineSettings),
    ) -> Result<OnlineSettings, String> {
        let mut guard = self.settings.lock();
        next.save(&self.path)?;
        *guard = next.clone();
        apply(&next);
        Ok(next)
    }
}

pub(crate) mod audio_cache;
pub(crate) mod quality;
use super::{changes::Domain, jobs::Ticket, AppError, AppServices};

#[derive(Clone)]
pub struct OnlineService(AppServices);

impl OnlineService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn settings(&self) -> Result<Ticket<OnlineSettings>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state
            .control
            .submit(move || Ok(owned.online.online_settings.get()))
    }

    pub fn save_settings(
        &self,
        settings: OnlineSettings,
    ) -> Result<Ticket<OnlineSettings>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let saved = owned
                .online
                .online_settings
                .update(settings, |settings| {
                    owned
                        .online
                        .ncm_audio_cache
                        .set_config(settings.cache_enabled, settings.cache_max_bytes);
                })
                .map_err(AppError::Failed)?;
            owned.changes.publish(&[Domain::Providers]);
            Ok(saved)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_online_settings_are_safe() {
        let s = OnlineSettings::default();
        assert!(s.cache_enabled);
        assert!(s.quality_fallback_enabled);
        assert!(!s.allow_trial_playback);
        assert_eq!(s.default_level, "exhigh");
    }

    #[test]
    fn load_missing_file_returns_defaults() {
        let path = std::env::temp_dir().join("lyne_online_settings_missing.json");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            OnlineSettings::load_from_file(&path),
            OnlineSettings::default()
        );
    }

    #[test]
    fn update_round_trips_through_disk() {
        let path =
            std::env::temp_dir().join(format!("lyne_online_settings_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let manager = OnlineSettingsManager::load(path.clone());

        let next = OnlineSettings {
            allow_trial_playback: true,
            default_level: "lossless".into(),
            cache_enabled: false,
            ..Default::default()
        };
        manager.update(next.clone(), |_| {}).unwrap();

        // Reloading from disk preserves the change.
        let reloaded = OnlineSettingsManager::load(path.clone());
        assert_eq!(reloaded.get(), next);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn unknown_fields_and_partial_json_fall_back_to_defaults_per_field() {
        // `#[serde(default)]` fills omitted fields.
        let partial = serde_json::json!({ "allow_trial_playback": true }).to_string();
        let parsed: OnlineSettings = serde_json::from_str(&partial).unwrap();
        assert!(parsed.allow_trial_playback);
        assert!(parsed.cache_enabled); // defaulted
        assert_eq!(parsed.default_level, "exhigh"); // defaulted
    }

    #[test]
    fn failed_replace_keeps_memory_and_does_not_apply_runtime_config() {
        let path = std::env::temp_dir().join(format!(
            "lyne-online-replace-failure-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        let manager = OnlineSettingsManager::load(path.clone());
        let before = manager.get();
        let next = OnlineSettings {
            cache_enabled: false,
            ..before.clone()
        };
        let mut applied = false;
        assert!(manager.update(next, |_| applied = true).is_err());
        assert_eq!(manager.get(), before);
        assert!(!applied);
        assert!(path.is_dir());
        std::fs::remove_dir(path).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn failed_atomic_replace_preserves_existing_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let path =
            std::env::temp_dir().join(format!("lyne-online-locked-{}.json", rand::random::<u64>()));
        let before = OnlineSettings::default();
        before.save(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let manager = OnlineSettingsManager::load(path.clone());
        // Deny replacement while still allowing reads of the previous file.
        let guard = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        let mut applied = false;
        assert!(manager
            .update(
                OnlineSettings {
                    cache_enabled: false,
                    ..before.clone()
                },
                |_| applied = true
            )
            .is_err());
        assert_eq!(manager.get(), before);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(!applied);
        drop(guard);
        std::fs::remove_file(path).unwrap();
    }
}
