use serde::{Deserialize, Serialize};

use super::settings_file::SettingsFile;

pub(crate) const FILE_LASTFM_SETTINGS: &str = "lastfm-settings.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastFmSettings {
    pub enabled: bool,
    pub scrobble_enabled: bool,
    pub now_playing_enabled: bool,
    pub love_sync_enabled: bool,
}

impl Default for LastFmSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            scrobble_enabled: true,
            now_playing_enabled: true,
            love_sync_enabled: false,
        }
    }
}

pub(crate) type Store = SettingsFile<LastFmSettings>;

#[cfg(test)]
mod tests {
    use super::{LastFmSettings, Store};

    #[test]
    fn defaults_keep_reporting_opt_in_and_love_sync_off() {
        let settings = LastFmSettings::default();
        assert!(!settings.enabled);
        assert!(settings.scrobble_enabled);
        assert!(settings.now_playing_enabled);
        assert!(!settings.love_sync_enabled);
    }

    #[test]
    fn settings_round_trip_without_credentials() {
        let path = std::env::temp_dir().join(format!(
            "sumi-lastfm-settings-{}.json",
            rand::random::<u64>()
        ));
        let settings = LastFmSettings {
            enabled: true,
            scrobble_enabled: false,
            now_playing_enabled: true,
            love_sync_enabled: false,
        };
        let store = Store::load(path.clone());
        store
            .change(
                |value| {
                    *value = settings.clone();
                    Ok(())
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(Store::load(path.clone()).get(), settings);
        let bytes = std::fs::read(&path).unwrap();
        assert!(!String::from_utf8(bytes).unwrap().contains("session"));
        std::fs::remove_file(path).unwrap();
    }
}
