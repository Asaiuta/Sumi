//! Audio settings model, patches and domain rules. No process or file I/O.
pub(crate) mod rules;
use rules::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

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

pub const DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB: u64 = 128;
pub const MAX_STREAMING_PCM_WINDOW_LIMIT_MIB: u64 = 4096;

pub const EQ_BAND_FREQUENCIES: [u32; 10] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
pub const EQ_BAND_KEYS: [&str; 10] = [
    "31", "62", "125", "250", "500", "1000", "2000", "4000", "8000", "16000",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum EqType {
    #[default]
    #[serde(rename = "IIR")]
    Iir,
    #[serde(rename = "FIR")]
    Fir,
}

impl EqType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Iir => "IIR",
            Self::Fir => "FIR",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_uppercase().as_str() {
            "IIR" => Some(Self::Iir),
            "FIR" => Some(Self::Fir),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for EqType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).ok_or_else(|| serde::de::Error::custom("EQ type must be IIR or FIR"))
    }
}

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
    pub preemptive_resample: bool,
    #[serde(default = "default_streaming_pcm_window_limit_mib")]
    pub streaming_pcm_window_limit_mib: u64,
    #[serde(default = "default_use_next_prefetch")]
    pub use_next_prefetch: bool,
    pub eq_type: EqType,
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

impl Default for EngineSettings {
    fn default() -> Self {
        Self {
            target_samplerate: None,
            resample_quality: ResampleQuality::default(),
            phase_response: PhaseResponse::default(),
            preemptive_resample: true,
            streaming_pcm_window_limit_mib: DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB,
            use_next_prefetch: true,
            eq_type: EqType::Iir,
            eq_enabled: default_eq_enabled(),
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

    pub fn normalized(mut self) -> Self {
        self.volume = self.volume.clamp(0.0, 1.0);
        self.eq_preamp_db = if self.eq_preamp_db.is_finite() {
            clamp(self.eq_preamp_db, EQ_PREAMP_DB)
        } else {
            0.0
        };
        self.output_bits = self.output_bits.clamp(8, 32);
        self.loudness.target_lufs = clamp(self.loudness.target_lufs, TARGET_LUFS);
        self.loudness.true_peak_limit_db = self.loudness.true_peak_limit_db.clamp(-3.0, 0.0);
        self.loudness.smoothing_time_ms = self.loudness.smoothing_time_ms.clamp(10.0, 2000.0);
        self.loudness.replaygain_reference_lufs =
            self.loudness.replaygain_reference_lufs.clamp(-23.0, -12.0);
        self.streaming_pcm_window_limit_mib = self
            .streaming_pcm_window_limit_mib
            .min(MAX_STREAMING_PCM_WINDOW_LIMIT_MIB);
        self.saturation.drive = clamp(self.saturation.drive, SATURATION_DRIVE);
        self.saturation.threshold = clamp(self.saturation.threshold, UNIT_INTERVAL);
        self.saturation.mix = clamp(self.saturation.mix, UNIT_INTERVAL);
        self.saturation.input_gain_db = self.saturation.input_gain_db.clamp(-20.0, 20.0);
        self.saturation.output_gain_db = self.saturation.output_gain_db.clamp(-20.0, 20.0);
        self.crossfeed.mix = clamp(self.crossfeed.mix, UNIT_INTERVAL);
        self.dynamic_loudness.ref_volume_db = self.dynamic_loudness.ref_volume_db.clamp(-30.0, 0.0);
        self.dynamic_loudness.transition_db = self.dynamic_loudness.transition_db.clamp(10.0, 40.0);
        self.dynamic_loudness.strength = clamp(self.dynamic_loudness.strength, UNIT_INTERVAL);
        self.dynamic_loudness.pre_gain_db = clamp(self.dynamic_loudness.pre_gain_db, PREAMP_DB);
        if let Some(eq_bands) = self.eq_bands.take() {
            self.eq_bands = Some(
                normalize_eq_bands(eq_bands, |_| {})
                    .into_iter()
                    .map(|(key, gain)| {
                        (
                            key,
                            if gain.is_finite() {
                                clamp(gain, EQ_GAIN_DB)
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

    pub fn apply_update(&mut self, update: EngineSettingsUpdate) -> Result<(), String> {
        validate_update(&update)?;
        if let Some(volume) = update.volume {
            self.volume = volume;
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
            self.eq_preamp_db = preamp_db;
        }
        if let Some(eq_type) = update.eq_type {
            self.eq_type = EqType::parse(&eq_type).expect("validated setting");
        }
        if let Some(eq_bands) = update.eq_bands {
            self.eq_bands = Some(eq_bands);
        }
        if let Some(fir_taps) = update.fir_taps {
            self.fir_taps = Some(fir_taps);
        }
        if let Some(dither_enabled) = update.dither_enabled {
            self.dither.enabled = dither_enabled;
        }
        if let Some(output_bits) = update.output_bits {
            self.output_bits = output_bits;
        }
        if let Some(curve) = update.noise_shaper_curve {
            self.dither.noise_shaper_curve =
                parse_noise_shaper_curve(&curve).expect("validated setting");
        }
        if let Some(loudness_enabled) = update.loudness_enabled {
            self.loudness.enabled = loudness_enabled;
        }
        if let Some(mode) = update.loudness_mode {
            self.loudness.mode = parse_normalization_mode(&mode).expect("validated setting");
        }
        if let Some(target_lufs) = update.target_lufs {
            self.loudness.target_lufs = target_lufs;
        }
        if let Some(preamp_db) = update.preamp_db {
            self.dynamic_loudness.pre_gain_db = preamp_db;
        }
        if let Some(saturation_enabled) = update.saturation_enabled {
            self.saturation.enabled = saturation_enabled;
        }
        if let Some(saturation_drive) = update.saturation_drive {
            self.saturation.drive = saturation_drive;
        }
        if let Some(saturation_mix) = update.saturation_mix {
            self.saturation.mix = saturation_mix;
        }
        if let Some(crossfeed_enabled) = update.crossfeed_enabled {
            self.crossfeed.enabled = crossfeed_enabled;
        }
        if let Some(crossfeed_mix) = update.crossfeed_mix {
            self.crossfeed.mix = crossfeed_mix;
        }
        if let Some(dynamic_loudness_enabled) = update.dynamic_loudness_enabled {
            self.dynamic_loudness.enabled = dynamic_loudness_enabled;
        }
        if let Some(dynamic_loudness_strength) = update.dynamic_loudness_strength {
            self.dynamic_loudness.strength = dynamic_loudness_strength;
        }
        if let Some(target_samplerate) = update.target_samplerate {
            self.target_samplerate = target_samplerate;
        }
        if let Some(quality) = update.resample_quality {
            self.resample_quality = parse_resample_quality(&quality).expect("validated setting");
        }
        if let Some(preemptive_resample) = update.preemptive_resample {
            self.preemptive_resample = preemptive_resample;
        }
        if let Some(streaming_pcm_window_limit_mib) = update.streaming_pcm_window_limit_mib {
            self.streaming_pcm_window_limit_mib = streaming_pcm_window_limit_mib;
        }
        if let Some(use_next_prefetch) = update.use_next_prefetch {
            self.use_next_prefetch = use_next_prefetch;
        }
        *self = self.clone().normalized();
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum SettingField {
    Volume,
    DeviceId,
    ExclusiveMode,
    EqType,
    EqBands,
    EqEnabled,
    EqPreampDb,
    FirTaps,
    DitherEnabled,
    OutputBits,
    NoiseShaperCurve,
    LoudnessEnabled,
    LoudnessMode,
    TargetLufs,
    PreampDb,
    SaturationEnabled,
    SaturationDrive,
    SaturationMix,
    CrossfeedEnabled,
    CrossfeedMix,
    DynamicLoudnessEnabled,
    DynamicLoudnessStrength,
    TargetSamplerate,
    ResampleQuality,
    PreemptiveResample,
    StreamingPcmWindowLimitMib,
    UseNextPrefetch,
}

impl SettingField {
    pub(crate) const ALL: [Self; 27] = [
        Self::Volume,
        Self::DeviceId,
        Self::ExclusiveMode,
        Self::EqType,
        Self::EqBands,
        Self::EqEnabled,
        Self::EqPreampDb,
        Self::FirTaps,
        Self::DitherEnabled,
        Self::OutputBits,
        Self::NoiseShaperCurve,
        Self::LoudnessEnabled,
        Self::LoudnessMode,
        Self::TargetLufs,
        Self::PreampDb,
        Self::SaturationEnabled,
        Self::SaturationDrive,
        Self::SaturationMix,
        Self::CrossfeedEnabled,
        Self::CrossfeedMix,
        Self::DynamicLoudnessEnabled,
        Self::DynamicLoudnessStrength,
        Self::TargetSamplerate,
        Self::ResampleQuality,
        Self::PreemptiveResample,
        Self::StreamingPcmWindowLimitMib,
        Self::UseNextPrefetch,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Volume => "volume",
            Self::DeviceId => "device_id",
            Self::ExclusiveMode => "exclusive_mode",
            Self::EqType => "eq_type",
            Self::EqBands => "eq_bands",
            Self::EqEnabled => "eq_enabled",
            Self::EqPreampDb => "eq_preamp_db",
            Self::FirTaps => "fir_taps",
            Self::DitherEnabled => "dither_enabled",
            Self::OutputBits => "output_bits",
            Self::NoiseShaperCurve => "noise_shaper_curve",
            Self::LoudnessEnabled => "loudness_enabled",
            Self::LoudnessMode => "loudness_mode",
            Self::TargetLufs => "target_lufs",
            Self::PreampDb => "preamp_db",
            Self::SaturationEnabled => "saturation_enabled",
            Self::SaturationDrive => "saturation_drive",
            Self::SaturationMix => "saturation_mix",
            Self::CrossfeedEnabled => "crossfeed_enabled",
            Self::CrossfeedMix => "crossfeed_mix",
            Self::DynamicLoudnessEnabled => "dynamic_loudness_enabled",
            Self::DynamicLoudnessStrength => "dynamic_loudness_strength",
            Self::TargetSamplerate => "target_samplerate",
            Self::ResampleQuality => "resample_quality",
            Self::PreemptiveResample => "preemptive_resample",
            Self::StreamingPcmWindowLimitMib => "streaming_pcm_window_limit_mib",
            Self::UseNextPrefetch => "use_next_prefetch",
        }
    }

    pub(crate) fn is_eq(self) -> bool {
        matches!(
            self,
            Self::EqType | Self::EqBands | Self::EqEnabled | Self::EqPreampDb | Self::FirTaps
        )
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
    pub preemptive_resample: Option<bool>,
    pub streaming_pcm_window_limit_mib: Option<u64>,
    pub use_next_prefetch: Option<bool>,
}

impl EngineSettingsUpdate {
    pub(crate) fn changed_fields(&self) -> Vec<SettingField> {
        let mut fields = Vec::with_capacity(27);
        macro_rules! push_if_present {
            ($field:ident, $setting_field:ident) => {
                if self.$field.is_some() {
                    fields.push(SettingField::$setting_field);
                }
            };
        }

        push_if_present!(volume, Volume);
        push_if_present!(device_id, DeviceId);
        push_if_present!(exclusive_mode, ExclusiveMode);
        push_if_present!(eq_type, EqType);
        push_if_present!(eq_enabled, EqEnabled);
        push_if_present!(eq_preamp_db, EqPreampDb);
        push_if_present!(eq_bands, EqBands);
        push_if_present!(fir_taps, FirTaps);
        push_if_present!(dither_enabled, DitherEnabled);
        push_if_present!(output_bits, OutputBits);
        push_if_present!(noise_shaper_curve, NoiseShaperCurve);
        push_if_present!(loudness_enabled, LoudnessEnabled);
        push_if_present!(loudness_mode, LoudnessMode);
        push_if_present!(target_lufs, TargetLufs);
        push_if_present!(preamp_db, PreampDb);
        push_if_present!(saturation_enabled, SaturationEnabled);
        push_if_present!(saturation_drive, SaturationDrive);
        push_if_present!(saturation_mix, SaturationMix);
        push_if_present!(crossfeed_enabled, CrossfeedEnabled);
        push_if_present!(crossfeed_mix, CrossfeedMix);
        push_if_present!(dynamic_loudness_enabled, DynamicLoudnessEnabled);
        push_if_present!(dynamic_loudness_strength, DynamicLoudnessStrength);
        push_if_present!(target_samplerate, TargetSamplerate);
        push_if_present!(resample_quality, ResampleQuality);
        push_if_present!(preemptive_resample, PreemptiveResample);
        push_if_present!(streaming_pcm_window_limit_mib, StreamingPcmWindowLimitMib);
        push_if_present!(use_next_prefetch, UseNextPrefetch);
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

pub(crate) fn default_streaming_pcm_window_limit_mib() -> u64 {
    DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB
}

pub(crate) fn default_eq_enabled() -> bool {
    false
}

fn default_use_next_prefetch() -> bool {
    true
}

pub fn parse_resample_quality(value: &str) -> Option<ResampleQuality> {
    Some(match value.to_ascii_lowercase().as_str() {
        "low" => ResampleQuality::Low,
        "std" | "standard" => ResampleQuality::Standard,
        "uhq" | "ultrahigh" | "ultra_high" => ResampleQuality::UltraHigh,
        "hq" | "high" => ResampleQuality::High,
        _ => return None,
    })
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

pub fn parse_normalization_mode(value: &str) -> Option<NormalizationMode> {
    Some(match value.to_ascii_lowercase().as_str() {
        "album" => NormalizationMode::Album,
        "streaming" => NormalizationMode::Streaming,
        "replaygain_track" | "rg_track" => NormalizationMode::ReplayGainTrack,
        "replaygain_album" | "rg_album" => NormalizationMode::ReplayGainAlbum,
        "track" => NormalizationMode::Track,
        _ => return None,
    })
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

pub(crate) fn parse_noise_shaper_curve(value: &str) -> Option<crate::processor::NoiseShaperCurve> {
    Some(match value.to_ascii_lowercase().as_str() {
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
        "lipshitz5" => crate::processor::NoiseShaperCurve::Lipshitz5,
        _ => return None,
    })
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

    #[test]
    fn engine_settings_default_uses_persistent_defaults() {
        let settings = EngineSettings::default();

        assert_eq!(settings.volume, 0.7);
        assert_eq!(settings.output_bits, 24);
        assert!(!settings.dynamic_loudness.enabled);
        assert!(settings.use_next_prefetch);
        assert_eq!(
            settings.streaming_pcm_window_limit_mib,
            DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB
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
            MAX_STREAMING_PCM_WINDOW_LIMIT_MIB
        );
    }

    #[test]
    fn patch_rejects_invalid_values_before_changing_any_setting() {
        let mut settings = EngineSettings {
            streaming_pcm_window_limit_mib: MAX_STREAMING_PCM_WINDOW_LIMIT_MIB,
            ..EngineSettings::default()
        };
        let before = serde_json::to_value(&settings).unwrap();
        assert!(settings
            .apply_update(EngineSettingsUpdate {
                volume: Some(0.25),
                noise_shaper_curve: Some("unknown".into()),
                ..Default::default()
            })
            .is_err());
        assert_eq!(serde_json::to_value(&settings).unwrap(), before);

        settings
            .apply_update(EngineSettingsUpdate {
                volume: Some(0.25),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(settings.volume, 0.25);
        assert_eq!(
            settings.streaming_pcm_window_limit_mib,
            MAX_STREAMING_PCM_WINDOW_LIMIT_MIB
        );
    }

    #[test]
    fn eq_type_json_preserves_canonical_text_and_rejects_unknown_values() {
        let mut value = serde_json::to_value(EngineSettings::default()).unwrap();
        value["eq_type"] = serde_json::Value::String("fIr".into());
        let fir: EngineSettings = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(fir.eq_type, EqType::Fir);
        assert_eq!(serde_json::to_value(&fir).unwrap()["eq_type"], "FIR");

        value["eq_type"] = serde_json::Value::String("iIr".into());
        let iir: EngineSettings = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(iir.eq_type, EqType::Iir);
        assert_eq!(serde_json::to_value(&iir).unwrap()["eq_type"], "IIR");

        value["eq_type"] = serde_json::Value::String("anything-else".into());
        assert!(serde_json::from_value::<EngineSettings>(value).is_err());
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
