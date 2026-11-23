//! Gapless playback support
//!
//! Provides seamless track transitions by preloading the next track
//! and swapping buffers at the sample boundary.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::buffer_budget::{
    decoded_buffer_estimate, ensure_decoded_samples_fit_budget, extend_decoded_buffer,
    published_decoded_samples, record_budget_rejection, reserve_decoded_buffer_bytes,
    reserve_decoded_buffer_capacity, DecodedBufferKind,
};
use super::callback::normalize_channels;
use super::loading::cached_loudness_from_db;
use super::state::{CachedLoudness, SharedState};
use super::{resample_stream, MediaSourceAccess};
use crate::config::EngineSettings;
use crate::config::NormalizationMode;
use crate::decoder::StreamingDecoder;
use crate::loudness_db::LoudnessDatabase;
use crate::processor::StreamingResampler;

/// Gapless playback methods
pub struct GaplessManager;

pub(super) struct PreloadRequest<'a> {
    pub path: &'a str,
    pub identity_path: &'a str,
    pub frame_range_ticks: Option<(u64, Option<u64>)>,
    pub source_access: MediaSourceAccess,
    pub pending_queue_entry_id: Option<i64>,
    pub loudness_enabled: bool,
    pub normalization_mode: NormalizationMode,
    pub loudness_db: Option<Arc<LoudnessDatabase>>,
}

impl GaplessManager {
    /// Preload the next track for gapless playback
    ///
    /// Driven by the playback monitor when the current track nears its end.
    /// Decodes the next track in a background thread and stores it in
    /// `pending_buffer` for seamless transition.
    pub(super) fn queue_next(
        workers: &super::workers::Workers,
        shared: &Arc<SharedState>,
        loudness_normalizer: &Arc<parking_lot::Mutex<crate::processor::LoudnessNormalizer>>,
        config: &EngineSettings,
        input: PreloadRequest<'_>,
    ) -> Result<(), String> {
        let PreloadRequest {
            path,
            identity_path,
            frame_range_ticks,
            source_access,
            pending_queue_entry_id,
            loudness_enabled,
            normalization_mode,
            loudness_db,
        } = input;
        // Ignore if pending buffer is already ready
        if shared.pending_ready.load(Ordering::Relaxed) {
            return Err("Gapless preload is already ready for another request".to_string());
        }

        let reservation = workers.reserve(super::workers::Kind::Preload)?;
        let cancel = reservation.cancellation();

        let path = path.to_string();
        let identity_path = identity_path.to_string();
        let load_generation = shared.load_generation.load(Ordering::Acquire);
        let generation = shared.begin_preload(identity_path.clone(), pending_queue_entry_id)?;
        let shared_clone = Arc::clone(shared);
        let loudness_normalizer_clone = Arc::clone(loudness_normalizer);
        let config_clone = config.clone();
        let mode_for_thread = normalization_mode;

        // Get target sample rate and channels from current playback state
        let target_sr = shared.sample_rate.load(Ordering::Relaxed) as u32;
        let target_channels = shared.channels.load(Ordering::Relaxed) as usize;
        let target_channels = target_channels.max(1);

        // Spawn background thread for decoding
        reservation.spawn(move || {
            log::info!("Gapless preload started: {}", path);

            // Check for cancellation before starting (Defect 31 fix)
            if cancel.load(Ordering::Acquire)
                || shared_clone.cancel_preload_signal.load(Ordering::Acquire)
                || shared_clone.preload_generation.load(Ordering::Acquire) != generation
            {
                log::info!("Gapless preload cancelled before decode: {}", path);
                return;
            }

            let cached_loudness =
                cached_loudness_from_db(loudness_db.as_deref(), &identity_path, &source_access);

            match decode_to_buffer_with_cancel(DecodeRequest {
                path: &path,
                frame_range_ticks,
                target_sample_rate: target_sr,
                target_channels,
                source_access: &source_access,
                config: &config_clone,
                shared: &shared_clone,
                cancel_signal: &cancel,
            }) {
                Ok((samples, reservation, sr, channels, metadata)) => {
                    // Check for cancellation after decode (Defect 31 fix)
                    if cancel.load(Ordering::Acquire)
                        || shared_clone.cancel_preload_signal.load(Ordering::Acquire)
                        || shared_clone.preload_generation.load(Ordering::Acquire) != generation
                    {
                        log::info!(
                            "Gapless preload cancelled after decode, discarding: {}",
                            path
                        );
                        return;
                    }

                    let total_frames = samples.len() / channels;

                    // Analyze loudness (before move) - FIX for Defect 22 and Bug-4:
                    // Use calculate_gain_with_mode() to respect ReplayGain mode.
                    // Store in pending_target_gain_db for application after buffer swap.
                    let cached_loudness_for_state = cached_loudness.clone();
                    let pending_gain_db = if loudness_enabled {
                        pending_loudness_gain_db(
                            &loudness_normalizer_clone,
                            mode_for_thread,
                            &metadata,
                            cached_loudness.as_ref(),
                            config_clone.loudness.target_lufs,
                            || {
                                super::track_loudness::analyze_ebu_r128_loudness(
                                    &samples,
                                    channels,
                                    sr,
                                    || {
                                        cancel.load(Ordering::Acquire)
                                            || shared_clone
                                                .cancel_preload_signal
                                                .load(Ordering::Acquire)
                                            || shared_clone
                                                .preload_generation
                                                .load(Ordering::Acquire)
                                                != generation
                                    },
                                )
                                .map(|loudness| config_clone.loudness.target_lufs - loudness)
                                .filter(|gain| gain.is_finite())
                                .unwrap_or(0.0)
                            },
                        )
                    } else {
                        0.0
                    };

                    let Some(_publication) = shared_clone.lock_preload_publication(generation)
                    else {
                        return;
                    };
                    if cancel.load(Ordering::Acquire) {
                        return;
                    }
                    shared_clone
                        .pending_target_gain_db
                        .store(pending_gain_db.to_bits(), Ordering::Relaxed);

                    // Store pending metadata
                    shared_clone
                        .pending_total_frames
                        .store(total_frames as u64, Ordering::Relaxed);
                    shared_clone
                        .pending_sample_rate
                        .store(sr as u64, Ordering::Relaxed);
                    shared_clone
                        .pending_channels
                        .store(channels as u64, Ordering::Relaxed);
                    *shared_clone.pending_metadata.write() = Some(metadata);
                    *shared_clone.pending_cached_loudness.write() = cached_loudness_for_state;

                    // Move samples into pending buffer (lock-free atomic swap)
                    shared_clone.pending_buffer.store(Some(Arc::new(samples)));
                    shared_clone
                        .pending_buffer_reservation
                        .store(Some(reservation));

                    // Signal ready (Release ordering ensures buffer is visible)
                    shared_clone.pending_ready.store(true, Ordering::Release);
                    log::info!(
                        "Gapless preload complete: {} frames @ {} Hz",
                        total_frames,
                        sr
                    );
                }
                Err(e) => {
                    let Some(_publication) = shared_clone.lock_preload_publication(generation)
                    else {
                        return;
                    };
                    // Don't restore needs_preload if we were cancelled
                    if !cancel.load(Ordering::Acquire)
                        && !shared_clone.cancel_preload_signal.load(Ordering::Acquire)
                        && shared_clone.preload_generation.load(Ordering::Acquire) == generation
                        && shared_clone.load_generation.load(Ordering::Acquire) == load_generation
                    {
                        if !shared_clone
                            .clear_pending_preload_if_matches(&path, pending_queue_entry_id)
                        {
                            return;
                        }
                        *shared_clone.pending_metadata.write() = None;
                        *shared_clone.pending_cached_loudness.write() = None;
                        log::error!("Gapless preload failed: {}", e);
                        shared_clone.report_preload_failure_locked(
                            load_generation,
                            generation,
                            pending_queue_entry_id,
                        );
                    } else {
                        log::info!("Gapless preload cancelled with error: {}", e);
                    }
                }
            }
        })?;

        Ok(())
    }

    /// Cancel a staged or in-flight preload. A swap the callback already
    /// performed is not undone: its pending identity stays for the post-swap
    /// publication, which alone clears `gapless_swap_pending`.
    pub fn cancel_preload(shared: &SharedState) {
        let _publication = shared.preload_publication.lock();
        if shared.withdraw_staged_preload() {
            Self::clear_pending(shared);
        }
    }

    /// Track replacement: also drops a swap that was never published.
    pub(super) fn discard_preload(shared: &SharedState) {
        let _publication = shared.preload_publication.lock();
        shared.finish_gapless_swap();
        shared.withdraw_staged_preload();
        Self::clear_pending(shared);
    }

    fn clear_pending(shared: &SharedState) {
        shared.preload_generation.fetch_add(1, Ordering::AcqRel);
        shared
            .preload_inflight_generation
            .store(0, Ordering::Release);
        // Signal the preload thread to stop (Defect 31 fix)
        shared.cancel_preload_signal.store(true, Ordering::Release);
        // Clear pending buffer (lock-free atomic swap)
        shared.pending_buffer.store(None);
        shared.pending_buffer_reservation.store(None);
        shared.pending_total_frames.store(0, Ordering::Relaxed);
        shared.pending_sample_rate.store(44100, Ordering::Relaxed);
        shared.pending_channels.store(2, Ordering::Relaxed);
        *shared.pending_file_path.write() = None;
        shared.set_pending_queue_entry_id(None);
        *shared.pending_metadata.write() = None;
        *shared.pending_cached_loudness.write() = None;
        shared.pending_ready.store(false, Ordering::Relaxed);
        shared.needs_preload.store(false, Ordering::Relaxed);
        shared.clear_preload_failure();
        shared
            .pending_target_gain_db
            .store(0.0_f64.to_bits(), Ordering::Relaxed);
        log::info!("Gapless preload cancelled");
    }
}

fn pending_loudness_gain_db(
    loudness_normalizer: &Arc<parking_lot::Mutex<crate::processor::LoudnessNormalizer>>,
    mode: NormalizationMode,
    metadata: &crate::decoder::TrackMetadata,
    cached_loudness: Option<&CachedLoudness>,
    target_lufs: f64,
    analyze: impl FnOnce() -> f64,
) -> f64 {
    let has_replaygain_tag = match mode {
        NormalizationMode::ReplayGainTrack => metadata.rg_track_gain.is_some(),
        NormalizationMode::ReplayGainAlbum => {
            metadata.rg_album_gain.or(metadata.rg_track_gain).is_some()
        }
        _ => false,
    };

    if !has_replaygain_tag {
        if let Some(gain) = cached_loudness.and_then(|cached| cached.gain_for_target(target_lufs)) {
            log::info!(
                "Gapless preload: Using cached loudness {:.2} LUFS -> pending gain {:.2} dB",
                cached_loudness
                    .map(|cached| cached.integrated_lufs)
                    .unwrap_or(-70.0),
                gain
            );
            return gain;
        }
        return analyze();
    }

    loudness_normalizer
        .lock()
        .calculate_gain_with_mode(&[], mode, metadata)
        .unwrap_or_else(|error| {
            log::warn!("Gapless preload loudness analysis failed: {error}");
            0.0
        })
}

/// Decode audio file to f64 sample buffer with cancellation support
///
type DecodedPreload = (
    Vec<f64>,
    Arc<super::streaming::memory::DecodedMemoryLease>,
    u32,
    usize,
    crate::decoder::TrackMetadata,
);

struct DecodeRequest<'a> {
    path: &'a str,
    frame_range_ticks: Option<(u64, Option<u64>)>,
    target_sample_rate: u32,
    target_channels: usize,
    source_access: &'a MediaSourceAccess,
    config: &'a EngineSettings,
    shared: &'a SharedState,
    cancel_signal: &'a Arc<std::sync::atomic::AtomicBool>,
}

/// Auto-resamples to target_sr, normalizes channels to target_channels.
/// Checks cancel_signal during decode loop for early termination (Defect 31 fix).
fn decode_to_buffer_with_cancel(request: DecodeRequest<'_>) -> Result<DecodedPreload, String> {
    let DecodeRequest {
        path,
        frame_range_ticks,
        target_sample_rate: target_sr,
        target_channels,
        source_access,
        config,
        shared,
        cancel_signal,
    } = request;
    let location = source_access.media_location(path)?;
    let cancel_token = crate::decoder::DecodeCancelToken::from_flag(Arc::clone(cancel_signal));
    let opened = crate::decoder::OpenedMediaSource::open_with_credentials_and_cancel(
        location,
        source_access.credentials(),
        Some(cancel_token.clone()),
    )
    .map_err(|e| e.to_string())?;
    let mut builder = StreamingDecoder::probe_opened_source(opened, Some(cancel_token))
        .map_err(|error| error.to_string())?;
    if let Some((start_tick, end_tick)) = frame_range_ticks {
        let (start_frame, end_frame) = crate::cue_sheet::frame_range_for_audio(
            start_tick,
            end_tick,
            builder.info().sample_rate,
            builder.info().total_frames,
            builder.info().duration_secs,
        )?;
        builder = builder
            .with_frame_range(start_frame, end_frame)
            .map_err(|error| error.to_string())?;
    }
    let mut decoder = builder.build().map_err(|error| error.to_string())?;

    let info = decoder.info();
    let original_sr = info.sample_rate;
    let decoded_channels = info.channels;
    let declared_total_frames = info.total_frames;
    let need_resample = target_sr != original_sr;

    // Extract metadata before decoding
    let metadata = info.metadata.clone();

    let existing_decoded_samples = published_decoded_samples(shared);
    let output_sample_capacity = record_budget_rejection(
        shared,
        reserve_decoded_buffer_capacity(
            DecodedBufferKind::GaplessPreload,
            path,
            crate::player::buffer_budget::DecodeShape {
                input_frames: declared_total_frames.unwrap_or(0),
                input_sample_rate: original_sr,
                output_sample_rate: target_sr,
                channels: decoded_channels,
                needs_resample: need_resample,
            },
            existing_decoded_samples,
        ),
    )?;
    let mut reservation = record_budget_rejection(
        shared,
        reserve_decoded_buffer_bytes(
            DecodedBufferKind::GaplessPreload,
            output_sample_capacity
                .checked_mul(std::mem::size_of::<f64>())
                .ok_or("gapless capacity overflowed")?,
        ),
    )?;
    let mut samples: Vec<f64> = Vec::with_capacity(output_sample_capacity);
    let mut resampler = if need_resample {
        Some(
            StreamingResampler::with_quality(
                decoded_channels,
                original_sr,
                target_sr,
                config.phase_response,
                config.resample_quality,
            )
            .map_err(|e| format!("Failed to create gapless resampler: {}", e))?,
        )
    } else {
        None
    };

    let mut chunk = Vec::new();
    let mut resample_scratch: Vec<f64> = Vec::new();
    while decoder
        .decode_next_into(&mut chunk)
        .map_err(|e| e.to_string())?
        .is_some()
    {
        // Check for cancellation every chunk (Defect 31 fix)
        if cancel_signal.load(Ordering::Acquire) {
            return Err("Preload cancelled".to_string());
        }

        if let Some(ref mut rs) = resampler {
            let chunk_input_frames = (chunk.len() / decoded_channels) as u64;
            let chunk_estimate = record_budget_rejection(
                shared,
                decoded_buffer_estimate(
                    chunk_input_frames,
                    original_sr,
                    target_sr,
                    decoded_channels,
                    true,
                ),
            )?;
            record_budget_rejection(
                shared,
                ensure_decoded_samples_fit_budget(
                    DecodedBufferKind::GaplessPreload,
                    path,
                    samples.len().saturating_add(chunk_estimate.samples),
                    existing_decoded_samples,
                ),
            )?;
            resample_stream::resample_append(
                rs,
                &chunk,
                |chunk| {
                    record_budget_rejection(
                        shared,
                        extend_decoded_buffer(&mut samples, &mut reservation, chunk),
                    )
                },
                &mut resample_scratch,
                decoded_channels,
            )?;
        } else {
            record_budget_rejection(
                shared,
                ensure_decoded_samples_fit_budget(
                    DecodedBufferKind::GaplessPreload,
                    path,
                    samples.len().saturating_add(chunk.len()),
                    existing_decoded_samples,
                ),
            )?;
            record_budget_rejection(
                shared,
                extend_decoded_buffer(&mut samples, &mut reservation, &chunk),
            )?;
        }
        record_budget_rejection(
            shared,
            ensure_decoded_samples_fit_budget(
                DecodedBufferKind::GaplessPreload,
                path,
                samples.len(),
                existing_decoded_samples,
            ),
        )?;
        chunk.clear();
    }

    if let Some(ref mut rs) = resampler {
        resample_stream::flush_append(
            rs,
            |chunk| {
                record_budget_rejection(
                    shared,
                    extend_decoded_buffer(&mut samples, &mut reservation, chunk),
                )
            },
            &mut resample_scratch,
            decoded_channels,
        )?;
        record_budget_rejection(
            shared,
            ensure_decoded_samples_fit_budget(
                DecodedBufferKind::GaplessPreload,
                path,
                samples.len(),
                existing_decoded_samples,
            ),
        )?;
    }

    // Channel normalization
    let samples = if decoded_channels != target_channels {
        log::info!(
            "Gapless: Channel normalize {} -> {}",
            decoded_channels,
            target_channels
        );
        let normalized_samples = samples
            .len()
            .checked_div(decoded_channels.max(1))
            .and_then(|frames| frames.checked_mul(target_channels))
            .ok_or_else(|| {
                format!(
                    "gapless preload decoded buffer for '{}' channel normalization overflowed",
                    path
                )
            })?;
        record_budget_rejection(
            shared,
            ensure_decoded_samples_fit_budget(
                DecodedBufferKind::GaplessPreload,
                path,
                normalized_samples,
                existing_decoded_samples,
            ),
        )?;
        let normalized_reservation = record_budget_rejection(
            shared,
            reserve_decoded_buffer_bytes(
                DecodedBufferKind::GaplessPreload,
                normalized_samples
                    .checked_mul(std::mem::size_of::<f64>())
                    .ok_or("gapless capacity overflowed")?,
            ),
        )?;
        let normalized = normalize_channels(samples, decoded_channels, target_channels);
        reservation = normalized_reservation;
        normalized
    } else {
        samples
    };
    record_budget_rejection(
        shared,
        ensure_decoded_samples_fit_budget(
            DecodedBufferKind::GaplessPreload,
            path,
            samples.len(),
            existing_decoded_samples,
        ),
    )?;

    Ok((samples, reservation, target_sr, target_channels, metadata))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use super::{decode_to_buffer_with_cancel, DecodeRequest, GaplessManager};
    use crate::config::{EngineSettings, NormalizationMode};
    use crate::decoder::TrackMetadata;
    use crate::player::buffer_budget::estimated_output_sample_capacity;
    use crate::player::{CachedLoudness, MediaSourceAccess, SharedState};
    use crate::processor::LoudnessNormalizer;

    struct TestAudioFile(std::path::PathBuf);

    impl Drop for TestAudioFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn write_test_wav(path: &Path) {
        let frames = 4_096_u32;
        let data_bytes = frames * 4;
        let mut wav = Vec::with_capacity(44 + data_bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&48_000_u32.to_le_bytes());
        wav.extend_from_slice(&192_000_u32.to_le_bytes());
        wav.extend_from_slice(&4_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        for frame in 0..frames {
            for channel in 0..2_i32 {
                let sample = ((frame as i32 * 31 + channel * 17) % 30_000 - 15_000) as i16;
                wav.extend_from_slice(&sample.to_le_bytes());
            }
        }
        fs::write(path, wav).expect("write CUE preload fixture");
    }

    #[test]
    fn preload_decodes_adjacent_cue_ranges_without_pcm_drift() {
        let file = TestAudioFile(
            std::env::current_exe()
                .expect("resolve test executable path")
                .with_file_name(format!("lyne-cue-preload-{}.wav", std::process::id())),
        );
        write_test_wav(&file.0);
        let path = file.0.to_string_lossy().into_owned();
        let shared = SharedState::new();
        let source_access = MediaSourceAccess::public_only();
        let config = EngineSettings::default();
        let canceled = Arc::new(AtomicBool::new(false));
        let decode_preload = |frame_range_ticks| {
            let (samples, _reservation, sample_rate, channels, _) =
                decode_to_buffer_with_cancel(DecodeRequest {
                    path: &path,
                    frame_range_ticks,
                    target_sample_rate: 48_000,
                    target_channels: 2,
                    source_access: &source_access,
                    config: &config,
                    shared: &shared,
                    cancel_signal: &canceled,
                })
                .expect("decode CUE preload range");
            assert_eq!((sample_rate, channels), (48_000, 2));
            samples
        };

        let whole = decode_preload(None);
        let first = decode_preload(Some((0, Some(2))));
        let second = decode_preload(Some((2, Some(4))));
        let last = decode_preload(Some((4, None)));
        let mut joined = first;
        joined.extend(second);
        joined.extend(last);

        assert_eq!(joined, whole);
    }

    #[test]
    fn swapped_metadata_cannot_be_reused_by_a_new_preload_before_publication() {
        let shared = SharedState::new();
        let generation = shared
            .begin_preload("promoted.wav".into(), Some(7))
            .unwrap();
        shared.pending_metadata.write().replace(TrackMetadata {
            title: Some("Promoted".into()),
            ..Default::default()
        });
        // The callback already owns the new buffer; only its metadata remains.
        shared.gapless_swap_pending.store(true, Ordering::Release);
        shared.pending_ready.store(false, Ordering::Release);
        assert!(shared
            .begin_preload("following.wav".into(), Some(8))
            .is_err());
        assert_eq!(
            shared.preload_generation.load(Ordering::Acquire),
            generation
        );
        assert_eq!(
            shared.pending_file_path.read().as_deref(),
            Some("promoted.wav")
        );
        assert_eq!(shared.pending_queue_entry_id(), Some(7));
        assert_eq!(
            shared
                .pending_metadata
                .read()
                .as_ref()
                .unwrap()
                .title
                .as_deref(),
            Some("Promoted")
        );
    }

    #[test]
    fn cancellation_serializes_with_publication_and_repeated_preloads_have_distinct_identity() {
        let shared = Arc::new(SharedState::new());
        let old = shared.begin_preload("same.wav".into(), Some(7)).unwrap();
        let publication = shared.lock_preload_publication(old).unwrap();
        let cancelling = shared.clone();
        let (entered, start) = std::sync::mpsc::channel();
        let (finished, completion) = std::sync::mpsc::channel();
        let cancel = std::thread::spawn(move || {
            entered.send(()).unwrap();
            GaplessManager::cancel_preload(&cancelling);
            finished.send(()).unwrap();
        });
        start.recv().unwrap();
        assert!(completion
            .recv_timeout(std::time::Duration::from_millis(20))
            .is_err());
        drop(publication);
        completion
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        cancel.join().unwrap();
        assert!(shared.lock_preload_publication(old).is_none());
        let replacement = shared.begin_preload("same.wav".into(), Some(7)).unwrap();
        assert!(replacement > old);
        assert!(shared.lock_preload_publication(old).is_none());
        assert!(shared.lock_preload_publication(replacement).is_some());
        assert_eq!(shared.pending_file_path.read().as_deref(), Some("same.wav"));
        assert_eq!(shared.pending_queue_entry_id(), Some(7));
    }

    #[test]
    fn cancel_leaves_a_completed_swap_and_track_replacement_drops_it() {
        let shared = SharedState::new();
        let generation = shared
            .begin_preload("promoted.wav".into(), Some(7))
            .unwrap();
        // The callback took the staged track and signalled the swap.
        assert!(shared.claim_staged_preload());
        shared.gapless_swap_pending.store(true, Ordering::Release);

        GaplessManager::cancel_preload(&shared);
        assert!(shared.gapless_swap_pending.load(Ordering::Acquire));
        assert_eq!(
            shared.pending_file_path.read().as_deref(),
            Some("promoted.wav")
        );
        assert_eq!(shared.pending_queue_entry_id(), Some(7));
        assert_eq!(
            shared.preload_generation.load(Ordering::Acquire),
            generation
        );

        GaplessManager::discard_preload(&shared);
        assert!(!shared.gapless_swap_pending.load(Ordering::Acquire));
        assert!(shared.pending_file_path.read().is_none());
        // A withdrawn preload can no longer be swapped in.
        assert!(!shared.claim_staged_preload());
        assert!(shared.begin_preload("next.wav".into(), Some(8)).is_ok());
        assert!(shared.claim_staged_preload());
    }

    #[test]
    fn preload_capacity_estimate_accounts_for_resampler_tail() {
        assert_eq!(
            estimated_output_sample_capacity(48_000, 48_000, 96_000, 2, true),
            (96_000 + 64) * 2
        );
        assert_eq!(
            estimated_output_sample_capacity(48_000, 48_000, 48_000, 2, false),
            48_000 * 2
        );
        assert_eq!(
            estimated_output_sample_capacity(0, 48_000, 96_000, 2, true),
            0
        );
    }

    #[test]
    fn cancel_preload_invalidates_and_clears_pending_state() {
        let shared = Arc::new(SharedState::new());
        let initial_generation = shared.preload_generation.load(Ordering::Acquire);

        shared.pending_buffer.store(Some(Arc::new(vec![0.0, 1.0])));
        shared.pending_total_frames.store(1, Ordering::Relaxed);
        shared.pending_sample_rate.store(48000, Ordering::Relaxed);
        shared.pending_channels.store(1, Ordering::Relaxed);
        *shared.pending_file_path.write() = Some("old.flac".to_string());
        *shared.pending_metadata.write() = Some(TrackMetadata::default());
        *shared.pending_cached_loudness.write() = Some(CachedLoudness {
            integrated_lufs: -18.0,
            true_peak_dbtp: -1.0,
            loudness_range: Some(4.0),
        });
        shared.pending_ready.store(true, Ordering::Relaxed);
        shared.needs_preload.store(true, Ordering::Relaxed);
        shared
            .pending_target_gain_db
            .store(3.0_f64.to_bits(), Ordering::Relaxed);

        GaplessManager::cancel_preload(&shared);

        assert_eq!(
            shared.preload_generation.load(Ordering::Acquire),
            initial_generation + 1
        );
        assert!(shared.pending_buffer.load().is_none());
        assert_eq!(shared.pending_total_frames.load(Ordering::Relaxed), 0);
        assert_eq!(shared.pending_sample_rate.load(Ordering::Relaxed), 44100);
        assert_eq!(shared.pending_channels.load(Ordering::Relaxed), 2);
        assert!(shared.pending_file_path.read().is_none());
        assert!(shared.pending_metadata.read().is_none());
        assert!(shared.pending_cached_loudness.read().is_none());
        assert!(!shared.pending_ready.load(Ordering::Relaxed));
        assert!(!shared.needs_preload.load(Ordering::Relaxed));
        assert_eq!(
            f64::from_bits(shared.pending_target_gain_db.load(Ordering::Relaxed)),
            0.0
        );
    }

    #[test]
    fn pending_loudness_uses_cached_gain_when_replaygain_tag_is_missing() {
        let config = EngineSettings::default();
        let normalizer = Arc::new(parking_lot::Mutex::new(
            LoudnessNormalizer::new(2, 44_100, config.loudness.clone())
                .expect("loudness normalizer"),
        ));
        let cached = CachedLoudness {
            integrated_lufs: -20.0,
            true_peak_dbtp: -1.0,
            loudness_range: None,
        };

        let gain = super::pending_loudness_gain_db(
            &normalizer,
            NormalizationMode::ReplayGainTrack,
            &TrackMetadata::default(),
            Some(&cached),
            config.loudness.target_lufs,
            || panic!("cached/tag gain must not decode or analyze"),
        );

        assert!((gain - 8.0).abs() < 1.0e-9);
    }

    #[test]
    fn pending_loudness_replaygain_tag_takes_priority_over_cache() {
        let config = EngineSettings::default();
        let normalizer = Arc::new(parking_lot::Mutex::new(
            LoudnessNormalizer::new(2, 44_100, config.loudness.clone())
                .expect("loudness normalizer"),
        ));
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

        let gain = super::pending_loudness_gain_db(
            &normalizer,
            NormalizationMode::ReplayGainTrack,
            &metadata,
            Some(&cached),
            config.loudness.target_lufs,
            || panic!("cached/tag gain must not decode or analyze"),
        );

        assert!((gain - 6.0).abs() < 1.0e-9);
    }
}

#[cfg(test)]
mod cancellable_preload_tests {
    use super::*;
    use crate::processor::LoudnessNormalizer;

    #[test]
    fn chunked_fallback_matches_core_and_can_stop_between_frames() {
        for (channels, sample_rate) in [(1, 44_100), (2, 48_000)] {
            let settings = EngineSettings::default();
            let samples: Vec<f64> = (0..sample_rate * 2)
                .flat_map(|frame| {
                    let value = 0.1
                        * (frame as f64 * 440.0 * std::f64::consts::TAU / sample_rate as f64).sin();
                    std::iter::repeat_n(value, channels)
                })
                .collect();
            let normalizer = Arc::new(parking_lot::Mutex::new(
                LoudnessNormalizer::new(channels, sample_rate, settings.loudness.clone()).unwrap(),
            ));
            let metadata = crate::decoder::TrackMetadata::default();
            for mode in [
                NormalizationMode::Track,
                NormalizationMode::ReplayGainTrack,
                NormalizationMode::ReplayGainAlbum,
            ] {
                let expected = normalizer
                    .lock()
                    .calculate_gain_with_mode(&samples, mode, &metadata)
                    .unwrap();
                let gain = pending_loudness_gain_db(
                    &normalizer,
                    mode,
                    &metadata,
                    None,
                    settings.loudness.target_lufs,
                    || {
                        settings.loudness.target_lufs
                            - super::super::track_loudness::analyze_ebu_r128_loudness(
                                &samples,
                                channels,
                                sample_rate,
                                || false,
                            )
                            .unwrap()
                    },
                );
                assert!(
                    (gain - expected).abs() < 1.0e-9,
                    "{channels}ch @ {sample_rate}"
                );
            }
            let calls = std::cell::Cell::new(0);
            assert!(super::super::track_loudness::analyze_ebu_r128_loudness(
                &samples,
                channels,
                sample_rate,
                || {
                    calls.set(calls.get() + 1);
                    calls.get() == 2
                }
            )
            .is_none());
            assert_eq!(calls.get(), 2);
        }
    }
}
