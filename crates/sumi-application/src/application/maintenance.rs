//! Offline application maintenance. Call only while holding the profile lease,
//! before AppRuntime starts writers. Partial failures must leave the caller's
//! pending intent intact for retry.
use super::{AppError, online::OnlineSettings};
use crate::{config::EngineSettings, runtime::RuntimePaths};
use serde_json::{Map, Value};
use std::{fs, io, path::Path};

const PORTABLE: &[&str] = &[
    "resample_quality",
    "phase_response",
    "preemptive_resample",
    "streaming_pcm_window_limit_mib",
    "use_next_prefetch",
    "transition_mode",
    "crossfade_duration_ms",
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

/// Validated portable service settings; machine-specific audio fields stay local.
pub struct PortableSettings {
    audio: Map<String, Value>,
    online: OnlineSettings,
}

fn invalid(message: &str) -> AppError {
    AppError::InvalidInput(message.into())
}
fn json(error: serde_json::Error) -> AppError {
    invalid(&format!("Invalid backup settings: {error}"))
}

impl PortableSettings {
    pub fn capture(audio: EngineSettings, online: OnlineSettings) -> Result<Self, AppError> {
        let mut fields = serde_json::to_value(audio).map_err(json)?;
        fields
            .as_object_mut()
            .unwrap()
            .retain(|key, _| PORTABLE.contains(&key.as_str()));
        Self::parse(&fields, &serde_json::to_value(online).map_err(json)?)
    }

    pub fn parse(audio: &Value, online: &Value) -> Result<Self, AppError> {
        let fields = audio
            .as_object()
            .ok_or_else(|| invalid("Audio settings are missing"))?;
        if fields.len() != PORTABLE.len() || !PORTABLE.iter().all(|key| fields.contains_key(*key)) {
            return Err(invalid("Invalid portable audio settings fields"));
        }
        let parsed: OnlineSettings = serde_json::from_value(online.clone()).map_err(json)?;
        let mut canonical = serde_json::to_value(&parsed).map_err(json)?;
        // Earlier v2 exports omit fields added after the original format.
        for field in ["ncm_scrobble_enabled", "motion_cover_cache_mib"] {
            if online.get(field).is_none() {
                canonical.as_object_mut().unwrap().remove(field);
            }
        }
        if !parsed.valid_for_backup() || canonical != *online {
            return Err(invalid("Invalid online settings value"));
        }
        let settings = Self {
            audio: fields.clone(),
            online: parsed,
        };
        settings.audio(EngineSettings::application_defaults())?;
        Ok(settings)
    }

    pub fn values(&self) -> Result<(Value, Value), AppError> {
        Ok((
            Value::Object(self.audio.clone()),
            serde_json::to_value(&self.online).map_err(json)?,
        ))
    }

    fn audio(&self, base: EngineSettings) -> Result<EngineSettings, AppError> {
        let mut value = serde_json::to_value(base).map_err(json)?;
        value.as_object_mut().unwrap().extend(self.audio.clone());
        let settings: EngineSettings = serde_json::from_value(value.clone()).map_err(json)?;
        let settings = settings.normalized();
        if serde_json::to_value(&settings).map_err(json)? != value
            || !matches!(settings.eq_type.as_str(), "IIR" | "FIR")
            || !matches!(settings.output_bits, 16 | 24 | 32)
            || settings.fir_taps == Some(0)
        {
            return Err(invalid("Invalid audio settings value"));
        }
        Ok(settings)
    }

    pub fn restore(&self, paths: &RuntimePaths) -> Result<(), AppError> {
        let current = crate::settings::load_or_create(
            &paths.settings_path,
            EngineSettings::application_defaults(),
        )
        .map_err(AppError::Failed)?;
        crate::settings::save(&paths.settings_path, &self.audio(current)?)
            .map_err(AppError::Failed)?;
        let bytes = serde_json::to_vec_pretty(&self.online).map_err(json)?;
        crate::atomic_file::write(
            &paths
                .app_data_dir
                .join(crate::runtime::FILE_ONLINE_SETTINGS),
            &bytes,
        )
        .map_err(AppError::Failed)
    }
}

fn failed(path: &Path, error: io::Error) -> AppError {
    AppError::Failed(format!("Offline maintenance {}: {error}", path.display()))
}
fn remove_file(path: &Path) -> Result<(), AppError> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result.map_err(|error| failed(path, error)),
    }
}

pub fn reset_settings(paths: &RuntimePaths) -> Result<(), AppError> {
    remove_file(&paths.settings_path)?;
    remove_file(
        &paths
            .app_data_dir
            .join(crate::runtime::FILE_ONLINE_SETTINGS),
    )?;
    remove_file(
        &paths
            .app_data_dir
            .join(crate::runtime::FILE_NETWORK_SETTINGS),
    )
}

fn regular_directory(path: &Path) -> Result<(), AppError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| failed(path, error))?;
    let mut linked = metadata.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        linked |= metadata.file_attributes() & 0x400 != 0;
    }
    if linked || !metadata.is_dir() {
        return Err(invalid("Maintenance requires a regular directory"));
    }
    Ok(())
}

pub fn clear_profile_data(paths: &RuntimePaths) -> Result<(), AppError> {
    reset_settings(paths)?;
    remove_file(
        &paths
            .app_data_dir
            .join(super::restoration::PLAYBACK_CHECKPOINT_FILE),
    )?;
    super::cache::clear_offline(&paths.cache_dir)?;
    for database in [&paths.app_db_path, &paths.loudness_db_path] {
        for suffix in ["-wal", "-shm", "-journal", ""] {
            let mut name = database.as_os_str().to_os_string();
            name.push(suffix);
            remove_file(Path::new(&name))?;
        }
    }
    let covers = &paths.cover_cache_dir;
    if covers.try_exists().map_err(|error| failed(covers, error))? {
        regular_directory(&paths.app_data_dir.join("cache"))?;
        regular_directory(covers)?;
        fs::remove_dir_all(covers).map_err(|error| failed(covers, error))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::reset_settings;
    use crate::runtime::RuntimePaths;

    #[test]
    fn reset_settings_removes_network_proxy_and_real_ip_preferences() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-reset-network-settings-{}",
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let paths = RuntimePaths::in_directory(&directory);
        paths.ensure().unwrap();
        for file in [
            paths.settings_path.clone(),
            directory.join(crate::runtime::FILE_ONLINE_SETTINGS),
            directory.join(crate::runtime::FILE_NETWORK_SETTINGS),
        ] {
            std::fs::write(file, b"{}").unwrap();
        }

        reset_settings(&paths).unwrap();

        assert!(!paths.settings_path.exists());
        assert!(
            !directory
                .join(crate::runtime::FILE_ONLINE_SETTINGS)
                .exists()
        );
        assert!(
            !directory
                .join(crate::runtime::FILE_NETWORK_SETTINGS)
                .exists()
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}
