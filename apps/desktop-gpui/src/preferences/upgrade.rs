//! Convert the Preview.3 document once under the profile lease, before starting writers.
use super::Preferences;
use crate::{
    json_store,
    shortcuts::{Action, Scope},
};
use anyhow::{Context, Result};
use serde_json::Value;
use std::path::Path;

const LYRIC_FIELDS: [&str; 2] = ["dynamic_island", "taskbar_lyric"];
const WALLPAPER_FIELDS: [&str; 2] = ["appearance_style", "image_background"];

pub(super) fn prepare(data: &Path) -> Result<()> {
    let path = data.join("preferences.json");
    let Some(mut document) = json_store::read_optional::<Value>(&path, json_store::MAX_BYTES)
        .context("Read preferences.json")?
    else {
        return Ok(());
    };
    // Only the complete Preview.3 layout qualifies. Never fill holes in a current document.
    let preview3 = document["fonts"].is_object()
        && LYRIC_FIELDS
            .iter()
            .all(|&key| document["fonts"].get(key).is_none())
        && LYRIC_FIELDS
            .iter()
            .chain(&WALLPAPER_FIELDS)
            .all(|&key| document.get(key).is_none());
    if !preview3 {
        serde_json::from_value::<Preferences>(document).context("Validate preferences.json")?;
        return Ok(());
    }

    let defaults = serde_json::to_value(Preferences::default())?;
    for key in LYRIC_FIELDS {
        document["fonts"][key] = defaults["fonts"][key].clone();
        document[key] = defaults[key].clone();
    }
    for key in WALLPAPER_FIELDS {
        document[key] = defaults[key].clone();
    }
    let mut upgraded: Preferences =
        serde_json::from_value(document).context("Validate upgraded Preview.3 preferences.json")?;
    // Existing overrides win even when a new default is earlier in normalization order.
    for action in [Action::DynamicIsland, Action::TaskbarLyrics] {
        if upgraded
            .shortcuts
            .duplicate(action, &action.default_binding(), Scope::Application)
            .is_some()
        {
            upgraded.shortcuts.set(action, None);
        }
    }
    json_store::write(&path, &upgraded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::{BarLyricMode, ColorMode, maintenance};
    use std::fs;
    use sumi_application::runtime::RuntimePaths;

    fn preview3() -> Value {
        let mut preferences = Preferences {
            locale: crate::i18n::Locale::English,
            color_mode: ColorMode::Dark,
            onboarding_completed: true,
            bar_lyric_mode: BarLyricMode::Translation,
            show_bar_quality_switch: true,
            ..Default::default()
        };
        preferences.fonts.global = "Noto Sans".into();
        preferences.shortcuts.set(
            Action::Search,
            Some(Action::DynamicIsland.default_binding()),
        );
        let mut doc = serde_json::to_value(preferences).unwrap();
        for key in [
            "dynamic_island",
            "taskbar_lyric",
            "appearance_style",
            "image_background",
        ] {
            doc.as_object_mut().unwrap().remove(key).unwrap();
        }
        for key in ["dynamic_island", "taskbar_lyric"] {
            doc["fonts"].as_object_mut().unwrap().remove(key).unwrap();
        }
        doc
    }

    fn fixture() -> RuntimePaths {
        let directory = std::env::temp_dir().join(format!(
            "sumi-preferences-upgrade-{}",
            rand::random::<u64>()
        ));
        fs::create_dir(&directory).unwrap();
        RuntimePaths::in_directory(directory)
    }

    #[test]
    fn startup_preserves_preview3_settings_and_leaves_no_backup() {
        let mut paths = fixture();
        let data = paths.app_data_dir.clone();
        let path = data.join("preferences.json");
        maintenance::prepare(&mut paths).unwrap();
        assert!(!path.exists());
        let old = preview3();
        assert!(serde_json::from_value::<Preferences>(old.clone()).is_err());
        json_store::write(&path, &old).unwrap();

        maintenance::prepare(&mut paths).unwrap();
        let first = fs::read(&path).unwrap();
        let mut current: Preferences = serde_json::from_slice(&first).unwrap();
        current.normalize();
        assert_eq!(current.locale, crate::i18n::Locale::English);
        assert!(current.onboarding_completed && current.show_bar_quality_switch);
        assert!(matches!(current.color_mode, ColorMode::Dark));
        assert!(matches!(current.bar_lyric_mode, BarLyricMode::Translation));
        assert_eq!(current.fonts.global, "Noto Sans");
        assert_eq!(
            current.shortcuts.get(Action::Search),
            Some(Action::DynamicIsland.default_binding())
        );
        assert_eq!(current.shortcuts.get(Action::DynamicIsland), None);
        let saved: Value = serde_json::from_slice(&first).unwrap();
        let defaults: Value =
            serde_json::from_slice(&serde_json::to_vec(&Preferences::default()).unwrap()).unwrap();
        for key in [
            "dynamic_island",
            "taskbar_lyric",
            "appearance_style",
            "image_background",
        ] {
            assert_eq!(saved[key], defaults[key]);
        }
        for key in ["dynamic_island", "taskbar_lyric"] {
            assert_eq!(saved["fonts"][key], defaults["fonts"][key]);
        }
        maintenance::prepare(&mut paths).unwrap();
        assert_eq!(fs::read(&path).unwrap(), first);
        assert_eq!(fs::read_dir(&data).unwrap().count(), 1);
        fs::remove_file(path).unwrap();
        fs::remove_dir(data).unwrap();
    }

    #[test]
    fn invalid_or_oversized_upgrades_leave_the_original_intact() {
        let mut paths = fixture();
        let data = paths.app_data_dir.clone();
        let path = data.join("preferences.json");
        let mut partial = preview3();
        partial["appearance_style"] =
            serde_json::to_value(Preferences::default().appearance_style).unwrap();
        let mut broken = preview3();
        broken
            .as_object_mut()
            .unwrap()
            .remove("onboarding_completed");
        let mut large = preview3();
        let padding = json_store::MAX_BYTES as usize - serde_json::to_vec(&large).unwrap().len();
        large["fonts"]["lyric"] = Value::String("a".repeat(padding));
        for doc in [partial, broken, large] {
            json_store::write(&path, &doc).unwrap();
            let original = fs::read(&path).unwrap();
            assert!(maintenance::prepare(&mut paths).is_err());
            assert_eq!(fs::read(&path).unwrap(), original);
            assert_eq!(fs::read_dir(&data).unwrap().count(), 1);
        }
        fs::remove_file(path).unwrap();
        fs::remove_dir(data).unwrap();
    }
}
