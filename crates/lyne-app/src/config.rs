use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub use audio_engine_core::config::{
    LoudnessConfig, NormalizationMode, PhaseResponse, ResampleQuality,
};
pub use audio_engine_core::processor::{SaturationQuality, SaturationType};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrossfeedConfig {
    pub enabled: bool,
    pub mix: f64,
    pub cutoff_hz: f64,
}

impl Default for CrossfeedConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mix: 0.2,
            cutoff_hz: 700.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DitherConfig {
    pub enabled: bool,
    pub noise_shaper_curve: crate::processor::NoiseShaperCurve,
}

impl Default for DitherConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            noise_shaper_curve: crate::processor::NoiseShaperCurve::Lipshitz5,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DynamicLoudnessConfig {
    pub ref_volume_db: f64,
    pub transition_db: f64,
    pub strength: f64,
    pub pre_gain_db: f64,
    pub enabled: bool,
}

impl Default for DynamicLoudnessConfig {
    fn default() -> Self {
        Self {
            ref_volume_db: -15.0,
            transition_db: 25.0,
            strength: 1.0,
            pre_gain_db: -3.0,
            enabled: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaturationConfig {
    pub sat_type: SaturationType,
    pub quality: SaturationQuality,
    pub drive: f64,
    pub threshold: f64,
    pub mix: f64,
    pub input_gain_db: f64,
    pub output_gain_db: f64,
    pub enabled: bool,
}

impl Default for SaturationConfig {
    fn default() -> Self {
        Self {
            sat_type: SaturationType::Tube,
            quality: SaturationQuality::Direct,
            drive: 0.25,
            threshold: 0.88,
            mix: 0.2,
            input_gain_db: 0.0,
            output_gain_db: 0.0,
            enabled: false,
        }
    }
}

pub const ENV_AUDIO_CACHE_MAX_BYTES: &str = "AUDIO_CACHE_MAX_BYTES";
pub const DEFAULT_CACHE_MAX_BYTES: u64 = 10 * 1024 * 1024 * 1024;
pub const DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB: u64 = 128;
pub const MAX_STREAMING_PCM_WINDOW_LIMIT_MIB: u64 = 4096;

static SETTINGS_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn env_flag(name: &str, default: bool) -> bool {
    env::var(name)
        .map(|s| s.eq_ignore_ascii_case("true"))
        .unwrap_or(default)
}

fn env_parse<T>(name: &str) -> Option<T>
where
    T: std::str::FromStr,
{
    env::var(name).ok().and_then(|s| s.parse::<T>().ok())
}

fn env_parse_clamped<T>(name: &str, default: T, min: T, max: T) -> T
where
    T: std::str::FromStr + PartialOrd + Copy,
{
    let value = env_parse(name).unwrap_or(default);
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

fn env_string(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn env_string_or(name: &str, default: &str) -> String {
    env_string(name).unwrap_or_else(|| default.to_string())
}

fn env_parse_or<T>(name: &str, default: T) -> T
where
    T: std::str::FromStr + Copy,
{
    env_parse(name).unwrap_or(default)
}

pub const EQ_BAND_FREQUENCIES: [u32; 10] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
pub const EQ_BAND_KEYS: [&str; 10] = [
    "31", "62", "125", "250", "500", "1000", "2000", "4000", "8000", "16000",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqPreset {
    pub name: &'static str,
    pub gains: [f64; 10],
}

pub const EQ_PRESETS: [EqPreset; 9] = [
    EqPreset {
        name: "默认",
        gains: [0.0; 10],
    },
    EqPreset {
        name: "流行",
        gains: [-1.0, 2.0, 4.0, 5.0, 3.0, 1.0, -1.0, -1.0, 0.0, 1.0],
    },
    EqPreset {
        name: "摇滚",
        gains: [4.0, 3.0, -2.0, -3.0, -1.0, 2.0, 4.0, 5.0, 5.0, 5.0],
    },
    EqPreset {
        name: "古典",
        gains: [4.0, 3.0, 2.0, 1.0, -1.0, -1.0, 0.0, 2.0, 3.0, 4.0],
    },
    EqPreset {
        name: "电子",
        gains: [4.0, 3.0, 1.0, -2.0, -2.0, 1.0, 2.0, 3.0, 4.0, 5.0],
    },
    EqPreset {
        name: "重低音",
        gains: [6.0, 5.0, 4.0, 2.0, 0.0, -1.0, -2.0, -3.0, -3.0, -3.0],
    },
    EqPreset {
        name: "人声",
        gains: [-2.0, -1.0, -1.0, 1.0, 3.0, 3.0, 2.0, 1.0, 0.0, -1.0],
    },
    EqPreset {
        name: "舞曲",
        gains: [4.0, 5.0, 3.0, 0.0, 1.0, 3.0, 4.0, 4.0, 3.0, 0.0],
    },
    EqPreset {
        name: "轻音乐",
        gains: [3.0, 1.0, 0.0, 2.0, 3.0, 2.0, 1.0, 2.0, 3.0, 4.0],
    },
];

fn canonicalize_eq_band_name(name: &str) -> Option<&'static str> {
    match name {
        "31" => Some("31"),
        "62" => Some("62"),
        "125" => Some("125"),
        "250" => Some("250"),
        "500" => Some("500"),
        "1000" | "1k" => Some("1000"),
        "2000" | "2k" => Some("2000"),
        "4000" | "4k" => Some("4000"),
        "8000" | "8k" => Some("8000"),
        "16000" | "16k" => Some("16000"),
        _ => None,
    }
}

pub fn normalize_eq_bands(
    bands: HashMap<String, f64>,
    on_unknown: impl FnMut(&str),
) -> HashMap<String, f64> {
    let mut on_unknown = on_unknown;
    let mut normalized = HashMap::with_capacity(EQ_BAND_KEYS.len());
    for (name, gain) in bands {
        if let Some(canonical) = canonicalize_eq_band_name(name.as_str()) {
            normalized.insert(canonical.to_string(), gain);
        } else {
            on_unknown(name.as_str());
        }
    }
    normalized
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineSettings {
    pub target_samplerate: Option<u32>,
    pub resample_quality: ResampleQuality,
    pub phase_response: PhaseResponse,
    pub use_cache: bool,
    pub preemptive_resample: bool,
    #[serde(default = "default_streaming_first_buffer")]
    pub streaming_first_buffer: bool,
    #[serde(
        default = "default_streaming_pcm_window_limit_mib",
        alias = "streaming_full_buffer_limit_mib"
    )]
    pub streaming_pcm_window_limit_mib: u64,
    #[serde(default = "default_use_next_prefetch")]
    pub use_next_prefetch: bool,
    pub eq_type: String,
    #[serde(default = "default_eq_enabled")]
    pub eq_enabled: bool,
    #[serde(default)]
    pub eq_preamp_db: f64,
    pub volume: f32,
    pub device_id: Option<usize>,
    pub exclusive_mode: bool,
    pub loudness: LoudnessConfig,
    pub dynamic_loudness: DynamicLoudnessConfig,
    pub saturation: SaturationConfig,
    pub crossfeed: CrossfeedConfig,
    pub dither: DitherConfig,
    pub eq_bands: Option<HashMap<String, f64>>,
    pub fir_taps: Option<usize>,
    /// Output bit depth for noise shaper (M-1 fix: was hardcoded to 24)
    pub output_bits: u32,
}

#[derive(Debug, Clone)]
pub struct WebDavFallbackConfig {
    pub base_url: String,
    pub username: Option<String>,
    pub password: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RuntimeServerConfig {
    pub analysis_max_concurrency: usize,
    pub analysis_max_blocking_threads: usize,
    pub analysis_task_timeout_secs: u64,
    pub library_scan_max_concurrency: usize,
    pub library_scan_max_workers: usize,
    pub library_scan_cover_max_bytes: u64,
    pub scan_task_max_entries: usize,
    pub scan_task_ttl_secs: u64,
    pub cache_max_bytes: u64,
    pub allowed_origins: Vec<String>,
    pub webdav_fallback: Option<WebDavFallbackConfig>,
}

#[derive(Debug, Clone)]
pub struct ResolvedConfig {
    pub settings: EngineSettings,
    pub server: RuntimeServerConfig,
}

impl Default for EngineSettings {
    fn default() -> Self {
        Self {
            target_samplerate: None,
            resample_quality: ResampleQuality::default(),
            phase_response: PhaseResponse::default(),
            use_cache: false,
            preemptive_resample: true,
            streaming_first_buffer: true,
            streaming_pcm_window_limit_mib: DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB,
            use_next_prefetch: true,
            eq_type: "IIR".to_string(),
            eq_enabled: true,
            eq_preamp_db: 0.0,
            volume: 0.7,
            device_id: None,
            exclusive_mode: false,
            loudness: LoudnessConfig::default(),
            dynamic_loudness: DynamicLoudnessConfig::default(),
            saturation: SaturationConfig::default(),
            crossfeed: CrossfeedConfig::default(),
            dither: DitherConfig::default(),
            eq_bands: None,
            fir_taps: Some(1023),
            output_bits: 24,
        }
    }
}

impl EngineSettings {
    /// Fresh application settings, matching the standalone player's defaults.
    /// Unlike `from_env_defaults`, this never reads or changes process state.
    pub fn application_defaults() -> Self {
        Self {
            saturation: SaturationConfig {
                enabled: true,
                ..SaturationConfig::default()
            },
            dynamic_loudness: DynamicLoudnessConfig {
                enabled: true,
                ..DynamicLoudnessConfig::default()
            },
            ..Self::default()
        }
    }

    pub fn load_with_defaults(path: &Path, defaults: Self) -> Result<Self, String> {
        if !path.exists() {
            let settings = defaults.normalized();
            settings.save(path)?;
            return Ok(settings);
        }
        let content = fs::read_to_string(path)
            .map_err(|error| format!("Read engine settings '{}': {error}", path.display()))?;
        let settings: Self = serde_json::from_str(&content)
            .map_err(|error| format!("Parse engine settings '{}': {error}", path.display()))?;
        Ok(settings.normalized())
    }

    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let settings = Self::load_with_defaults(path, Self::from_env_defaults())?;
        // Explicit env flags override persisted JSON (the file predates newer
        // fields such as `streaming_first_buffer`; env is the dev rollback
        // switch for the windowed decode default).
        let mut settings = settings;
        if std::env::var_os("AUDIO_STREAMING_FIRST_BUFFER").is_some() {
            settings.streaming_first_buffer = env_flag(
                "AUDIO_STREAMING_FIRST_BUFFER",
                settings.streaming_first_buffer,
            );
        }
        if std::env::var_os("AUDIO_STREAMING_PCM_WINDOW_LIMIT_MIB").is_some() {
            settings.streaming_pcm_window_limit_mib = env_parse_clamped(
                "AUDIO_STREAMING_PCM_WINDOW_LIMIT_MIB",
                settings.streaming_pcm_window_limit_mib,
                0,
                MAX_STREAMING_PCM_WINDOW_LIMIT_MIB,
            );
        }
        log::info!("Loaded engine settings from {}", path.display());
        Ok(settings.normalized())
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "Failed to create settings directory '{}': {}",
                    parent.display(),
                    e
                )
            })?;
        }

        let mut content = serde_json::to_string_pretty(&self.clone().normalized())
            .map_err(|e| format!("Failed to serialize engine settings: {}", e))?;
        content.push('\n');
        atomic_write_settings(path, content.as_bytes())
    }

    pub fn from_env_defaults() -> Self {
        // Load .env file if it exists
        dotenv::dotenv().ok();
        let defaults = Self::application_defaults();

        let target_samplerate = env_parse("AUDIO_TARGET_SAMPLERATE");

        let resample_quality =
            parse_resample_quality(env_string_or("AUDIO_RESAMPLE_QUALITY", "hq").as_str());

        let use_cache = env_flag("AUDIO_USE_CACHE", false);

        let preemptive_resample = env_flag("AUDIO_PREEMPTIVE_RESAMPLE", true);
        let streaming_first_buffer = env_flag("AUDIO_STREAMING_FIRST_BUFFER", true);
        let streaming_pcm_window_limit_mib = env_parse_clamped(
            "AUDIO_STREAMING_PCM_WINDOW_LIMIT_MIB",
            std::env::var("AUDIO_STREAMING_FULL_BUFFER_LIMIT_MIB")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB),
            0,
            MAX_STREAMING_PCM_WINDOW_LIMIT_MIB,
        );

        let use_next_prefetch = env_flag("AUDIO_USE_NEXT_PREFETCH", true);

        let eq_type = env_string_or("AUDIO_EQ_TYPE", "IIR");

        // Load loudness configuration with range validation (FIX for Defect 29)
        let loudness = LoudnessConfig {
            // target_lufs: typical range -30 to -6 LUFS (EBU R128: -23, streaming: -14 to -16)
            target_lufs: env_parse_clamped("AUDIO_TARGET_LUFS", -12.0, -30.0, -6.0),
            // true_peak_limit_db: must be <= 0 to prevent clipping, >= -3 for reasonable headroom
            true_peak_limit_db: env_parse_clamped("AUDIO_TRUE_PEAK_LIMIT", -0.5, -3.0, 0.0),
            // smoothing_time_ms: minimum 10ms to avoid audio artifacts, max 2000ms
            smoothing_time_ms: env_parse_clamped(
                "AUDIO_LOUDNESS_SMOOTHING_MS",
                200.0,
                10.0,
                2000.0,
            ),
            mode: parse_normalization_mode(
                env_string_or("AUDIO_NORMALIZATION_MODE", "track").as_str(),
            ),
            enabled: env_flag("AUDIO_LOUDNESS_NORMALIZATION", true),
            replaygain_reference_lufs: env_parse_clamped(
                "AUDIO_REPLAYGAIN_REFERENCE_LUFS",
                -18.0,
                -23.0,
                -12.0,
            ),
        };

        // Load phase response setting
        let phase_response =
            parse_phase_response(env_string_or("AUDIO_PHASE_RESPONSE", "linear").as_str());

        // Load saturation configuration with range validation (FIX for Defect 29)
        let saturation = SaturationConfig {
            sat_type: parse_saturation_type(
                env_string_or("AUDIO_SATURATION_TYPE", "tube").as_str(),
            ),
            // quality: Direct (no oversampling) — the pre-bump core behavior.
            // Oversampled modes stay opt-in until Lyne exposes a setting.
            quality: Default::default(),
            // drive: 0.0 (no saturation) to 2.0 (heavy saturation)
            drive: env_parse_clamped("AUDIO_SATURATION_DRIVE", 0.25, 0.0, 2.0),
            // threshold: 0.0 to 1.0 (normalized signal level)
            threshold: env_parse_clamped("AUDIO_SATURATION_THRESHOLD", 0.88, 0.0, 1.0),
            // mix: 0.0 (dry) to 1.0 (wet)
            mix: env_parse_clamped("AUDIO_SATURATION_MIX", 0.2, 0.0, 1.0),
            // input_gain_db: -20 to +20 dB
            input_gain_db: env_parse_clamped("AUDIO_SATURATION_INPUT_GAIN", 0.0, -20.0, 20.0),
            // output_gain_db: -20 to +20 dB
            output_gain_db: env_parse_clamped("AUDIO_SATURATION_OUTPUT_GAIN", 0.0, -20.0, 20.0),
            enabled: env_flag("AUDIO_SATURATION_ENABLED", defaults.saturation.enabled),
        };

        // Load dynamic loudness compensation configuration
        let dynamic_loudness = DynamicLoudnessConfig {
            // ref_volume_db: -30 to 0 dB (typical: -15 to -20)
            ref_volume_db: env_parse_clamped("AUDIO_DYNAMIC_LOUDNESS_REF_DB", -15.0, -30.0, 0.0),
            // transition_db: 10 to 40 dB (compensation range)
            transition_db: env_parse_clamped(
                "AUDIO_DYNAMIC_LOUDNESS_TRANSITION_DB",
                25.0,
                10.0,
                40.0,
            ),
            // strength: 0.0 to 1.0
            strength: env_parse_clamped("AUDIO_DYNAMIC_LOUDNESS_STRENGTH", 1.0, 0.0, 1.0),
            // pre_gain_db: -6 to 0 dB (headroom for bass boost)
            pre_gain_db: env_parse_clamped("AUDIO_DYNAMIC_LOUDNESS_PRE_GAIN_DB", -3.0, -6.0, 0.0),
            enabled: env_flag(
                "AUDIO_DYNAMIC_LOUDNESS_ENABLED",
                defaults.dynamic_loudness.enabled,
            ),
        };

        // Load output bit depth for noise shaper (M-1 fix)
        let output_bits = env_parse_clamped("AUDIO_OUTPUT_BITS", 24_u32, 8_u32, 32_u32);

        log::info!("Loaded config: Quality={:?}, Phase={:?}, Cache={}, Preemptive={}, StreamingFirstBuffer={}, StreamingPcmWindowLimitMiB={}, EQ={}, Loudness={} LUFS, DynamicLoudness={} (ref={}dB), Saturation={}",
            resample_quality, phase_response, use_cache, preemptive_resample, streaming_first_buffer, streaming_pcm_window_limit_mib, eq_type, loudness.target_lufs,
            dynamic_loudness.enabled, dynamic_loudness.ref_volume_db, saturation.enabled);

        Self {
            target_samplerate,
            resample_quality,
            phase_response,
            use_cache,
            preemptive_resample,
            streaming_first_buffer,
            streaming_pcm_window_limit_mib,
            use_next_prefetch,
            eq_type,
            eq_enabled: true,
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
    }

    pub fn normalized(mut self) -> Self {
        self.volume = self.volume.clamp(0.0, 1.0);
        self.eq_preamp_db = if self.eq_preamp_db.is_finite() {
            self.eq_preamp_db.clamp(-12.0, 12.0)
        } else {
            0.0
        };
        self.output_bits = self.output_bits.clamp(8, 32);
        self.loudness.target_lufs = self.loudness.target_lufs.clamp(-30.0, -6.0);
        self.loudness.true_peak_limit_db = self.loudness.true_peak_limit_db.clamp(-3.0, 0.0);
        self.loudness.smoothing_time_ms = self.loudness.smoothing_time_ms.clamp(10.0, 2000.0);
        self.loudness.replaygain_reference_lufs =
            self.loudness.replaygain_reference_lufs.clamp(-23.0, -12.0);
        self.streaming_pcm_window_limit_mib =
            clamp_streaming_pcm_window_limit_mib(self.streaming_pcm_window_limit_mib);
        self.saturation.drive = self.saturation.drive.clamp(0.0, 2.0);
        self.saturation.threshold = self.saturation.threshold.clamp(0.0, 1.0);
        self.saturation.mix = self.saturation.mix.clamp(0.0, 1.0);
        self.saturation.input_gain_db = self.saturation.input_gain_db.clamp(-20.0, 20.0);
        self.saturation.output_gain_db = self.saturation.output_gain_db.clamp(-20.0, 20.0);
        self.crossfeed.mix = self.crossfeed.mix.clamp(0.0, 1.0);
        self.dynamic_loudness.ref_volume_db = self.dynamic_loudness.ref_volume_db.clamp(-30.0, 0.0);
        self.dynamic_loudness.transition_db = self.dynamic_loudness.transition_db.clamp(10.0, 40.0);
        self.dynamic_loudness.strength = self.dynamic_loudness.strength.clamp(0.0, 1.0);
        self.dynamic_loudness.pre_gain_db = self.dynamic_loudness.pre_gain_db.clamp(-6.0, 0.0);
        if let Some(eq_bands) = self.eq_bands.take() {
            self.eq_bands = Some(
                normalize_eq_bands(eq_bands, |_| {})
                    .into_iter()
                    .map(|(key, gain)| {
                        (
                            key,
                            if gain.is_finite() {
                                gain.clamp(-15.0, 15.0)
                            } else {
                                0.0
                            },
                        )
                    })
                    .collect(),
            );
        }
        self
    }

    pub fn apply_update(&mut self, update: EngineSettingsUpdate) {
        if let Some(volume) = update.volume {
            self.volume = volume.clamp(0.0, 1.0);
        }
        if let Some(device_id) = update.device_id {
            self.device_id = device_id;
        }
        if let Some(exclusive_mode) = update.exclusive_mode {
            self.exclusive_mode = exclusive_mode;
        }
        if let Some(enabled) = update.eq_enabled {
            self.eq_enabled = enabled;
        }
        if let Some(preamp_db) = update.eq_preamp_db {
            self.eq_preamp_db = preamp_db.clamp(-12.0, 12.0);
        }
        if let Some(eq_type) = update.eq_type {
            self.eq_type = eq_type;
        }
        if let Some(eq_bands) = update.eq_bands {
            self.eq_bands = Some(
                normalize_eq_bands(eq_bands, |_| {})
                    .into_iter()
                    .map(|(key, gain)| {
                        (
                            key,
                            if gain.is_finite() {
                                gain.clamp(-15.0, 15.0)
                            } else {
                                0.0
                            },
                        )
                    })
                    .collect(),
            );
        }
        if let Some(fir_taps) = update.fir_taps {
            self.fir_taps = Some(fir_taps);
        }
        if let Some(dither_enabled) = update.dither_enabled {
            self.dither.enabled = dither_enabled;
        }
        if let Some(output_bits) = update.output_bits {
            self.output_bits = output_bits.clamp(8, 32);
        }
        if let Some(curve) = update.noise_shaper_curve {
            self.dither.noise_shaper_curve = parse_noise_shaper_curve(&curve);
        }
        if let Some(loudness_enabled) = update.loudness_enabled {
            self.loudness.enabled = loudness_enabled;
        }
        if let Some(mode) = update.loudness_mode {
            self.loudness.mode = parse_normalization_mode(&mode);
        }
        if let Some(target_lufs) = update.target_lufs {
            self.loudness.target_lufs = target_lufs.clamp(-30.0, -6.0);
        }
        if let Some(preamp_db) = update.preamp_db {
            self.dynamic_loudness.pre_gain_db = preamp_db.clamp(-6.0, 0.0);
        }
        if let Some(saturation_enabled) = update.saturation_enabled {
            self.saturation.enabled = saturation_enabled;
        }
        if let Some(saturation_drive) = update.saturation_drive {
            self.saturation.drive = saturation_drive.clamp(0.0, 2.0);
        }
        if let Some(saturation_mix) = update.saturation_mix {
            self.saturation.mix = saturation_mix.clamp(0.0, 1.0);
        }
        if let Some(crossfeed_enabled) = update.crossfeed_enabled {
            self.crossfeed.enabled = crossfeed_enabled;
        }
        if let Some(crossfeed_mix) = update.crossfeed_mix {
            self.crossfeed.mix = crossfeed_mix.clamp(0.0, 1.0);
        }
        if let Some(dynamic_loudness_enabled) = update.dynamic_loudness_enabled {
            self.dynamic_loudness.enabled = dynamic_loudness_enabled;
        }
        if let Some(dynamic_loudness_strength) = update.dynamic_loudness_strength {
            self.dynamic_loudness.strength = dynamic_loudness_strength.clamp(0.0, 1.0);
        }
        if let Some(target_samplerate) = update.target_samplerate {
            self.target_samplerate = target_samplerate;
        }
        if let Some(quality) = update.resample_quality {
            self.resample_quality = parse_resample_quality(&quality);
        }
        if let Some(use_cache) = update.use_cache {
            self.use_cache = use_cache;
        }
        if let Some(preemptive_resample) = update.preemptive_resample {
            self.preemptive_resample = preemptive_resample;
        }
        if let Some(streaming_first_buffer) = update.streaming_first_buffer {
            self.streaming_first_buffer = streaming_first_buffer;
        }
        if let Some(streaming_pcm_window_limit_mib) = update.streaming_pcm_window_limit_mib {
            self.streaming_pcm_window_limit_mib =
                clamp_streaming_pcm_window_limit_mib(streaming_pcm_window_limit_mib);
        }
        if let Some(use_next_prefetch) = update.use_next_prefetch {
            self.use_next_prefetch = use_next_prefetch;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EngineSettingsUpdate {
    pub volume: Option<f32>,
    /// Tri-state PATCH semantics:
    /// - `None`: leave existing device selection unchanged
    /// - `Some(Some(id))`: select the given output device
    /// - `Some(None)`: clear the current device selection
    #[serde(default, deserialize_with = "deserialize_present_optional")]
    pub device_id: Option<Option<usize>>,
    pub exclusive_mode: Option<bool>,
    pub eq_type: Option<String>,
    pub eq_enabled: Option<bool>,
    pub eq_preamp_db: Option<f64>,
    pub eq_bands: Option<HashMap<String, f64>>,
    pub fir_taps: Option<usize>,
    pub dither_enabled: Option<bool>,
    pub output_bits: Option<u32>,
    pub noise_shaper_curve: Option<String>,
    pub loudness_enabled: Option<bool>,
    pub loudness_mode: Option<String>,
    pub target_lufs: Option<f64>,
    pub preamp_db: Option<f64>,
    pub saturation_enabled: Option<bool>,
    pub saturation_drive: Option<f64>,
    pub saturation_mix: Option<f64>,
    pub crossfeed_enabled: Option<bool>,
    pub crossfeed_mix: Option<f64>,
    pub dynamic_loudness_enabled: Option<bool>,
    pub dynamic_loudness_strength: Option<f64>,
    /// Tri-state PATCH semantics:
    /// - `None`: leave current target samplerate unchanged
    /// - `Some(Some(rate))`: set an explicit target samplerate
    /// - `Some(None)`: clear the target and follow source / device defaults
    #[serde(default, deserialize_with = "deserialize_present_optional")]
    pub target_samplerate: Option<Option<u32>>,
    pub resample_quality: Option<String>,
    pub use_cache: Option<bool>,
    pub preemptive_resample: Option<bool>,
    pub streaming_first_buffer: Option<bool>,
    #[serde(alias = "streaming_full_buffer_limit_mib")]
    pub streaming_pcm_window_limit_mib: Option<u64>,
    pub use_next_prefetch: Option<bool>,
}

impl EngineSettingsUpdate {
    pub fn changed_fields(&self) -> Vec<&'static str> {
        let mut fields = Vec::with_capacity(29);
        macro_rules! push_if_present {
            ($field:ident) => {
                if self.$field.is_some() {
                    fields.push(stringify!($field));
                }
            };
        }

        push_if_present!(volume);
        push_if_present!(device_id);
        push_if_present!(exclusive_mode);
        push_if_present!(eq_type);
        push_if_present!(eq_enabled);
        push_if_present!(eq_preamp_db);
        push_if_present!(eq_bands);
        push_if_present!(fir_taps);
        push_if_present!(dither_enabled);
        push_if_present!(output_bits);
        push_if_present!(noise_shaper_curve);
        push_if_present!(loudness_enabled);
        push_if_present!(loudness_mode);
        push_if_present!(target_lufs);
        push_if_present!(preamp_db);
        push_if_present!(saturation_enabled);
        push_if_present!(saturation_drive);
        push_if_present!(saturation_mix);
        push_if_present!(crossfeed_enabled);
        push_if_present!(crossfeed_mix);
        push_if_present!(dynamic_loudness_enabled);
        push_if_present!(dynamic_loudness_strength);
        push_if_present!(target_samplerate);
        push_if_present!(resample_quality);
        push_if_present!(use_cache);
        push_if_present!(preemptive_resample);
        push_if_present!(streaming_first_buffer);
        push_if_present!(streaming_pcm_window_limit_mib);
        push_if_present!(use_next_prefetch);
        fields
    }

    pub fn is_empty(&self) -> bool {
        self.changed_fields().is_empty()
    }
}

fn deserialize_present_optional<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

pub(crate) fn atomic_write_settings(path: &Path, content: &[u8]) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let temp_path = unique_settings_temp_path(path, parent);
    let write_result = (|| -> Result<(), String> {
        let mut temp = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp_path)
            .map_err(|e| {
                format!(
                    "Failed to create temporary settings file '{}': {}",
                    temp_path.display(),
                    e
                )
            })?;
        temp.write_all(content).map_err(|e| {
            format!(
                "Failed to write temporary settings file '{}': {}",
                temp_path.display(),
                e
            )
        })?;
        temp.sync_all().map_err(|e| {
            format!(
                "Failed to flush temporary settings file '{}': {}",
                temp_path.display(),
                e
            )
        })?;
        drop(temp);
        replace_settings_file(&temp_path, path).map_err(|e| {
            format!(
                "Failed to replace settings '{}' with '{}': {}",
                path.display(),
                temp_path.display(),
                e
            )
        })?;
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    write_result
}

fn unique_settings_temp_path(path: &Path, parent: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("settings.json");
    let nonce = SETTINGS_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(
        ".{}.{}.{}.tmp",
        file_name,
        std::process::id(),
        nonce
    ))
}

#[cfg(not(windows))]
pub(crate) fn replace_settings_file(temp_path: &Path, destination: &Path) -> std::io::Result<()> {
    fs::rename(temp_path, destination)
}

#[cfg(windows)]
pub(crate) fn replace_settings_file(temp_path: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, ReplaceFileW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        REPLACEFILE_WRITE_THROUGH,
    };

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    let replacement = wide(temp_path);
    let target = wide(destination);
    // SAFETY: both paths are valid, null-terminated UTF-16 buffers kept alive
    // throughout the call; optional backup and reserved parameters are null.
    let succeeded = unsafe {
        if destination.exists() {
            ReplaceFileW(
                target.as_ptr(),
                replacement.as_ptr(),
                std::ptr::null(),
                REPLACEFILE_WRITE_THROUGH,
                std::ptr::null(),
                std::ptr::null(),
            )
        } else {
            MoveFileExW(
                replacement.as_ptr(),
                target.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
    };

    if succeeded == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn default_streaming_pcm_window_limit_mib() -> u64 {
    DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB
}

/// Serde default for the windowed-first decode switch. The JSON file predates
/// the field, and a plain `#[serde(default)]` would resolve to `false` for an
/// absent key — silently forcing legacy full-buffer decoding.
fn default_streaming_first_buffer() -> bool {
    true
}

fn clamp_streaming_pcm_window_limit_mib(value: u64) -> u64 {
    let process_limit_mib = crate::diagnostics::decode_memory_budget().limit_bytes / (1024 * 1024);
    value
        .min(MAX_STREAMING_PCM_WINDOW_LIMIT_MIB)
        .min(process_limit_mib as u64)
}

pub(crate) fn default_eq_enabled() -> bool {
    true
}

fn default_use_next_prefetch() -> bool {
    true
}

impl Default for RuntimeServerConfig {
    fn default() -> Self {
        Self {
            analysis_max_concurrency: 2,
            analysis_max_blocking_threads: 2,
            analysis_task_timeout_secs: 180,
            library_scan_max_concurrency: 1,
            library_scan_max_workers: 2,
            library_scan_cover_max_bytes: 8 * 1024 * 1024,
            scan_task_max_entries: 512,
            scan_task_ttl_secs: 600,
            cache_max_bytes: DEFAULT_CACHE_MAX_BYTES,
            allowed_origins: Vec::new(),
            webdav_fallback: None,
        }
    }
}

impl RuntimeServerConfig {
    pub fn from_env() -> Self {
        dotenv::dotenv().ok();
        let analysis_max_concurrency = read_env_usize("ANALYSIS_MAX_CONCURRENCY", 2).max(1);
        let analysis_max_blocking_threads = read_env_usize(
            "ANALYSIS_MAX_BLOCKING_THREADS",
            analysis_max_concurrency.max(2),
        )
        .max(1);
        let analysis_task_timeout_secs = read_env_u64("ANALYSIS_TASK_TIMEOUT_SECS", 180).max(1);
        let library_scan_max_concurrency =
            read_env_usize("LIBRARY_SCAN_MAX_CONCURRENCY", 1).clamp(1, 4);
        let library_scan_max_workers = read_env_usize("LIBRARY_SCAN_MAX_WORKERS", 2).clamp(1, 8);
        let library_scan_cover_max_bytes =
            read_env_u64("LIBRARY_SCAN_COVER_MAX_BYTES", 8 * 1024 * 1024).max(1);
        let scan_task_max_entries = read_env_usize("SCAN_TASK_MAX_ENTRIES", 512).max(1);
        let scan_task_ttl_secs = read_env_u64("SCAN_TASK_TTL_SECS", 600).max(1);
        let cache_max_bytes = read_env_u64(ENV_AUDIO_CACHE_MAX_BYTES, DEFAULT_CACHE_MAX_BYTES);
        let allowed_origins = configured_allowed_origins_from_env();
        let webdav_fallback = read_webdav_fallback_from_env();

        Self {
            analysis_max_concurrency,
            analysis_max_blocking_threads,
            analysis_task_timeout_secs,
            library_scan_max_concurrency,
            library_scan_max_workers,
            library_scan_cover_max_bytes,
            scan_task_max_entries,
            scan_task_ttl_secs,
            cache_max_bytes,
            allowed_origins,
            webdav_fallback,
        }
    }
}

impl ResolvedConfig {
    pub fn new(settings: EngineSettings, server: RuntimeServerConfig) -> Self {
        Self {
            settings: settings.normalized(),
            server,
        }
    }
}

fn read_env_usize(key: &str, default: usize) -> usize {
    env_parse_or(key, default)
}

fn read_env_u64(key: &str, default: u64) -> u64 {
    env_parse_or(key, default)
}

fn configured_allowed_origins_from_env() -> Vec<String> {
    // Native HTTP/WS clients send no browser Origin, so no origin is allowed
    // by default; browser-based tools must opt in explicitly.
    env::var(audio_runtime_paths::ENV_AUDIO_ALLOWED_ORIGINS)
        .ok()
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|origin| !origin.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

fn read_webdav_fallback_from_env() -> Option<WebDavFallbackConfig> {
    let base_url = env::var("WEBDAV_URL").unwrap_or_default();
    if base_url.trim().is_empty() {
        return None;
    }

    Some(WebDavFallbackConfig {
        base_url,
        username: env::var("WEBDAV_USER").ok(),
        password: env::var("WEBDAV_PASS").ok(),
    })
}

pub fn parse_resample_quality(value: &str) -> ResampleQuality {
    match value.to_lowercase().as_str() {
        "low" => ResampleQuality::Low,
        "std" | "standard" => ResampleQuality::Standard,
        "uhq" | "ultrahigh" | "ultra_high" => ResampleQuality::UltraHigh,
        _ => ResampleQuality::High,
    }
}

pub fn parse_phase_response(value: &str) -> PhaseResponse {
    match value.to_lowercase().as_str() {
        "minimum" | "min" => PhaseResponse::Minimum,
        "maximum" | "max" => PhaseResponse::Maximum,
        _ => PhaseResponse::Linear,
    }
}

pub fn parse_saturation_type(value: &str) -> SaturationType {
    match value.to_lowercase().as_str() {
        "tape" => SaturationType::Tape,
        "transistor" => SaturationType::Transistor,
        _ => SaturationType::Tube,
    }
}

pub fn resample_quality_to_string(value: ResampleQuality) -> String {
    match value {
        ResampleQuality::Low => "low".to_string(),
        ResampleQuality::Standard => "std".to_string(),
        ResampleQuality::High => "hq".to_string(),
        ResampleQuality::UltraHigh => "uhq".to_string(),
    }
}

pub fn parse_normalization_mode(value: &str) -> NormalizationMode {
    match value.to_lowercase().as_str() {
        "album" => NormalizationMode::Album,
        "streaming" => NormalizationMode::Streaming,
        "replaygain_track" | "rg_track" => NormalizationMode::ReplayGainTrack,
        "replaygain_album" | "rg_album" => NormalizationMode::ReplayGainAlbum,
        _ => NormalizationMode::Track,
    }
}

pub fn normalization_mode_to_string(value: NormalizationMode) -> String {
    match value {
        NormalizationMode::Track => "track".to_string(),
        NormalizationMode::Album => "album".to_string(),
        NormalizationMode::Streaming => "streaming".to_string(),
        NormalizationMode::ReplayGainTrack => "replaygain_track".to_string(),
        NormalizationMode::ReplayGainAlbum => "replaygain_album".to_string(),
    }
}

pub fn parse_noise_shaper_curve(value: &str) -> crate::processor::NoiseShaperCurve {
    match value.to_lowercase().as_str() {
        "fweighted9" | "f_weighted9" | "f-weighted9" => {
            crate::processor::NoiseShaperCurve::FWeighted9
        }
        "modifiede9" | "modified_e9" | "modified-e9" => {
            crate::processor::NoiseShaperCurve::ModifiedE9
        }
        "improvede9" | "improved_e9" | "improved-e9" => {
            crate::processor::NoiseShaperCurve::ImprovedE9
        }
        "tpdfonly" | "tpdf_only" | "tpdf-only" => crate::processor::NoiseShaperCurve::TpdfOnly,
        _ => crate::processor::NoiseShaperCurve::Lipshitz5,
    }
}

pub fn noise_shaper_curve_to_string(value: crate::processor::NoiseShaperCurve) -> String {
    match value {
        crate::processor::NoiseShaperCurve::Lipshitz5 => "Lipshitz5".to_string(),
        crate::processor::NoiseShaperCurve::FWeighted9 => "FWeighted9".to_string(),
        crate::processor::NoiseShaperCurve::ModifiedE9 => "ModifiedE9".to_string(),
        crate::processor::NoiseShaperCurve::ImprovedE9 => "ImprovedE9".to_string(),
        crate::processor::NoiseShaperCurve::TpdfOnly => "TpdfOnly".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn unique_settings_path(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time should be after UNIX_EPOCH")
            .as_nanos();
        env::temp_dir().join(format!("audio_engine_{name}_{nanos}.json"))
    }

    #[test]
    fn engine_settings_default_uses_persistent_defaults() {
        let settings = EngineSettings::default();

        assert_eq!(settings.volume, 0.7);
        assert_eq!(settings.output_bits, 24);
        assert!(!settings.dynamic_loudness.enabled);
        assert!(settings.use_next_prefetch);
        assert_eq!(
            settings.streaming_pcm_window_limit_mib,
            DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB.min(
                (crate::diagnostics::decode_memory_budget().limit_bytes / (1024 * 1024)) as u64
            )
        );
        assert_eq!(settings.fir_taps, Some(1023));
        assert_eq!(settings.resample_quality, ResampleQuality::High);
    }

    #[test]
    fn engine_settings_normalized_clamps_streaming_pcm_window_limit() {
        let settings = EngineSettings {
            streaming_pcm_window_limit_mib: MAX_STREAMING_PCM_WINDOW_LIMIT_MIB + 1,
            ..EngineSettings::default()
        }
        .normalized();

        assert_eq!(
            settings.streaming_pcm_window_limit_mib,
            MAX_STREAMING_PCM_WINDOW_LIMIT_MIB.min(
                (crate::diagnostics::decode_memory_budget().limit_bytes / (1024 * 1024)) as u64
            )
        );
    }

    #[test]
    fn old_eq_json_keeps_enabled_curve_and_zero_preamp_on_restart() {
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
        let loaded = EngineSettings::load_from_file(&path).unwrap();
        assert!(loaded.eq_enabled);
        assert_eq!(loaded.eq_preamp_db, 0.0);
        assert_eq!(loaded.eq_bands.as_ref().unwrap()["31"], 15.0);
        assert_eq!(loaded.eq_bands.as_ref().unwrap()["16000"], -15.0);
        loaded.save(&path).unwrap();
        assert!(EngineSettings::load_from_file(&path).unwrap().eq_enabled);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn engine_settings_round_trips_json() {
        let path = unique_settings_path("roundtrip");
        let mut settings = EngineSettings {
            volume: 0.42,
            ..Default::default()
        };
        settings.dynamic_loudness.enabled = true;

        settings.save(&path).expect("settings should save");
        let loaded = EngineSettings::load_from_file(&path).expect("settings should load");
        let _ = fs::remove_file(&path);

        assert!((loaded.volume - 0.42).abs() < f32::EPSILON);
        assert!(loaded.dynamic_loudness.enabled);
    }

    #[test]
    fn engine_settings_update_distinguishes_missing_null_and_value() {
        let missing: EngineSettingsUpdate =
            serde_json::from_str("{}").expect("missing patch should parse");
        assert_eq!(missing.device_id, None);
        assert_eq!(missing.target_samplerate, None);

        let cleared: EngineSettingsUpdate =
            serde_json::from_str(r#"{"device_id":null,"target_samplerate":null}"#)
                .expect("null patch should parse");
        assert_eq!(cleared.device_id, Some(None));
        assert_eq!(cleared.target_samplerate, Some(None));

        let selected: EngineSettingsUpdate =
            serde_json::from_str(r#"{"device_id":3,"target_samplerate":96000}"#)
                .expect("value patch should parse");
        assert_eq!(selected.device_id, Some(Some(3)));
        assert_eq!(selected.target_samplerate, Some(Some(96_000)));
    }

    #[test]
    fn engine_settings_missing_file_bootstraps_default_file() {
        let path = unique_settings_path("missing");
        let settings =
            EngineSettings::load_from_file(&path).expect("missing settings should bootstrap");
        let exists = path.exists();
        let _ = fs::remove_file(&path);

        assert!(exists);
        assert_eq!(settings.output_bits, 24);
    }

    #[test]
    fn runtime_server_config_reads_and_clamps_env_defaults() {
        env::set_var("ANALYSIS_MAX_CONCURRENCY", "0");
        env::set_var("ANALYSIS_MAX_BLOCKING_THREADS", "4");
        env::set_var("ANALYSIS_TASK_TIMEOUT_SECS", "0");
        env::set_var("LIBRARY_SCAN_MAX_CONCURRENCY", "0");
        env::set_var("LIBRARY_SCAN_MAX_WORKERS", "0");
        env::set_var("LIBRARY_SCAN_COVER_MAX_BYTES", "1048576");
        env::set_var("SCAN_TASK_MAX_ENTRIES", "32");
        env::set_var("SCAN_TASK_TTL_SECS", "90");
        env::set_var(
            audio_runtime_paths::ENV_AUDIO_ALLOWED_ORIGINS,
            "http://example.test, http://localhost:8080",
        );
        env::set_var("WEBDAV_URL", "https://dav.example.test");
        env::set_var("WEBDAV_USER", "user");
        env::set_var("WEBDAV_PASS", "pass");

        let config = RuntimeServerConfig::from_env();

        env::remove_var("ANALYSIS_MAX_CONCURRENCY");
        env::remove_var("ANALYSIS_MAX_BLOCKING_THREADS");
        env::remove_var("ANALYSIS_TASK_TIMEOUT_SECS");
        env::remove_var("LIBRARY_SCAN_MAX_CONCURRENCY");
        env::remove_var("LIBRARY_SCAN_MAX_WORKERS");
        env::remove_var("LIBRARY_SCAN_COVER_MAX_BYTES");
        env::remove_var("SCAN_TASK_MAX_ENTRIES");
        env::remove_var("SCAN_TASK_TTL_SECS");
        env::remove_var(audio_runtime_paths::ENV_AUDIO_ALLOWED_ORIGINS);
        assert!(RuntimeServerConfig::from_env().allowed_origins.is_empty());
        env::remove_var("WEBDAV_URL");
        env::remove_var("WEBDAV_USER");
        env::remove_var("WEBDAV_PASS");

        assert_eq!(config.analysis_max_concurrency, 1);
        assert_eq!(config.analysis_max_blocking_threads, 4);
        assert_eq!(config.analysis_task_timeout_secs, 1);
        assert_eq!(config.library_scan_max_concurrency, 1);
        assert_eq!(config.library_scan_max_workers, 1);
        assert_eq!(config.library_scan_cover_max_bytes, 1_048_576);
        assert_eq!(config.scan_task_max_entries, 32);
        assert_eq!(config.scan_task_ttl_secs, 90);
        assert_eq!(config.allowed_origins.len(), 2);
        let fallback = config
            .webdav_fallback
            .expect("webdav fallback should be present");
        assert_eq!(fallback.base_url, "https://dav.example.test");
        assert_eq!(fallback.username.as_deref(), Some("user"));
        assert_eq!(fallback.password.as_deref(), Some("pass"));
    }

    #[test]
    fn normalize_eq_bands_maps_legacy_aliases_to_canonical_names() {
        let bands = HashMap::from([
            ("1k".to_string(), 1.5),
            ("2k".to_string(), -0.5),
            ("16000".to_string(), 0.75),
        ]);

        let normalized = normalize_eq_bands(bands, |_| {});

        assert_eq!(normalized.get("1000"), Some(&1.5));
        assert_eq!(normalized.get("2000"), Some(&-0.5));
        assert_eq!(normalized.get("16000"), Some(&0.75));
        assert!(!normalized.contains_key("1k"));
        assert!(!normalized.contains_key("2k"));
    }

    #[test]
    fn engine_settings_normalized_rewrites_eq_band_aliases() {
        let settings = EngineSettings {
            eq_bands: Some(HashMap::from([
                ("1k".to_string(), 2.0),
                ("4k".to_string(), -1.0),
            ])),
            ..EngineSettings::default()
        }
        .normalized();

        let bands = settings.eq_bands.expect("eq bands should remain present");
        assert_eq!(bands.get("1000"), Some(&2.0));
        assert_eq!(bands.get("4000"), Some(&-1.0));
        assert!(!bands.contains_key("1k"));
        assert!(!bands.contains_key("4k"));
    }
}
