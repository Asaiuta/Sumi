//! Application-level online settings (NetEase Cloud Music resolve/cache).
//!
//! Deliberately separate from `EngineSettings`, which map
//! to the audio-engine-core DSP config (a git dependency). These knobs are app
//! concerns — online audio cache, quality fallback, trial playback — so they
//! live in their own JSON file and manager.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NcmScrobbleMode {
    #[default]
    Legacy,
    Ncbl,
}

impl NcmScrobbleMode {
    pub const ALL: [Self; 2] = [Self::Legacy, Self::Ncbl];

    pub const fn index(self) -> usize {
        match self {
            Self::Legacy => 0,
            Self::Ncbl => 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OnlineSettings {
    /// Cache resolved NCM streams to disk for instant re-play.
    pub cache_enabled: bool,
    /// Byte budget for the online audio cache (LRU eviction beyond this).
    pub cache_max_bytes: u64,
    pub motion_cover_cache_mib: u16,
    /// Descend the quality ladder when the requested tier is unavailable.
    pub quality_fallback_enabled: bool,
    /// Allow playing trial-only (grey) previews instead of treating them as
    /// unavailable.
    pub allow_trial_playback: bool,
    pub ncm_scrobble_enabled: bool,
    pub ncm_scrobble_mode: NcmScrobbleMode,
    /// Quality tier used when a resolve request does not specify one.
    pub default_level: String,
}

impl Default for OnlineSettings {
    fn default() -> Self {
        Self {
            cache_enabled: true,
            cache_max_bytes: audio_cache::DEFAULT_NCM_AUDIO_CACHE_MAX_BYTES,
            motion_cover_cache_mib: super::cache::DEFAULT_MOTION_COVER_LIMIT_MIB,
            quality_fallback_enabled: true,
            allow_trial_playback: false,
            ncm_scrobble_enabled: false,
            ncm_scrobble_mode: NcmScrobbleMode::Legacy,
            default_level: "exhigh".to_string(),
        }
    }
}

impl OnlineSettings {
    pub(super) fn motion_cover_limit(&self) -> u16 {
        let value = self.motion_cover_cache_mib;
        if super::cache::MOTION_COVER_LIMITS_MIB.contains(&value) {
            value
        } else {
            super::cache::DEFAULT_MOTION_COVER_LIMIT_MIB
        }
    }

    pub fn valid_for_backup(&self) -> bool {
        (1024_u64.pow(3)..=50 * 1024_u64.pow(3)).contains(&self.cache_max_bytes)
            && super::cache::MOTION_COVER_LIMITS_MIB.contains(&self.motion_cover_cache_mib)
            && quality::quality_rank(&self.default_level).is_some()
    }
}

pub(crate) mod audio_cache;
pub(crate) mod quality;

/// Confirmed provider levels for recent resolutions. The source must match
/// the loaded track since quality preferences and fallback can change per URL.
#[derive(Default)]
pub(super) struct StreamQualities(
    std::collections::VecDeque<(crate::TrackId, String, crate::stream_quality::StreamQuality)>,
);

impl StreamQualities {
    pub(super) fn insert(
        &mut self,
        track: crate::TrackId,
        path: String,
        quality: crate::stream_quality::StreamQuality,
    ) {
        self.0.retain(|(id, old, _)| *id != track || old != &path);
        self.0.push_back((track, path, quality));
        if self.0.len() > 128 {
            self.0.pop_front();
        }
    }

    pub(super) fn get(
        &self,
        track: crate::TrackId,
        path: &str,
    ) -> Option<crate::stream_quality::StreamQuality> {
        self.0
            .iter()
            .rev()
            .find_map(|(id, resolved_path, quality)| {
                let same_path = resolved_path == path
                    || (!crate::source_policy::looks_like_http_url(resolved_path)
                        && !crate::source_policy::looks_like_http_url(path)
                        && super::playback::source_access::same_media_identity(
                            resolved_path,
                            path,
                        ));
                (*id == track && same_path).then_some(*quality)
            })
    }
}
use super::{AppError, AppServices, changes::Domain, jobs::Ticket};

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

    pub fn change_settings(
        &self,
        edit: impl FnOnce(&mut OnlineSettings) + Send + 'static,
    ) -> Result<Ticket<OnlineSettings>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let saved = owned
                .online
                .online_settings
                .change(
                    |next| {
                        edit(next);
                        Ok(())
                    },
                    |settings| {
                        owned
                            .online
                            .ncm_audio_cache
                            .set_config(settings.cache_enabled, settings.cache_max_bytes);
                        if !settings.ncm_scrobble_enabled {
                            owned.playback.ncm_scrobble.lock().discard_sessions();
                        }
                    },
                )
                .map_err(AppError::Failed)?;
            owned.changes.publish(&[Domain::Providers]);
            Ok(saved)
        })
    }

    pub fn save_settings(
        &self,
        settings: OnlineSettings,
    ) -> Result<Ticket<OnlineSettings>, AppError> {
        self.change_settings(move |next| *next = settings)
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
        assert_eq!(s.ncm_scrobble_mode, NcmScrobbleMode::Legacy);
        assert_eq!(s.default_level, "exhigh");
    }

    #[test]
    fn ordered_field_changes_preserve_quality_and_revoke_old_scrobbles() {
        let (state, path) =
            super::super::test_support::playback_test_state("online-settings-change");
        let service = AppServices::from_state(&state).online();
        let generation = state.playback.ncm_scrobble.lock().generation;
        let first = service
            .change_settings(|s| s.ncm_scrobble_enabled = false)
            .unwrap();
        let next = service
            .change_settings(|s| s.default_level = "lossless".into())
            .unwrap();
        assert!(!first.blocking_result().unwrap().ncm_scrobble_enabled);
        let saved = next.blocking_result().unwrap();
        assert_eq!(saved.default_level, "lossless");
        assert!(!saved.ncm_scrobble_enabled);
        service
            .change_settings(|s| s.ncm_scrobble_enabled = true)
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_ne!(state.playback.ncm_scrobble.lock().generation, generation);
        drop(state);
        let _ = std::fs::remove_dir_all(path);
    }

    #[test]
    fn load_missing_file_returns_defaults() {
        let path = std::env::temp_dir().join("sumi_online_settings_missing.json");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            crate::application::settings_file::SettingsFile::<OnlineSettings>::load(path.clone())
                .get(),
            OnlineSettings::default()
        );
    }

    #[test]
    fn update_round_trips_through_disk() {
        let path =
            std::env::temp_dir().join(format!("sumi_online_settings_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let manager =
            crate::application::settings_file::SettingsFile::<OnlineSettings>::load(path.clone());

        let next = OnlineSettings {
            allow_trial_playback: true,
            ncm_scrobble_mode: NcmScrobbleMode::Ncbl,
            default_level: "lossless".into(),
            cache_enabled: false,
            ..Default::default()
        };
        manager.update(next.clone(), |_| {}).unwrap();

        // Reloading from disk preserves the change.
        let reloaded =
            crate::application::settings_file::SettingsFile::<OnlineSettings>::load(path.clone());
        assert_eq!(reloaded.get(), next);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn persisted_settings_require_the_current_document() {
        let partial = serde_json::json!({ "allow_trial_playback": true });
        assert!(serde_json::from_value::<OnlineSettings>(partial).is_err());
        let current = OnlineSettings::default();
        let document = serde_json::to_value(&current).unwrap();
        assert_eq!(
            serde_json::from_value::<OnlineSettings>(document).unwrap(),
            current
        );
        let mut missing_mode = serde_json::to_value(&current).unwrap();
        missing_mode
            .as_object_mut()
            .unwrap()
            .remove("ncm_scrobble_mode");
        assert!(serde_json::from_value::<OnlineSettings>(missing_mode).is_err());
    }

    #[test]
    fn failed_replace_keeps_memory_and_does_not_apply_runtime_config() {
        let path = std::env::temp_dir().join(format!(
            "sumi-online-replace-failure-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        let manager =
            crate::application::settings_file::SettingsFile::<OnlineSettings>::load(path.clone());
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
            std::env::temp_dir().join(format!("sumi-online-locked-{}.json", rand::random::<u64>()));
        let before = OnlineSettings::default();
        crate::application::settings_file::SettingsFile::<OnlineSettings>::load(path.clone())
            .update(before.clone(), |_| {})
            .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let manager =
            crate::application::settings_file::SettingsFile::<OnlineSettings>::load(path.clone());
        // Deny replacement while still allowing reads of the previous file.
        let guard = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        let mut applied = false;
        assert!(
            manager
                .update(
                    OnlineSettings {
                        cache_enabled: false,
                        ..before.clone()
                    },
                    |_| applied = true
                )
                .is_err()
        );
        assert_eq!(manager.get(), before);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(!applied);
        drop(guard);
        std::fs::remove_file(path).unwrap();
    }
}
