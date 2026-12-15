//! Versioned, bounded presentation backup. Service credentials and library data
//! are not part of the desktop preference document.
use super::Preferences;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{io::Read, path::Path};
use sumi_application::{
    application::{maintenance::PortableSettings, online::OnlineSettings},
    config::EngineSettings,
    runtime::RuntimePaths,
};
const LIMIT: u64 = 512 * 1024;
const FORMAT: &str = "sumi-gpui-preferences";
const VERSION: u32 = 3;

fn portable_preferences(mut preferences: Preferences) -> Preferences {
    preferences.image_background.path = None;
    preferences
}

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
        let (fields, online) = PortableSettings::capture(audio, online)?.values()?;
        let domains = [
            ("audio".into(), fields),
            ("online".into(), online),
            ("search_history".into(), serde_json::to_value(history)?),
        ]
        .into_iter()
        .collect();
        let backup = Self {
            format: FORMAT.into(),
            version: VERSION,
            preferences: portable_preferences(preferences),
            domains,
        };
        backup.validate()?;
        Ok(backup)
    }

    fn service_settings(&self) -> Result<PortableSettings> {
        Ok(PortableSettings::parse(
            self.domains
                .get("audio")
                .context(crate::tm!("preferences.audio_settings_are_missing"))?,
            self.domains
                .get("online")
                .context(crate::tm!("preferences.online_settings_are_missing"))?,
        )?)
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
        self.service_settings()?;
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
        let history = self
            .domains
            .get("search_history")
            .context(crate::tm!("preferences.search_history_is_missing"))?;
        self.service_settings()?.restore(paths)?;
        crate::json_store::write(&paths.app_data_dir.join("search-history.json"), history)?;
        let preferences = portable_preferences(self.preferences.clone());
        crate::json_store::write(&paths.app_data_dir.join("preferences.json"), &preferences)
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
            EngineSettings {
                transition_mode: sumi_application::config::TransitionMode::Crossfade,
                crossfade_duration_ms: 1_500,
                ..EngineSettings::application_defaults()
            },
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
        let (audio, _) = restored.service_settings().unwrap().values().unwrap();
        assert_eq!(audio["transition_mode"], "crossfade");
        assert_eq!(audio["crossfade_duration_ms"], 1_500);
    }

    #[test]
    fn captured_backups_are_portable_without_wallpaper_paths() {
        let mut preferences = Preferences::default();
        preferences.image_background.path =
            Some(std::path::PathBuf::from("C:/private/wallpaper.png"));
        let backup = Backup::capture(
            preferences,
            EngineSettings::application_defaults(),
            OnlineSettings::default(),
            Vec::new(),
        )
        .unwrap();
        assert!(backup.preferences.image_background.path.is_none());
        let document = serde_json::to_value(backup).unwrap();
        assert_eq!(
            document["preferences"]["image_background"]["path"],
            Value::Null
        );
    }

    #[test]
    fn backup_requires_complete_current_online_settings() {
        let backup = Backup::capture(
            Preferences::default(),
            EngineSettings::application_defaults(),
            OnlineSettings::default(),
            Vec::new(),
        )
        .unwrap();
        let document = serde_json::to_value(backup).unwrap();
        for field in ["ncm_scrobble_enabled", "ncm_scrobble_mode", "default_level"] {
            let mut incomplete = document.clone();
            incomplete["online"].as_object_mut().unwrap().remove(field);
            assert!(
                decode(&serde_json::to_vec(&incomplete).unwrap()).is_err(),
                "{field}"
            );
        }
    }

    #[test]
    fn previous_backup_versions_are_rejected() {
        for version in [1, 2] {
            let document = serde_json::json!({
                "format": FORMAT,
                "version": version,
                "preferences": {}
            });
            assert!(decode(&serde_json::to_vec(&document).unwrap()).is_err());
        }
    }

    #[test]
    fn reject_unrelated_oversized_and_future_documents() {
        assert!(decode(br#"{}"#).is_err());
        assert!(
            decode(br#"{"format":"sumi-gpui-preferences","version":3,"preferences":{}}"#).is_err()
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
        future["version"] = 4.into();
        assert!(decode(&serde_json::to_vec(&future).unwrap()).is_err());
    }
}
