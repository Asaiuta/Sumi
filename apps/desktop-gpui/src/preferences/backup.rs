//! Versioned, bounded presentation backup. Service credentials and library data
//! are not part of the desktop preference document.
use super::Preferences;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{io::Read, path::Path};
use sumi_application::{
    application::online::OnlineSettings, config::EngineSettings, runtime::RuntimePaths,
};
const LIMIT: u64 = 512 * 1024;
const FORMAT: &str = "sumi-gpui-preferences";
const VERSION: u32 = 2;
const PORTABLE: &[&str] = &[
    "resample_quality",
    "phase_response",
    "preemptive_resample",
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
            version: VERSION,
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
            self.format == FORMAT && self.version == VERSION,
            crate::tr!("preferences.unsupported_backup_format_or_version")
        );
        crate::json_store::check_size(&self.preferences)?;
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
        let online = self
            .domains
            .get("online")
            .context(crate::tm!("preferences.online_settings_are_missing"))?;
        let history = self
            .domains
            .get("search_history")
            .context(crate::tm!("preferences.search_history_is_missing"))?;
        let current = sumi_application::settings::load_or_create(
            &paths.settings_path,
            EngineSettings::application_defaults(),
        )
        .map_err(anyhow::Error::msg)?;
        sumi_application::settings::save(&paths.settings_path, &self.audio(current)?)
            .map_err(anyhow::Error::msg)?;
        crate::json_store::write(
            &paths
                .app_data_dir
                .join(sumi_application::runtime::FILE_ONLINE_SETTINGS),
            online,
        )?;
        crate::json_store::write(&paths.app_data_dir.join("search-history.json"), history)?;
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
    let backup: Backup = serde_json::from_slice(bytes)
        .context(crate::tm!("preferences.unrecognized_backup_file"))?;
    backup.validate()?;
    Ok(backup)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_backup_round_trips_all_settings() {
        let backup = Backup::capture(
            Preferences::default(),
            EngineSettings::application_defaults(),
            OnlineSettings::default(),
            vec!["search term".into()],
        )
        .unwrap();
        let restored = decode(&serde_json::to_vec(&backup).unwrap()).unwrap();

        assert_eq!(restored.version, VERSION);
        assert!(restored.preferences == Preferences::default());
        assert_eq!(
            restored.domains["search_history"],
            serde_json::json!(["search term"])
        );
    }

    #[test]
    fn version_one_backup_is_rejected() {
        assert!(
            decode(br#"{"format":"sumi-gpui-preferences","version":1,"preferences":{}}"#).is_err()
        );
    }

    #[test]
    fn reject_unrelated_oversized_and_future_documents() {
        assert!(decode(br#"{}"#).is_err());
        assert!(
            decode(br#"{"format":"sumi-gpui-preferences","version":2,"preferences":{}}"#).is_err()
        );
        assert!(decode(&vec![b' '; LIMIT as usize + 1]).is_err());
        let mut future = serde_json::to_value(
            Backup::capture(
                Preferences::default(),
                EngineSettings::application_defaults(),
                OnlineSettings::default(),
                vec![],
            )
            .unwrap(),
        )
        .unwrap();
        future["version"] = 3.into();
        assert!(decode(&serde_json::to_vec(&future).unwrap()).is_err());
    }
}
