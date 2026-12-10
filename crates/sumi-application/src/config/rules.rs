//! Shared setting bounds. Loading normalizes; submitted patches reject invalid values.
use super::*;
use std::ops::RangeInclusive;

pub(super) const TARGET_LUFS: RangeInclusive<f64> = -30.0..=-6.0;
pub(super) const PREAMP_DB: RangeInclusive<f64> = -6.0..=0.0;
pub(crate) const EQ_PREAMP_DB: RangeInclusive<f64> = -12.0..=12.0;
pub(crate) const EQ_GAIN_DB: RangeInclusive<f64> = -15.0..=15.0;
pub(super) const SATURATION_DRIVE: RangeInclusive<f64> = 0.0..=2.0;
pub(super) const UNIT_INTERVAL: RangeInclusive<f64> = 0.0..=1.0;

pub(super) fn clamp(value: f64, range: RangeInclusive<f64>) -> f64 {
    value.clamp(*range.start(), *range.end())
}

pub(crate) fn validate_update(update: &EngineSettingsUpdate) -> Result<(), String> {
    if let Some(volume) = update.volume
        && (!volume.is_finite() || !(0.0..=1.0).contains(&volume))
    {
        return Err("Volume must be between 0.0 and 1.0".to_string());
    }
    if let Some(device_volumes) = update.device_volumes.as_ref() {
        if device_volumes.len() > crate::config::MAX_REMEMBERED_DEVICE_VOLUMES {
            return Err(format!(
                "At most {} device volumes may be remembered",
                crate::config::MAX_REMEMBERED_DEVICE_VOLUMES
            ));
        }
        if device_volumes
            .keys()
            .any(|key| key.is_empty() || key.len() > crate::config::MAX_DEVICE_ID_BYTES)
        {
            return Err(format!(
                "Device IDs must contain between 1 and {} bytes",
                crate::config::MAX_DEVICE_ID_BYTES
            ));
        }
        validate_numeric_values(
            "Device volume",
            device_volumes.values().map(|volume| f64::from(*volume)),
            UNIT_INTERVAL,
        )?;
    }
    if let Some(eq_type) = update.eq_type.as_deref()
        && EqType::parse(eq_type).is_none()
    {
        return Err("EQ type must be IIR or FIR".to_string());
    }
    if let Some(eq_bands) = update.eq_bands.as_ref() {
        let unknown_bands: Vec<_> = eq_bands
            .keys()
            .map(String::as_str)
            .filter(|name| !EQ_BAND_KEYS.contains(name))
            .collect();
        if !unknown_bands.is_empty() {
            return Err(format!("Unknown EQ bands: {}", unknown_bands.join(", ")));
        }
        validate_numeric_values("EQ band gain", eq_bands.values().copied(), EQ_GAIN_DB)?;
    }
    if let Some(Some(sample_rate)) = update.target_samplerate
        && !(8_000..=384_000).contains(&sample_rate)
    {
        return Err("Target sample rate must be between 8000 and 384000 Hz".to_string());
    }
    if let Some(bits) = update.output_bits
        && !matches!(bits, 16 | 24 | 32)
    {
        return Err("Output bit depth must be 16, 24, or 32".to_string());
    }
    if let Some(duration) = update.crossfade_duration_ms
        && !(crate::config::MIN_CROSSFADE_DURATION_MS..=crate::config::MAX_CROSSFADE_DURATION_MS)
            .contains(&duration)
    {
        return Err(format!(
            "Crossfade duration must be between {} and {} ms",
            crate::config::MIN_CROSSFADE_DURATION_MS,
            crate::config::MAX_CROSSFADE_DURATION_MS
        ));
    }
    if update
        .fade_duration_ms
        .is_some_and(|value| !(MIN_FADE_DURATION_MS..=MAX_FADE_DURATION_MS).contains(&value))
    {
        return Err(format!(
            "Fade duration must be between {} and {} ms",
            MIN_FADE_DURATION_MS, MAX_FADE_DURATION_MS
        ));
    }
    if update.fir_taps == Some(0) {
        return Err("FIR tap count must be positive".to_string());
    }
    if let Some(quality) = update.resample_quality.as_deref()
        && parse_resample_quality(quality).is_none()
    {
        return Err(format!("Unknown resample quality: {quality}"));
    }
    if let Some(mode) = update.loudness_mode.as_deref()
        && parse_normalization_mode(mode).is_none()
    {
        return Err(format!("Unknown loudness mode: {mode}"));
    }
    if let Some(curve) = update.noise_shaper_curve.as_deref()
        && parse_noise_shaper_curve(curve).is_none()
    {
        return Err(format!("Unknown noise shaper curve: {curve}"));
    }
    validate_optional_number("Target LUFS", update.target_lufs, TARGET_LUFS)?;
    validate_optional_number("Preamp", update.preamp_db, PREAMP_DB)?;
    validate_optional_number("EQ preamp", update.eq_preamp_db, EQ_PREAMP_DB)?;
    validate_optional_number(
        "Saturation drive",
        update.saturation_drive,
        SATURATION_DRIVE,
    )?;
    validate_optional_number("Saturation mix", update.saturation_mix, UNIT_INTERVAL)?;
    validate_optional_number("Crossfeed mix", update.crossfeed_mix, UNIT_INTERVAL)?;
    validate_optional_number(
        "Dynamic loudness strength",
        update.dynamic_loudness_strength,
        UNIT_INTERVAL,
    )?;
    if update
        .streaming_pcm_window_limit_mib
        .is_some_and(|value| value > crate::config::MAX_STREAMING_PCM_WINDOW_LIMIT_MIB)
    {
        return Err(format!(
            "Streaming PCM window limit must be at most {} MiB",
            crate::config::MAX_STREAMING_PCM_WINDOW_LIMIT_MIB
        ));
    }
    Ok(())
}

fn validate_optional_number(
    label: &str,
    value: Option<f64>,
    range: RangeInclusive<f64>,
) -> Result<(), String> {
    if let Some(value) = value {
        validate_numeric_values(label, std::iter::once(value), range)?;
    }
    Ok(())
}

pub(crate) fn validate_numeric_values(
    label: &str,
    values: impl IntoIterator<Item = f64>,
    range: RangeInclusive<f64>,
) -> Result<(), String> {
    if values
        .into_iter()
        .any(|value| !value.is_finite() || !range.contains(&value))
    {
        return Err(format!(
            "{} must be between {} and {}",
            label,
            range.start(),
            range.end()
        ));
    }
    Ok(())
}
