//! Audio settings model, patches and domain rules. No process or file I/O.
pub(crate) mod rules;
use rules::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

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

pub const MIN_FADE_DURATION_MS: u32 = 50;
pub const MAX_FADE_DURATION_MS: u32 = 500;
pub const DEFAULT_FADE_DURATION_MS: u32 = 250;
pub const MIN_CROSSFADE_DURATION_MS: u32 = 100;
pub const MAX_CROSSFADE_DURATION_MS: u32 = 5000;
pub const DEFAULT_CROSSFADE_DURATION_MS: u32 = 500;
pub const DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB: u64 = 128;
pub const MAX_STREAMING_PCM_WINDOW_LIMIT_MIB: u64 = 4096;
pub const MAX_REMEMBERED_DEVICE_VOLUMES: usize = 30;
pub const MAX_DEVICE_ID_BYTES: usize = 1024;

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionMode {
    #[default]
    Off,
    Crossfade,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineSettings {
    pub target_samplerate: Option<u32>,
    pub resample_quality: ResampleQuality,
    pub phase_response: PhaseResponse,
    pub preemptive_resample: bool,
    pub streaming_pcm_window_limit_mib: u64,
    pub use_next_prefetch: bool,
    pub eq_type: EqType,
    pub eq_enabled: bool,
    pub eq_preamp_db: f64,
    pub volume: f32,
    pub device_id: Option<usize>,
    pub remember_device_volume: bool,
    pub pause_on_device_switch: bool,
    pub device_volumes: BTreeMap<String, f32>,
    pub exclusive_mode: bool,
    pub fade_enabled: bool,
    pub fade_duration_ms: u32,
    pub transition_mode: TransitionMode,
    pub crossfade_duration_ms: u32,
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
            eq_enabled: false,
            eq_preamp_db: 0.0,
            volume: 0.7,
            device_id: None,
            remember_device_volume: false,
            pause_on_device_switch: false,
            device_volumes: BTreeMap::new(),
            exclusive_mode: false,
            fade_enabled: false,
            fade_duration_ms: DEFAULT_FADE_DURATION_MS,
            transition_mode: TransitionMode::Off,
            crossfade_duration_ms: DEFAULT_CROSSFADE_DURATION_MS,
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
        self.device_volumes.retain(|key, volume| {
            !key.is_empty() && key.len() <= MAX_DEVICE_ID_BYTES && volume.is_finite()
        });
        for volume in self.device_volumes.values_mut() {
            *volume = volume.clamp(0.0, 1.0);
        }
        while self.device_volumes.len() > MAX_REMEMBERED_DEVICE_VOLUMES {
            let Some(key) = self.device_volumes.keys().next_back().cloned() else {
                break;
            };
            self.device_volumes.remove(&key);
        }
        self.eq_preamp_db = if self.eq_preamp_db.is_finite() {
            clamp(self.eq_preamp_db, EQ_PREAMP_DB)
        } else {
            0.0
        };
        self.output_bits = self.output_bits.clamp(8, 32);
        self.fade_duration_ms = self
            .fade_duration_ms
            .clamp(MIN_FADE_DURATION_MS, MAX_FADE_DURATION_MS);
        self.crossfade_duration_ms = self
            .crossfade_duration_ms
            .clamp(MIN_CROSSFADE_DURATION_MS, MAX_CROSSFADE_DURATION_MS);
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
                eq_bands
                    .into_iter()
                    .filter(|(key, _)| EQ_BAND_KEYS.contains(&key.as_str()))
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
        self.apply_validated_update(update);
        *self = self.clone().normalized();
        Ok(())
    }
}

// A setting's patch name, model location and application boundary are declared once.
// Validation stays in rules; the player owns the exhaustive actuator match.
#[derive(Clone, Copy)]
pub(crate) enum SettingBoundary {
    Live,
    Eq,
    NextTrack,
    Output,
}

macro_rules! setting_fields {
    ($( $(#[$attr:meta])* $variant:ident => $field:ident: $ty:ty => $($path:ident).+, $convert:expr, $boundary:ident; )*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub(crate) enum SettingField { $($variant,)* }

        impl SettingField {
            pub(crate) const ALL: [Self; [$(stringify!($variant)),*].len()] = [$(Self::$variant,)*];
            pub(crate) fn as_str(self) -> &'static str {
                match self { $(Self::$variant => stringify!($field),)* }
            }
            pub(crate) fn boundary(self) -> SettingBoundary {
                match self { $(Self::$variant => SettingBoundary::$boundary,)* }
            }
            pub(crate) fn is_eq(self) -> bool { matches!(self.boundary(), SettingBoundary::Eq) }
            pub(crate) fn copy_value(self, source: &EngineSettings, target: &mut EngineSettings) {
                match self { $(Self::$variant => target.$($path).+ = source.$($path).+.clone(),)* }
            }
        }

        #[derive(Debug, Clone, Serialize, Deserialize, Default)]
        pub struct EngineSettingsUpdate { $( $(#[$attr])* pub $field: Option<$ty>,)* }

        impl EngineSettingsUpdate {
            pub(crate) fn changed_fields(&self) -> Vec<SettingField> {
                let mut fields = Vec::new();
                $(if self.$field.is_some() { fields.push(SettingField::$variant); })*
                fields
            }
            pub fn is_empty(&self) -> bool { self.changed_fields().is_empty() }
        }

        impl EngineSettings {
            fn apply_validated_update(&mut self, patch: EngineSettingsUpdate) {
                $(if let Some(value) = patch.$field { self.$($path).+ = ($convert)(value); })*
            }
        }
    }
}

setting_fields! {
    Volume => volume: f32 => volume, std::convert::identity, Live;
    #[serde(default, deserialize_with = "deserialize_present_optional")]
    DeviceId => device_id: Option<usize> => device_id, std::convert::identity, Output;
    RememberDeviceVolume => remember_device_volume: bool => remember_device_volume, std::convert::identity, Live;
    PauseOnDeviceSwitch => pause_on_device_switch: bool => pause_on_device_switch, std::convert::identity, Live;
    DeviceVolumes => device_volumes: BTreeMap<String, f32> => device_volumes, std::convert::identity, Live;
    ExclusiveMode => exclusive_mode: bool => exclusive_mode, std::convert::identity, Output;
    FadeEnabled => fade_enabled: bool => fade_enabled, std::convert::identity, Live;
    FadeDurationMs => fade_duration_ms: u32 => fade_duration_ms, std::convert::identity, Live;
    TransitionMode => transition_mode: TransitionMode => transition_mode, std::convert::identity, Live;
    CrossfadeDurationMs => crossfade_duration_ms: u32 => crossfade_duration_ms, std::convert::identity, Live;
    EqType => eq_type: String => eq_type, |v: String| EqType::parse(&v).expect("validated setting"), Eq;
    EqBands => eq_bands: HashMap<String, f64> => eq_bands, Some, Eq;
    EqEnabled => eq_enabled: bool => eq_enabled, std::convert::identity, Eq;
    EqPreampDb => eq_preamp_db: f64 => eq_preamp_db, std::convert::identity, Eq;
    FirTaps => fir_taps: usize => fir_taps, Some, Eq;
    DitherEnabled => dither_enabled: bool => dither.enabled, std::convert::identity, Live;
    OutputBits => output_bits: u32 => output_bits, std::convert::identity, Live;
    NoiseShaperCurve => noise_shaper_curve: String => dither.noise_shaper_curve, |v: String| parse_noise_shaper_curve(&v).expect("validated setting"), Live;
    LoudnessEnabled => loudness_enabled: bool => loudness.enabled, std::convert::identity, Live;
    LoudnessMode => loudness_mode: String => loudness.mode, |v: String| parse_normalization_mode(&v).expect("validated setting"), Live;
    TargetLufs => target_lufs: f64 => loudness.target_lufs, std::convert::identity, Live;
    PreampDb => preamp_db: f64 => dynamic_loudness.pre_gain_db, std::convert::identity, Live;
    SaturationEnabled => saturation_enabled: bool => saturation.enabled, std::convert::identity, Live;
    SaturationDrive => saturation_drive: f64 => saturation.drive, std::convert::identity, Live;
    SaturationMix => saturation_mix: f64 => saturation.mix, std::convert::identity, Live;
    CrossfeedEnabled => crossfeed_enabled: bool => crossfeed.enabled, std::convert::identity, Live;
    CrossfeedMix => crossfeed_mix: f64 => crossfeed.mix, std::convert::identity, Live;
    DynamicLoudnessEnabled => dynamic_loudness_enabled: bool => dynamic_loudness.enabled, std::convert::identity, Live;
    DynamicLoudnessStrength => dynamic_loudness_strength: f64 => dynamic_loudness.strength, std::convert::identity, Live;
    #[serde(default, deserialize_with = "deserialize_present_optional")]
    TargetSamplerate => target_samplerate: Option<u32> => target_samplerate, std::convert::identity, NextTrack;
    ResampleQuality => resample_quality: String => resample_quality, |v: String| parse_resample_quality(&v).expect("validated setting"), NextTrack;
    PreemptiveResample => preemptive_resample: bool => preemptive_resample, std::convert::identity, NextTrack;
    StreamingPcmWindowLimitMib => streaming_pcm_window_limit_mib: u64 => streaming_pcm_window_limit_mib, std::convert::identity, NextTrack;
    UseNextPrefetch => use_next_prefetch: bool => use_next_prefetch, std::convert::identity, NextTrack;
}

fn deserialize_present_optional<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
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
            settings.crossfade_duration_ms,
            DEFAULT_CROSSFADE_DURATION_MS
        );
        assert_eq!(
            settings.streaming_pcm_window_limit_mib,
            DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB
        );
        assert_eq!(settings.fir_taps, Some(1023));
        assert_eq!(settings.resample_quality, ResampleQuality::High);
    }

    #[test]
    fn fade_duration_patch_is_bounded_and_load_normalization_is_safe() {
        let mut settings = EngineSettings::default();
        settings
            .apply_update(EngineSettingsUpdate {
                fade_enabled: Some(true),
                fade_duration_ms: Some(MIN_FADE_DURATION_MS),
                ..Default::default()
            })
            .unwrap();
        assert!(settings.fade_enabled);
        assert_eq!(settings.fade_duration_ms, MIN_FADE_DURATION_MS);

        assert!(
            settings
                .apply_update(EngineSettingsUpdate {
                    fade_duration_ms: Some(MAX_FADE_DURATION_MS + 1),
                    ..Default::default()
                })
                .is_err()
        );
        assert_eq!(settings.fade_duration_ms, MIN_FADE_DURATION_MS);

        let normalized = EngineSettings {
            fade_duration_ms: 0,
            ..EngineSettings::default()
        }
        .normalized();
        assert_eq!(normalized.fade_duration_ms, MIN_FADE_DURATION_MS);
    }

    #[test]
    fn crossfade_duration_patch_is_bounded_and_load_normalization_is_safe() {
        let mut settings = EngineSettings::default();
        settings
            .apply_update(EngineSettingsUpdate {
                crossfade_duration_ms: Some(MIN_CROSSFADE_DURATION_MS),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(settings.crossfade_duration_ms, MIN_CROSSFADE_DURATION_MS);

        assert!(
            settings
                .apply_update(EngineSettingsUpdate {
                    crossfade_duration_ms: Some(MAX_CROSSFADE_DURATION_MS + 1),
                    ..Default::default()
                })
                .is_err()
        );
        assert_eq!(settings.crossfade_duration_ms, MIN_CROSSFADE_DURATION_MS);

        let normalized = EngineSettings {
            crossfade_duration_ms: u32::MAX,
            ..EngineSettings::default()
        }
        .normalized();
        assert_eq!(normalized.crossfade_duration_ms, MAX_CROSSFADE_DURATION_MS);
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
        assert!(
            settings
                .apply_update(EngineSettingsUpdate {
                    volume: Some(0.25),
                    noise_shaper_curve: Some("unknown".into()),
                    ..Default::default()
                })
                .is_err()
        );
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
    fn device_volume_memory_rejects_invalid_keys_and_levels() {
        let mut settings = EngineSettings::default();
        assert!(
            settings
                .apply_update(EngineSettingsUpdate {
                    device_volumes: Some(BTreeMap::from([("".into(), 0.5)])),
                    ..Default::default()
                })
                .is_err()
        );
        assert!(
            settings
                .apply_update(EngineSettingsUpdate {
                    device_volumes: Some(BTreeMap::from([("endpoint".into(), 1.1)])),
                    ..Default::default()
                })
                .is_err()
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
    fn engine_settings_require_current_persisted_fields() {
        for field in [
            "streaming_pcm_window_limit_mib",
            "use_next_prefetch",
            "eq_enabled",
            "eq_preamp_db",
            "fade_enabled",
            "fade_duration_ms",
            "transition_mode",
            "crossfade_duration_ms",
            "remember_device_volume",
            "pause_on_device_switch",
            "device_volumes",
        ] {
            let mut document = serde_json::to_value(EngineSettings::default()).unwrap();
            document.as_object_mut().unwrap().remove(field);
            assert!(
                serde_json::from_value::<EngineSettings>(document).is_err(),
                "{field}"
            );
        }
    }

    #[test]
    fn eq_updates_reject_noncanonical_band_names_without_changing_settings() {
        let mut settings = EngineSettings::default();
        let before = serde_json::to_value(&settings).unwrap();
        for name in ["1k", "2k", "4k", "8k", "16k"] {
            assert!(
                settings
                    .apply_update(EngineSettingsUpdate {
                        eq_bands: Some(HashMap::from([(name.into(), 2.0)])),
                        ..Default::default()
                    })
                    .is_err()
            );
            assert_eq!(serde_json::to_value(&settings).unwrap(), before);
        }
        settings
            .apply_update(EngineSettingsUpdate {
                eq_bands: Some(HashMap::from([("1000".into(), 2.0)])),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(settings.eq_bands.unwrap()["1000"], 2.0);
    }
}
