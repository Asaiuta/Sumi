use crate::config::{
    noise_shaper_curve_to_string, normalization_mode_to_string, resample_quality_to_string,
    EngineSettings,
};
use serde::Serialize;
use std::collections::HashMap;

/// Read-only projection used by settings snapshots and adapters.
/// EngineSettings remains the complete model stored on disk.
#[derive(Debug, Clone, Serialize)]
pub struct AudioSettingsValues {
    pub volume: f32,
    pub device_id: Option<usize>,
    pub exclusive_mode: bool,
    pub eq_type: String,
    pub eq_enabled: bool,
    pub eq_preamp_db: f64,
    pub eq_bands: Option<HashMap<String, f64>>,
    pub fir_taps: Option<usize>,
    pub dither_enabled: bool,
    pub output_bits: u32,
    pub noise_shaper_curve: String,
    pub loudness_enabled: bool,
    pub loudness_mode: String,
    pub target_lufs: f64,
    pub preamp_db: f64,
    pub saturation_enabled: bool,
    pub saturation_drive: f64,
    pub saturation_mix: f64,
    pub crossfeed_enabled: bool,
    pub crossfeed_mix: f64,
    pub dynamic_loudness_enabled: bool,
    pub dynamic_loudness_strength: f64,
    pub target_samplerate: Option<u32>,
    pub resample_quality: String,
    pub preemptive_resample: bool,
    pub streaming_pcm_window_limit_mib: u64,
    pub use_next_prefetch: bool,
}

impl From<EngineSettings> for AudioSettingsValues {
    fn from(settings: EngineSettings) -> Self {
        Self {
            volume: settings.volume,
            device_id: settings.device_id,
            exclusive_mode: settings.exclusive_mode,
            eq_type: settings.eq_type.as_str().to_owned(),
            eq_enabled: settings.eq_enabled,
            eq_preamp_db: settings.eq_preamp_db,
            eq_bands: settings.eq_bands,
            fir_taps: settings.fir_taps,
            dither_enabled: settings.dither.enabled,
            output_bits: settings.output_bits,
            noise_shaper_curve: noise_shaper_curve_to_string(settings.dither.noise_shaper_curve),
            loudness_enabled: settings.loudness.enabled,
            loudness_mode: normalization_mode_to_string(settings.loudness.mode),
            target_lufs: settings.loudness.target_lufs,
            preamp_db: settings.dynamic_loudness.pre_gain_db,
            saturation_enabled: settings.saturation.enabled,
            saturation_drive: settings.saturation.drive,
            saturation_mix: settings.saturation.mix,
            crossfeed_enabled: settings.crossfeed.enabled,
            crossfeed_mix: settings.crossfeed.mix,
            dynamic_loudness_enabled: settings.dynamic_loudness.enabled,
            dynamic_loudness_strength: settings.dynamic_loudness.strength,
            target_samplerate: settings.target_samplerate,
            resample_quality: resample_quality_to_string(settings.resample_quality),
            preemptive_resample: settings.preemptive_resample,
            streaming_pcm_window_limit_mib: settings.streaming_pcm_window_limit_mib,
            use_next_prefetch: settings.use_next_prefetch,
        }
    }
}
