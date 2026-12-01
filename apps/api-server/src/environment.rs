//! Process startup inputs for the standalone API server.
use audio_runtime_paths::{
    ENV_AUDIO_APP_DATA_DIR, ENV_AUDIO_APP_DB_PATH, ENV_AUDIO_CACHE_DIR, ENV_AUDIO_LOG_DIR,
    ENV_AUDIO_LOUDNESS_DB_PATH, ENV_AUDIO_SETTINGS_PATH, FILE_AUDIO_SETTINGS,
};
use std::{
    collections::HashMap,
    env,
    ffi::{OsStr, OsString},
    path::PathBuf,
};
use sumi_application::{
    application::RuntimeLimits, config::*, runtime::RuntimePaths, webdav::WebDavConfig,
};

const ENV_AUDIO_CACHE_MAX_BYTES: &str = "AUDIO_CACHE_MAX_BYTES";
const DEFAULT_APP_DIR_NAME: &str = "AudioPlayer";

/// An owned, immutable view of process environment used to initialize one runtime.
#[derive(Debug, Clone, Default)]
pub struct ProcessEnvironment {
    values: HashMap<OsString, OsString>,
}

impl ProcessEnvironment {
    /// Capture the process environment once, after the executable has loaded any dotenv file.
    pub fn capture() -> Self {
        Self::from_map(env::vars_os())
    }

    /// Build a deterministic snapshot, primarily for configuration tests.
    pub fn from_map<K, V>(values: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<OsString>,
        V: Into<OsString>,
    {
        Self {
            values: values
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        }
    }

    pub fn get_os(&self, name: &str) -> Option<&OsStr> {
        self.values.get(OsStr::new(name)).map(OsString::as_os_str)
    }

    pub fn value(&self, name: &str) -> Option<String> {
        match self.get_os(name) {
            Some(value) => match value.to_str() {
                Some(value) => Some(value.to_string()),
                None => {
                    log::warn!("Environment variable {name} is not valid Unicode");
                    None
                }
            },
            None => None,
        }
    }
}

/// Load `.env` configuration. Only executable entrypoints should call this before capture.
pub fn load_dotenv() {
    match dotenv::dotenv() {
        Ok(_) => {}
        Err(error) if error.not_found() => {}
        Err(dotenv::Error::LineParse(_, line)) => {
            log::warn!("Invalid .env syntax on line {line}");
        }
        Err(dotenv::Error::Io(error)) => {
            log::warn!("Could not read .env configuration: {error}");
        }
        Err(dotenv::Error::EnvVar(_)) => {
            log::warn!("Could not load a non-Unicode value from .env configuration");
        }
        Err(_) => log::warn!("Could not load .env configuration"),
    }
}

pub fn runtime_paths(environment: &ProcessEnvironment) -> RuntimePaths {
    let app_data_dir = read_path_env(environment, ENV_AUDIO_APP_DATA_DIR)
        .unwrap_or_else(|| default_app_data_dir(environment));
    let mut paths = RuntimePaths::in_directory(app_data_dir);
    let default_cache_dir = paths.app_data_dir.join("cache");
    paths.cache_dir = read_path_env(environment, ENV_AUDIO_CACHE_DIR).unwrap_or(default_cache_dir);
    paths.cover_cache_dir = paths.cache_dir.join("local-cover-art");
    paths.log_dir = read_path_env(environment, ENV_AUDIO_LOG_DIR)
        .unwrap_or_else(|| paths.app_data_dir.join("logs"));
    paths.settings_path = read_path_env(environment, ENV_AUDIO_SETTINGS_PATH)
        .unwrap_or_else(|| paths.app_data_dir.join(FILE_AUDIO_SETTINGS));
    paths.loudness_db_path = read_path_env(environment, ENV_AUDIO_LOUDNESS_DB_PATH)
        .unwrap_or_else(|| paths.app_data_dir.join("loudness.db"));
    paths.app_db_path = read_path_env(environment, ENV_AUDIO_APP_DB_PATH)
        .unwrap_or_else(|| paths.app_data_dir.join("app.db"));
    paths
}

fn read_path_env(environment: &ProcessEnvironment, key: &str) -> Option<PathBuf> {
    environment
        .get_os(key)
        .map(PathBuf::from)
        .filter(|value| !value.as_os_str().is_empty())
}

fn default_app_data_dir(environment: &ProcessEnvironment) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = read_path_env(environment, "LOCALAPPDATA") {
            return local.join(DEFAULT_APP_DIR_NAME);
        }
        if let Some(roaming) = read_path_env(environment, "APPDATA") {
            return roaming.join(DEFAULT_APP_DIR_NAME);
        }
    }

    if let Some(xdg_data_home) = read_path_env(environment, "XDG_DATA_HOME") {
        return xdg_data_home.join(DEFAULT_APP_DIR_NAME);
    }

    if let Some(home_dir) = read_path_env(environment, "HOME") {
        return home_dir
            .join(".local")
            .join("share")
            .join(DEFAULT_APP_DIR_NAME);
    }

    env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".audio_player")
}

fn env_flag(environment: &ProcessEnvironment, name: &str, default: bool) -> bool {
    match environment.value(name) {
        Some(value) if value.eq_ignore_ascii_case("true") => true,
        Some(value) if value.eq_ignore_ascii_case("false") => false,
        Some(_) => {
            log::warn!("Invalid boolean in environment variable {name}; using the default");
            default
        }
        None => default,
    }
}

fn env_parse<T>(environment: &ProcessEnvironment, name: &str) -> Option<T>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let value = environment.value(name)?;
    match value.parse::<T>() {
        Ok(value) => Some(value),
        Err(error) => {
            log::warn!("Invalid value in environment variable {name}: {error}");
            None
        }
    }
}

fn env_string(environment: &ProcessEnvironment, name: &str) -> Option<String> {
    environment
        .value(name)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn env_string_or(environment: &ProcessEnvironment, name: &str, default: &str) -> String {
    env_string(environment, name).unwrap_or_else(|| default.to_string())
}

fn env_parse_or<T>(environment: &ProcessEnvironment, name: &str, default: T) -> T
where
    T: std::str::FromStr + Copy,
    T::Err: std::fmt::Display,
{
    env_parse(environment, name).unwrap_or(default)
}

pub fn engine_defaults(environment: &ProcessEnvironment) -> EngineSettings {
    let defaults = EngineSettings::application_defaults();

    let target_samplerate = env_parse(environment, "AUDIO_TARGET_SAMPLERATE");
    let resample_quality =
        parse_resample_quality(env_string_or(environment, "AUDIO_RESAMPLE_QUALITY", "hq").as_str())
            .unwrap_or(ResampleQuality::High);
    let preemptive_resample = env_flag(environment, "AUDIO_PREEMPTIVE_RESAMPLE", true);
    let streaming_pcm_window_limit_mib = env_parse_or(
        environment,
        "AUDIO_STREAMING_PCM_WINDOW_LIMIT_MIB",
        DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB,
    );
    let use_next_prefetch = env_flag(environment, "AUDIO_USE_NEXT_PREFETCH", true);
    let eq_type =
        EqType::parse(&env_string_or(environment, "AUDIO_EQ_TYPE", "IIR")).unwrap_or_default();

    let loudness = LoudnessConfig {
        target_lufs: env_parse_or(environment, "AUDIO_TARGET_LUFS", -12.0),
        true_peak_limit_db: env_parse_or(environment, "AUDIO_TRUE_PEAK_LIMIT", -0.5),
        smoothing_time_ms: env_parse_or(environment, "AUDIO_LOUDNESS_SMOOTHING_MS", 200.0),
        mode: parse_normalization_mode(
            env_string_or(environment, "AUDIO_NORMALIZATION_MODE", "track").as_str(),
        )
        .unwrap_or(NormalizationMode::Track),
        enabled: env_flag(environment, "AUDIO_LOUDNESS_NORMALIZATION", true),
        replaygain_reference_lufs: env_parse_or(
            environment,
            "AUDIO_REPLAYGAIN_REFERENCE_LUFS",
            -18.0,
        ),
    };

    let phase_response =
        parse_phase_response(env_string_or(environment, "AUDIO_PHASE_RESPONSE", "linear").as_str());

    let saturation = SaturationConfig {
        sat_type: parse_saturation_type(
            env_string_or(environment, "AUDIO_SATURATION_TYPE", "tube").as_str(),
        ),
        quality: Default::default(),
        drive: env_parse_or(environment, "AUDIO_SATURATION_DRIVE", 0.25),
        threshold: env_parse_or(environment, "AUDIO_SATURATION_THRESHOLD", 0.88),
        mix: env_parse_or(environment, "AUDIO_SATURATION_MIX", 0.2),
        input_gain_db: env_parse_or(environment, "AUDIO_SATURATION_INPUT_GAIN", 0.0),
        output_gain_db: env_parse_or(environment, "AUDIO_SATURATION_OUTPUT_GAIN", 0.0),
        enabled: env_flag(
            environment,
            "AUDIO_SATURATION_ENABLED",
            defaults.saturation.enabled,
        ),
    };

    let dynamic_loudness = DynamicLoudnessConfig {
        ref_volume_db: env_parse_or(environment, "AUDIO_DYNAMIC_LOUDNESS_REF_DB", -15.0),
        transition_db: env_parse_or(environment, "AUDIO_DYNAMIC_LOUDNESS_TRANSITION_DB", 25.0),
        strength: env_parse_or(environment, "AUDIO_DYNAMIC_LOUDNESS_STRENGTH", 1.0),
        pre_gain_db: env_parse_or(environment, "AUDIO_DYNAMIC_LOUDNESS_PRE_GAIN_DB", -3.0),
        enabled: env_flag(
            environment,
            "AUDIO_DYNAMIC_LOUDNESS_ENABLED",
            defaults.dynamic_loudness.enabled,
        ),
    };
    let output_bits = env_parse_or(environment, "AUDIO_OUTPUT_BITS", 24_u32);

    log::debug!(
        "Parsed startup input: Quality={:?}, Phase={:?}, Preemptive={}, StreamingPcmWindowLimitMiB={}, EQ={}, Loudness={} LUFS, DynamicLoudness={} (ref={}dB), Saturation={}",
        resample_quality,
        phase_response,
        preemptive_resample,
        streaming_pcm_window_limit_mib,
        eq_type.as_str(),
        loudness.target_lufs,
        dynamic_loudness.enabled,
        dynamic_loudness.ref_volume_db,
        saturation.enabled
    );

    EngineSettings {
        target_samplerate,
        resample_quality,
        phase_response,
        preemptive_resample,
        streaming_pcm_window_limit_mib,
        use_next_prefetch,
        eq_type,
        eq_enabled: defaults.eq_enabled,
        eq_preamp_db: 0.0,
        volume: 0.7,
        device_id: None,
        exclusive_mode: false,
        loudness,
        dynamic_loudness,
        saturation,
        crossfeed: CrossfeedConfig::default(),
        dither: DitherConfig::default(),
        eq_bands: None,
        fir_taps: Some(1023),
        output_bits,
    }
    .normalized()
}

pub fn runtime_limits(environment: &ProcessEnvironment) -> RuntimeLimits {
    let defaults = RuntimeLimits::default();
    let analysis_max_concurrency = env_parse_or(
        environment,
        "ANALYSIS_MAX_CONCURRENCY",
        defaults.analysis_max_concurrency,
    )
    .max(1);
    let analysis_max_blocking_threads = env_parse_or(
        environment,
        "ANALYSIS_MAX_BLOCKING_THREADS",
        analysis_max_concurrency.max(2),
    )
    .max(1);
    let analysis_task_timeout_secs = env_parse_or(
        environment,
        "ANALYSIS_TASK_TIMEOUT_SECS",
        defaults.analysis_task_timeout_secs,
    )
    .max(1);
    let library_scan_max_concurrency = env_parse_or(
        environment,
        "LIBRARY_SCAN_MAX_CONCURRENCY",
        defaults.library_scan_max_concurrency,
    )
    .clamp(1, 4);
    let library_scan_max_workers = env_parse_or(
        environment,
        "LIBRARY_SCAN_MAX_WORKERS",
        defaults.library_scan_max_workers,
    )
    .clamp(1, 8);
    let library_scan_cover_max_bytes = env_parse_or(
        environment,
        "LIBRARY_SCAN_COVER_MAX_BYTES",
        defaults.library_scan_cover_max_bytes,
    )
    .max(1);
    let scan_task_max_entries = env_parse_or(
        environment,
        "SCAN_TASK_MAX_ENTRIES",
        defaults.scan_task_max_entries,
    )
    .max(1);
    let scan_task_ttl_secs = env_parse_or(
        environment,
        "SCAN_TASK_TTL_SECS",
        defaults.scan_task_ttl_secs,
    )
    .max(1);
    let cache_max_bytes = env_parse_or(
        environment,
        ENV_AUDIO_CACHE_MAX_BYTES,
        defaults.cache_max_bytes,
    );

    RuntimeLimits {
        analysis_max_concurrency,
        analysis_max_blocking_threads,
        analysis_task_timeout_secs,
        library_scan_max_concurrency,
        library_scan_max_workers,
        library_scan_cover_max_bytes,
        scan_task_max_entries,
        scan_task_ttl_secs,
        cache_max_bytes,
    }
}

pub fn webdav_fallback(environment: &ProcessEnvironment) -> Option<WebDavConfig> {
    let base_url = environment.value("WEBDAV_URL").unwrap_or_default();
    if base_url.trim().is_empty() {
        return None;
    }

    Some(WebDavConfig {
        base_url,
        username: environment.value("WEBDAV_USER"),
        password: environment.value("WEBDAV_PASS"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_paths_resolve_from_a_frozen_environment_map() {
        let environment = ProcessEnvironment::from_map([
            (ENV_AUDIO_APP_DATA_DIR, "/data/app"),
            (ENV_AUDIO_CACHE_DIR, "/data/cache"),
            (ENV_AUDIO_LOG_DIR, "/logs/audio"),
            (ENV_AUDIO_SETTINGS_PATH, "/config/settings.json"),
            (ENV_AUDIO_LOUDNESS_DB_PATH, "/db/loudness.sqlite"),
            (ENV_AUDIO_APP_DB_PATH, "/db/app.sqlite"),
        ]);
        let paths = runtime_paths(&environment);

        assert_eq!(paths.app_data_dir, PathBuf::from("/data/app"));
        assert_eq!(paths.cache_dir, PathBuf::from("/data/cache"));
        assert_eq!(
            paths.cover_cache_dir,
            PathBuf::from("/data/cache/local-cover-art")
        );
        assert_eq!(paths.log_dir, PathBuf::from("/logs/audio"));
        assert_eq!(paths.settings_path, PathBuf::from("/config/settings.json"));
        assert_eq!(paths.loudness_db_path, PathBuf::from("/db/loudness.sqlite"));
        assert_eq!(paths.app_db_path, PathBuf::from("/db/app.sqlite"));
    }

    #[test]
    fn engine_settings_environment_parsing_clamps_and_falls_back() {
        let environment = ProcessEnvironment::from_map([
            ("AUDIO_STREAMING_PCM_WINDOW_LIMIT_MIB", "99999"),
            ("AUDIO_OUTPUT_BITS", "7"),
            ("AUDIO_TARGET_LUFS", "-90"),
            ("AUDIO_LOUDNESS_SMOOTHING_MS", "invalid"),
            ("AUDIO_PREEMPTIVE_RESAMPLE", "invalid"),
        ]);

        let settings = engine_defaults(&environment);

        assert_eq!(
            settings.streaming_pcm_window_limit_mib,
            MAX_STREAMING_PCM_WINDOW_LIMIT_MIB
        );
        assert_eq!(settings.output_bits, 8);
        assert_eq!(settings.loudness.target_lufs, -30.0);
        assert_eq!(settings.loudness.smoothing_time_ms, 200.0);
        assert!(settings.preemptive_resample);
    }

    #[test]
    fn runtime_limits_read_and_clamps_environment_snapshot() {
        let environment = ProcessEnvironment::from_map([
            ("ANALYSIS_MAX_CONCURRENCY", "0"),
            ("ANALYSIS_MAX_BLOCKING_THREADS", "4"),
            ("ANALYSIS_TASK_TIMEOUT_SECS", "0"),
            ("LIBRARY_SCAN_MAX_CONCURRENCY", "0"),
            ("LIBRARY_SCAN_MAX_WORKERS", "0"),
            ("LIBRARY_SCAN_COVER_MAX_BYTES", "1048576"),
            ("SCAN_TASK_MAX_ENTRIES", "32"),
            ("SCAN_TASK_TTL_SECS", "90"),
            (ENV_AUDIO_CACHE_MAX_BYTES, "invalid"),
            ("WEBDAV_URL", "https://dav.example.test"),
            ("WEBDAV_USER", "user"),
            ("WEBDAV_PASS", "pass"),
        ]);

        let config = runtime_limits(&environment);

        assert_eq!(config.analysis_max_concurrency, 1);
        assert_eq!(config.analysis_max_blocking_threads, 4);
        assert_eq!(config.analysis_task_timeout_secs, 1);
        assert_eq!(config.library_scan_max_concurrency, 1);
        assert_eq!(config.library_scan_max_workers, 1);
        assert_eq!(config.library_scan_cover_max_bytes, 1_048_576);
        assert_eq!(config.scan_task_max_entries, 32);
        assert_eq!(config.scan_task_ttl_secs, 90);
        assert_eq!(
            config.cache_max_bytes,
            RuntimeLimits::default().cache_max_bytes
        );
        let fallback = webdav_fallback(&environment).expect("webdav fallback should be present");
        assert_eq!(fallback.base_url, "https://dav.example.test");
        assert_eq!(fallback.username.as_deref(), Some("user"));
        assert_eq!(fallback.password.as_deref(), Some("pass"));
    }
}
