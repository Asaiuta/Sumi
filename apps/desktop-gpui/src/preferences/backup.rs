//! Versioned, bounded presentation backup. Service credentials and library data
//! are not part of the desktop preference document.
use super::Preferences;
use anyhow::{Context, Result, ensure};
use lyne_app::{
    application::online::OnlineSettings, config::EngineSettings, runtime::RuntimePaths,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{io::Read, path::Path};
const LIMIT: u64 = 512 * 1024;
const FORMAT: &str = "splayer-gpui-preferences";
const PORTABLE: &[&str] = &[
    "resample_quality",
    "phase_response",
    "use_cache",
    "preemptive_resample",
    "streaming_first_buffer",
    "streaming_pcm_window_limit_mib",
    "use_next_prefetch",
    "eq_type",
    "eq_enabled",
    "eq_preamp_db",
    "volume",
    "loudness",
    "dynamic_loudness",
    "saturation",
    "crossfeed",
    "dither",
    "eq_bands",
    "fir_taps",
    "output_bits",
];
#[derive(Serialize, Deserialize)]
pub struct Backup {
    format: String,
    version: u32,
    preferences: Preferences,
    #[serde(flatten)]
    domains: Map<String, Value>,
}

impl Backup {
    pub fn capture(
        preferences: Preferences,
        audio: EngineSettings,
        online: OnlineSettings,
        history: Vec<String>,
    ) -> Result<Self> {
        let mut fields = serde_json::to_value(audio)?;
        fields
            .as_object_mut()
            .context(crate::tm!("preferences.invalid_audio_settings_format"))?
            .retain(|key, _| PORTABLE.contains(&key.as_str()));
        let domains = [
            ("audio".into(), fields),
            ("online".into(), serde_json::to_value(online)?),
            ("search_history".into(), serde_json::to_value(history)?),
        ]
        .into_iter()
        .collect();
        let backup = Self {
            format: FORMAT.into(),
            version: 2,
            preferences,
            domains,
        };
        backup.validate()?;
        Ok(backup)
    }

    fn audio(&self, base: EngineSettings) -> Result<EngineSettings> {
        let fields = self
            .domains
            .get("audio")
            .and_then(Value::as_object)
            .context(crate::tm!("preferences.audio_settings_are_missing"))?;
        ensure!(
            fields.len() == PORTABLE.len() && PORTABLE.iter().all(|key| fields.contains_key(*key)),
            crate::tr!("preferences.invalid_audio_settings_field")
        );
        let mut value = serde_json::to_value(base)?;
        value.as_object_mut().unwrap().extend(fields.clone());
        let settings: EngineSettings = serde_json::from_value(value.clone())?;
        let settings = settings.normalized();
        ensure!(
            serde_json::to_value(&settings)? == value
                && matches!(settings.eq_type.as_str(), "IIR" | "FIR")
                && matches!(settings.output_bits, 16 | 24 | 32)
                && settings.fir_taps != Some(0),
            crate::tr!("preferences.invalid_audio_settings_value")
        );
        Ok(settings)
    }

    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.format == FORMAT && matches!(self.version, 1 | 2),
            crate::tr!("preferences.unsupported_backup_format_or_version")
        );
        crate::json_store::check_size(&self.preferences)?;
        if self.version == 1 {
            return Ok(());
        }
        let mut normalized = self.preferences.clone();
        normalized.normalize();
        ensure!(
            normalized == self.preferences,
            crate::tr!("preferences.invalid_desktop_settings_value")
        );
        ensure!(
            self.domains.len() == 3,
            crate::tr!("preferences.invalid_backup_settings_section")
        );
        self.audio(EngineSettings::application_defaults())?;
        let online = self
            .domains
            .get("online")
            .context(crate::tm!("preferences.online_settings_are_missing"))?;
        let parsed: OnlineSettings = serde_json::from_value(online.clone())?;
        ensure!(
            parsed.valid_for_backup() && serde_json::to_value(parsed)? == *online,
            crate::tr!("preferences.invalid_online_settings_value")
        );
        let history: Vec<String> = serde_json::from_value(
            self.domains
                .get("search_history")
                .context(crate::tm!("preferences.search_history_is_missing"))?
                .clone(),
        )?;
        ensure!(
            crate::search::history::normalize(history.iter().cloned()) == history,
            crate::tr!("preferences.invalid_search_history")
        );
        crate::json_store::check_size(&history)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        crate::json_store::write_bounded(path, self, LIMIT)
    }

    pub fn apply(&self, paths: &RuntimePaths) -> Result<()> {
        if self.version == 2 {
            let current = EngineSettings::load_with_defaults(
                &paths.settings_path,
                EngineSettings::application_defaults(),
            )
            .map_err(anyhow::Error::msg)?;
            self.audio(current)?
                .save(&paths.settings_path)
                .map_err(anyhow::Error::msg)?;
            crate::json_store::write(
                &paths
                    .app_data_dir
                    .join(lyne_app::runtime::FILE_ONLINE_SETTINGS),
                &self.domains["online"],
            )?;
            crate::json_store::write(
                &paths.app_data_dir.join("search-history.json"),
                &self.domains["search_history"],
            )?;
        }
        crate::json_store::write(
            &paths.app_data_dir.join("preferences.json"),
            &self.preferences,
        )
    }
}

pub fn load(path: &Path) -> Result<Backup> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    decode(&bytes)
}
fn decode(bytes: &[u8]) -> Result<Backup> {
    ensure!(
        bytes.len() as u64 <= LIMIT,
        crate::tr!("preferences.the_backup_exceeds_the_512_kib_limit")
    );
    let mut backup: Backup = serde_json::from_slice(bytes)
        .context(crate::tm!("preferences.unrecognized_backup_file"))?;
    if backup.version == 1 {
        backup.preferences.normalize();
        backup.domains.clear();
    }
    backup.validate()?;
    Ok(backup)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spectrum_preferences_default_safely_and_survive_normalized_backup_round_trip() {
        let legacy =
            decode(br#"{"format":"splayer-gpui-preferences","version":1,"preferences":{}}"#)
                .unwrap()
                .preferences;
        assert!(!legacy.spectrum_enabled);
        assert_eq!(legacy.spectrum_bar_width, 4);
        assert!(!legacy.spectrum_reverse);
        assert!(legacy.taskbar_cover_preview);

        for (width, expected) in [(0, 1), (4, 4), (255, 12)] {
            let document = serde_json::json!({
                "format": "splayer-gpui-preferences",
                "version": 1,
                "preferences": {
                    "spectrum_enabled": true,
                    "spectrum_bar_width": width,
                    "spectrum_reverse": true,
                    "reduce_motion": true,
                }
            });
            let restored = decode(&serde_json::to_vec(&document).unwrap())
                .unwrap()
                .preferences;
            assert_eq!(restored.spectrum_bar_width, expected);
            let round_trip = decode(
                &serde_json::to_vec(&Backup {
                    format: "splayer-gpui-preferences".into(),
                    version: 1,
                    preferences: restored,
                    domains: Map::new(),
                })
                .unwrap(),
            )
            .unwrap()
            .preferences;
            assert!(round_trip.spectrum_enabled);
            assert_eq!(round_trip.spectrum_bar_width, expected);
            assert!(round_trip.spectrum_reverse);
            assert!(round_trip.reduce_motion);
        }
    }

    #[test]
    fn reject_unrelated_oversized_and_future_documents() {
        assert!(decode(br#"{}"#).is_err());
        assert!(
            decode(br#"{"format":"splayer-gpui-preferences","version":2,"preferences":{}}"#)
                .is_err()
        );
        assert!(decode(&vec![b' '; LIMIT as usize + 1]).is_err());
        let input = br#"{"format":"splayer-gpui-preferences","version":1,"preferences":{"cover_ratio":20,"remember_window_state":false}}"#;
        let restored = decode(input).unwrap().preferences;
        assert_eq!(restored.cover_ratio, 0.6);
        assert!(!restored.remember_window_state);
        assert!(restored.system_media_controls);
        assert!(restored.taskbar_progress);
        let mut preferences = restored;
        preferences.system_media_controls = false;
        preferences.taskbar_progress = false;
        let round_trip = decode(
            &serde_json::to_vec(&Backup {
                format: "splayer-gpui-preferences".into(),
                version: 1,
                preferences,
                domains: Map::new(),
            })
            .unwrap(),
        )
        .unwrap()
        .preferences;
        assert!(!round_trip.system_media_controls);
        assert!(!round_trip.taskbar_progress);
    }
}
