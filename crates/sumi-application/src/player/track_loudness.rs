//! Track loudness target gain calculation for loaded playback buffers.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::state::{CachedLoudness, SharedState};
use super::streaming::rt_view::MeasuredLoudnessSnapshot;
use crate::processor::AtomicLoudnessState;

const AUDIO_HEADROOM: f64 = 0.99;
const LIVE_GAIN_LIMIT_DB: f64 = 20.0;

fn replay_gain_to_target_gain_db(rg_gain_db: f64, target_lufs: f64, reference_lufs: f64) -> f64 {
    rg_gain_db + (target_lufs - reference_lufs)
}

fn calc_safe_replay_gain_db(target_gain_db: f64, peak: Option<f64>, preamp_db: f64) -> f64 {
    let requested_total_gain = target_gain_db + preamp_db;
    if requested_total_gain <= 0.0 {
        return target_gain_db;
    }

    if let Some(peak_val) = peak
        && peak_val > 0.0
    {
        let max_linear = AUDIO_HEADROOM / peak_val;
        let max_total_gain_db = 20.0 * max_linear.log10();
        if requested_total_gain > max_total_gain_db {
            let limited_target_gain = max_total_gain_db - preamp_db;
            log::info!(
                "Peak protection: peak={:.4}, requested total={:.2} dB, limited target to {:.2} dB",
                peak_val,
                requested_total_gain,
                limited_target_gain
            );
            return limited_target_gain;
        }
    }

    target_gain_db
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ReplayGainMetadata {
    rg_track_gain: Option<f64>,
    rg_track_peak: Option<f64>,
    rg_album_gain: Option<f64>,
    rg_album_peak: Option<f64>,
}

impl From<&crate::decoder::TrackMetadata> for ReplayGainMetadata {
    fn from(metadata: &crate::decoder::TrackMetadata) -> Self {
        Self {
            rg_track_gain: metadata.rg_track_gain,
            rg_track_peak: metadata.rg_track_peak,
            rg_album_gain: metadata.rg_album_gain,
            rg_album_peak: metadata.rg_album_peak,
        }
    }
}

pub(super) struct LoadedTrackLoudness<'a> {
    pub metadata: ReplayGainMetadata,
    pub cached_loudness: Option<&'a CachedLoudness>,
    pub live_loudness: Option<MeasuredLoudnessSnapshot>,
    pub sample_rate: u32,
    pub target_lufs: f64,
    pub replaygain_reference_lufs: f64,
}

fn live_loudness_gain_db(
    live_loudness: Option<MeasuredLoudnessSnapshot>,
    mode: crate::config::NormalizationMode,
    target_lufs: f64,
) -> Option<(f64, f64)> {
    let lufs = live_loudness?.effective_lufs(mode)?;
    let gain = (target_lufs - lufs).clamp(-LIVE_GAIN_LIMIT_DB, LIVE_GAIN_LIMIT_DB);
    gain.is_finite().then_some((gain, lufs))
}

pub(super) fn apply_loaded_track_loudness(
    shared_state: &Arc<SharedState>,
    loudness_state: &Arc<AtomicLoudnessState>,
    input: LoadedTrackLoudness<'_>,
) {
    let LoadedTrackLoudness {
        metadata,
        cached_loudness,
        live_loudness,
        sample_rate,
        target_lufs,
        replaygain_reference_lufs,
    } = input;

    shared_state.mark_loudness_started();
    loudness_state.set_smoothing(200.0, sample_rate);

    let mode = loudness_state.get_mode();
    let preamp = loudness_state.preamp_gain_db();
    match mode {
        crate::config::NormalizationMode::Track => {}
        crate::config::NormalizationMode::Streaming => {
            if let Some((gain, measured_lufs)) =
                live_loudness_gain_db(live_loudness, mode, target_lufs)
            {
                loudness_state.set_target_gain(gain);
                log::debug!(
                    "Live streaming loudness target gain {:.2} dB, preamp {:.2} dB (measured: {:.2} LUFS, target: {:.2} LUFS)",
                    gain,
                    preamp,
                    measured_lufs,
                    target_lufs
                );
                shared_state.mark_loudness_finished();
                return;
            }
        }
        crate::config::NormalizationMode::Album => {
            shared_state.mark_loudness_finished();
            return;
        }
        crate::config::NormalizationMode::ReplayGainTrack => {
            if let Some(rg_gain) = metadata.rg_track_gain {
                let peak = metadata.rg_track_peak;
                let target_gain =
                    replay_gain_to_target_gain_db(rg_gain, target_lufs, replaygain_reference_lufs);
                let effective_gain = calc_safe_replay_gain_db(target_gain, peak, preamp);
                loudness_state.set_target_gain(effective_gain);
                log::info!(
                    "ReplayGain Track tag: {:.2} dB, target gain {:.2} dB, preamp {:.2} dB, effective total {:.2} dB (peak: {:?})",
                    rg_gain,
                    effective_gain,
                    preamp,
                    effective_gain + preamp,
                    peak
                );
                shared_state.mark_loudness_finished();
                return;
            }

            log::debug!("No ReplayGain track gain found; falling back to measured loudness");
        }
        crate::config::NormalizationMode::ReplayGainAlbum => {
            let rg_gain = metadata.rg_album_gain.or(metadata.rg_track_gain);
            let peak = metadata.rg_album_peak.or(metadata.rg_track_peak);
            if let Some(gain) = rg_gain {
                let target_gain =
                    replay_gain_to_target_gain_db(gain, target_lufs, replaygain_reference_lufs);
                let effective_gain = calc_safe_replay_gain_db(target_gain, peak, preamp);
                loudness_state.set_target_gain(effective_gain);
                log::info!(
                    "ReplayGain Album tag: {:.2} dB, target gain {:.2} dB, preamp {:.2} dB, effective total {:.2} dB (peak: {:?})",
                    gain,
                    effective_gain,
                    preamp,
                    effective_gain + preamp,
                    peak
                );
                shared_state.mark_loudness_finished();
                return;
            }

            log::debug!("No ReplayGain gain found; falling back to measured loudness");
        }
    }

    if let Some(gain) = cached_loudness.and_then(|cached| cached.gain_for_target(target_lufs)) {
        loudness_state.set_target_gain(gain);
        log::info!(
            "Cached loudness target gain {:.2} dB, preamp {:.2} dB (integrated: {:.2} LUFS, target: {:.2} LUFS)",
            gain,
            preamp,
            cached_loudness
                .map(|cached| cached.integrated_lufs)
                .unwrap_or(-70.0),
            target_lufs
        );
        shared_state.mark_loudness_finished();
        return;
    }

    if mode == crate::config::NormalizationMode::Track
        && let Some(rg_gain) = metadata.rg_track_gain
    {
        let peak = metadata.rg_track_peak;
        let target_gain =
            replay_gain_to_target_gain_db(rg_gain, target_lufs, replaygain_reference_lufs);
        let effective_gain = calc_safe_replay_gain_db(target_gain, peak, preamp);
        loudness_state.set_target_gain(effective_gain);
        log::info!(
            "Track mode ReplayGain fallback: {:.2} dB, target gain {:.2} dB, preamp {:.2} dB (peak: {:?})",
            rg_gain,
            effective_gain,
            preamp,
            peak
        );
        shared_state.mark_loudness_finished();
        return;
    }

    if let Some((gain, measured_lufs)) = live_loudness_gain_db(live_loudness, mode, target_lufs) {
        loudness_state.set_target_gain(gain);
        log::debug!(
            "Live EBU R128 loudness target gain {:.2} dB, preamp {:.2} dB (measured: {:.2} LUFS, target: {:.2} LUFS)",
            gain,
            preamp,
            measured_lufs,
            target_lufs
        );
        shared_state.mark_loudness_finished();
        return;
    }

    loudness_state.set_target_gain(0.0);
    shared_state.mark_loudness_finished();
}

pub(super) fn pending_loudness_inputs(
    shared_state: &SharedState,
    fallback: Option<&crate::decoder::TrackMetadata>,
) -> (ReplayGainMetadata, Option<CachedLoudness>) {
    let pending = shared_state
        .pending_metadata
        .read()
        .as_ref()
        .or(fallback)
        .map(ReplayGainMetadata::from);
    let metadata = pending
        .unwrap_or_else(|| ReplayGainMetadata::from(&shared_state.track_identity().metadata));
    (
        metadata,
        shared_state.pending_cached_loudness.read().clone(),
    )
}

pub(super) fn current_track_loudness_inputs(
    shared_state: &SharedState,
    fallback_metadata: Option<&crate::decoder::TrackMetadata>,
) -> (ReplayGainMetadata, Option<CachedLoudness>) {
    if shared_state.gapless_swap_pending() {
        pending_loudness_inputs(shared_state, fallback_metadata)
    } else {
        let identity = shared_state.track_identity();
        (
            ReplayGainMetadata::from(&identity.metadata),
            identity.cached_loudness.clone(),
        )
    }
}

pub(super) fn refresh_loaded_loudness(
    shared_state: &Arc<SharedState>,
    loudness_state: &Arc<AtomicLoudnessState>,
    target_lufs: f64,
    replaygain_reference_lufs: f64,
) {
    let sample_rate = shared_state.sample_rate.load(Ordering::Relaxed).max(1) as u32;
    let (metadata, cached_loudness) = current_track_loudness_inputs(shared_state, None);
    let live_loudness = shared_state
        .streaming
        .windowed_session_rt
        .load()
        .as_ref()
        .and_then(|rt| rt.measured_loudness());
    apply_loaded_track_loudness(
        shared_state,
        loudness_state,
        crate::player::track_loudness::LoadedTrackLoudness {
            metadata,
            cached_loudness: cached_loudness.as_ref(),
            live_loudness,
            sample_rate,
            target_lufs,
            replaygain_reference_lufs,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::NormalizationMode;
    use crate::decoder::TrackMetadata;
    use crate::processor::AtomicLoudnessState;

    fn test_shared_state() -> Arc<SharedState> {
        Arc::new(SharedState::new())
    }

    #[test]
    fn replay_gain_inputs_only_copy_scalar_tags() {
        let metadata = TrackMetadata {
            cover_art: Some(vec![0; 4 * 1024 * 1024]),
            lyrics: Some("lyrics".into()),
            rg_track_gain: Some(1.),
            rg_track_peak: Some(2.),
            rg_album_gain: Some(3.),
            rg_album_peak: Some(4.),
            ..Default::default()
        };
        let tags = ReplayGainMetadata::from(&metadata);
        assert_eq!(
            [
                tags.rg_track_gain,
                tags.rg_track_peak,
                tags.rg_album_gain,
                tags.rg_album_peak
            ],
            [Some(1.), Some(2.), Some(3.), Some(4.)]
        );
        assert!(!std::mem::needs_drop::<ReplayGainMetadata>());
        let state = test_shared_state();
        assert_eq!(pending_loudness_inputs(&state, Some(&metadata)).0, tags);
        *state.pending_metadata.write() = Some(metadata);
        assert_eq!(
            pending_loudness_inputs(&state, Some(&TrackMetadata::default())).0,
            tags
        );
    }

    #[test]
    fn replay_gain_is_converted_to_configured_target_lufs() {
        assert_eq!(replay_gain_to_target_gain_db(-2.0, -14.0, -18.0), 2.0);
        assert_eq!(replay_gain_to_target_gain_db(1.5, -16.0, -18.0), 3.5);
    }

    #[test]
    fn replay_gain_peak_protection_accounts_for_preamp_without_double_counting_it() {
        let preamp_db = 3.0;
        let limited_target = calc_safe_replay_gain_db(6.0, Some(1.0), preamp_db);
        let max_total_gain = 20.0 * AUDIO_HEADROOM.log10();

        assert!(limited_target < 0.0);
        assert!((limited_target + preamp_db - max_total_gain).abs() < 1.0e-9);
    }

    #[test]
    fn replay_gain_track_mode_stores_target_gain_without_preamp() {
        let loudness_state = Arc::new(AtomicLoudnessState::default());
        loudness_state.set_normalization_mode(NormalizationMode::ReplayGainTrack);
        loudness_state.set_preamp_gain(-2.0);

        let metadata = TrackMetadata {
            rg_track_gain: Some(0.0),
            rg_track_peak: None,
            ..Default::default()
        };

        let shared_state = test_shared_state();

        apply_loaded_track_loudness(
            &shared_state,
            &loudness_state,
            crate::player::track_loudness::LoadedTrackLoudness {
                metadata: (&metadata).into(),
                cached_loudness: None,
                live_loudness: None,
                sample_rate: 44_100,
                target_lufs: -14.0,
                replaygain_reference_lufs: -18.0,
            },
        );

        let target_gain = loudness_state.target_gain_db();
        assert!((target_gain - 4.0).abs() < 1.0e-9);
    }

    #[test]
    fn cached_loudness_sets_track_target_gain_without_full_analysis() {
        let loudness_state = Arc::new(AtomicLoudnessState::default());
        loudness_state.set_normalization_mode(NormalizationMode::Track);
        let metadata = TrackMetadata::default();
        let cached = CachedLoudness {
            integrated_lufs: -20.0,
            true_peak_dbtp: -1.0,
            loudness_range: None,
        };
        let shared_state = test_shared_state();

        apply_loaded_track_loudness(
            &shared_state,
            &loudness_state,
            crate::player::track_loudness::LoadedTrackLoudness {
                metadata: (&metadata).into(),
                cached_loudness: Some(&cached),
                live_loudness: None,
                sample_rate: 44_100,
                target_lufs: -14.0,
                replaygain_reference_lufs: -18.0,
            },
        );

        let target_gain = loudness_state.target_gain_db();
        assert!((target_gain - 6.0).abs() < 1.0e-9);
    }

    #[test]
    fn replay_gain_tag_takes_priority_over_cached_loudness() {
        let loudness_state = Arc::new(AtomicLoudnessState::default());
        loudness_state.set_normalization_mode(NormalizationMode::ReplayGainTrack);
        let metadata = TrackMetadata {
            rg_track_gain: Some(0.0),
            rg_track_peak: None,
            ..Default::default()
        };
        let cached = CachedLoudness {
            integrated_lufs: -30.0,
            true_peak_dbtp: -1.0,
            loudness_range: None,
        };
        let shared_state = test_shared_state();

        apply_loaded_track_loudness(
            &shared_state,
            &loudness_state,
            crate::player::track_loudness::LoadedTrackLoudness {
                metadata: (&metadata).into(),
                cached_loudness: Some(&cached),
                live_loudness: None,
                sample_rate: 44_100,
                target_lufs: -14.0,
                replaygain_reference_lufs: -18.0,
            },
        );

        let target_gain = loudness_state.target_gain_db();
        assert!((target_gain - 4.0).abs() < 1.0e-9);
    }

    #[test]
    fn replay_gain_missing_tag_falls_back_to_cached_loudness() {
        let loudness_state = Arc::new(AtomicLoudnessState::default());
        loudness_state.set_normalization_mode(NormalizationMode::ReplayGainTrack);
        let metadata = TrackMetadata::default();
        let cached = CachedLoudness {
            integrated_lufs: -21.0,
            true_peak_dbtp: -1.0,
            loudness_range: None,
        };
        let shared_state = test_shared_state();

        apply_loaded_track_loudness(
            &shared_state,
            &loudness_state,
            crate::player::track_loudness::LoadedTrackLoudness {
                metadata: (&metadata).into(),
                cached_loudness: Some(&cached),
                live_loudness: None,
                sample_rate: 44_100,
                target_lufs: -14.0,
                replaygain_reference_lufs: -18.0,
            },
        );

        let target_gain = loudness_state.target_gain_db();
        assert!((target_gain - 7.0).abs() < 1.0e-9);
    }

    #[test]
    fn track_mode_uses_live_ebu_r128_when_cache_and_replaygain_absent() {
        let loudness_state = Arc::new(AtomicLoudnessState::default());
        loudness_state.set_normalization_mode(NormalizationMode::Track);
        let metadata = TrackMetadata::default();
        let shared_state = test_shared_state();
        let live = MeasuredLoudnessSnapshot {
            revision: 2,
            integrated_lufs: Some(-9.5),
            short_term_lufs: Some(-8.0),
            true_peak_dbtp: -0.5,
            finalized: false,
        };

        apply_loaded_track_loudness(
            &shared_state,
            &loudness_state,
            LoadedTrackLoudness {
                metadata: (&metadata).into(),
                cached_loudness: None,
                live_loudness: Some(live),
                sample_rate: 48_000,
                target_lufs: -14.0,
                replaygain_reference_lufs: -18.0,
            },
        );
        assert!((loudness_state.target_gain_db() - (-4.5)).abs() < 1.0e-9);

        // Extreme quietness is clamped to ±20 dB like audio-engine-core's normalizer.
        let very_quiet = MeasuredLoudnessSnapshot {
            revision: 4,
            integrated_lufs: Some(-55.0),
            short_term_lufs: None,
            true_peak_dbtp: -40.0,
            finalized: true,
        };
        apply_loaded_track_loudness(
            &shared_state,
            &loudness_state,
            LoadedTrackLoudness {
                metadata: (&metadata).into(),
                cached_loudness: None,
                live_loudness: Some(very_quiet),
                sample_rate: 48_000,
                target_lufs: -14.0,
                replaygain_reference_lufs: -18.0,
            },
        );
        assert!((loudness_state.target_gain_db() - 20.0).abs() < 1.0e-9);

        // Cached loudness still takes priority over live measurement in Track mode.
        let cached = CachedLoudness {
            integrated_lufs: -20.0,
            true_peak_dbtp: -1.0,
            loudness_range: None,
        };
        apply_loaded_track_loudness(
            &shared_state,
            &loudness_state,
            LoadedTrackLoudness {
                metadata: (&metadata).into(),
                cached_loudness: Some(&cached),
                live_loudness: Some(live),
                sample_rate: 48_000,
                target_lufs: -14.0,
                replaygain_reference_lufs: -18.0,
            },
        );
        assert!((loudness_state.target_gain_db() - 6.0).abs() < 1.0e-9);
    }

    #[test]
    fn streaming_mode_tracks_live_short_term_loudness_even_with_cache() {
        let loudness_state = Arc::new(AtomicLoudnessState::default());
        loudness_state.set_normalization_mode(NormalizationMode::Streaming);
        let metadata = TrackMetadata::default();
        let cached = CachedLoudness {
            integrated_lufs: -20.0,
            true_peak_dbtp: -1.0,
            loudness_range: None,
        };
        let live = MeasuredLoudnessSnapshot {
            revision: 6,
            integrated_lufs: Some(-18.0),
            short_term_lufs: Some(-10.0),
            true_peak_dbtp: -0.5,
            finalized: false,
        };
        let shared_state = test_shared_state();

        apply_loaded_track_loudness(
            &shared_state,
            &loudness_state,
            LoadedTrackLoudness {
                metadata: (&metadata).into(),
                cached_loudness: Some(&cached),
                live_loudness: Some(live),
                sample_rate: 48_000,
                target_lufs: -14.0,
                replaygain_reference_lufs: -18.0,
            },
        );
        assert!((loudness_state.target_gain_db() - (-4.0)).abs() < 1.0e-9);

        // Without live measurement yet, streaming mode falls back to cached loudness.
        apply_loaded_track_loudness(
            &shared_state,
            &loudness_state,
            LoadedTrackLoudness {
                metadata: (&metadata).into(),
                cached_loudness: Some(&cached),
                live_loudness: None,
                sample_rate: 48_000,
                target_lufs: -14.0,
                replaygain_reference_lufs: -18.0,
            },
        );
        assert!((loudness_state.target_gain_db() - 6.0).abs() < 1.0e-9);
    }

    #[test]
    fn replay_gain_missing_tag_and_cache_falls_back_to_live_loudness() {
        let loudness_state = Arc::new(AtomicLoudnessState::default());
        loudness_state.set_normalization_mode(NormalizationMode::ReplayGainTrack);
        let metadata = TrackMetadata::default();
        let live = MeasuredLoudnessSnapshot {
            revision: 2,
            integrated_lufs: Some(-8.0),
            short_term_lufs: Some(-8.0),
            true_peak_dbtp: -0.2,
            finalized: true,
        };
        let shared_state = test_shared_state();

        apply_loaded_track_loudness(
            &shared_state,
            &loudness_state,
            LoadedTrackLoudness {
                metadata: (&metadata).into(),
                cached_loudness: None,
                live_loudness: Some(live),
                sample_rate: 44_100,
                target_lufs: -14.0,
                replaygain_reference_lufs: -18.0,
            },
        );
        assert!((loudness_state.target_gain_db() - (-6.0)).abs() < 1.0e-9);
    }
}
