//! Async track loading and decode helpers.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait};

use super::buffer_budget::{
    decoded_buffer_estimate, ensure_cache_file_fits_budget, ensure_decoded_samples_fit_budget,
    extend_decoded_buffer, published_decoded_samples, record_budget_rejection,
    reserve_decoded_buffer_bytes, reserve_decoded_buffer_capacity, DecodedBufferKind,
};
use super::cache::{load_cache_with_header, prune_cache_dir_to_limit, save_cache_with_header};
use super::state::{self, LoadResult, SharedState};
use super::{resample_stream, MediaSourceAccess};
use crate::config::{EngineSettings, ResampleQuality};
use crate::decoder::{DecodeCancelToken, StreamingDecoder};
use crate::loudness_db::LoudnessDatabase;
use crate::processor::StreamingResampler;

#[derive(Clone)]
pub(super) struct CachePolicy {
    pub directory: std::path::PathBuf,
    pub max_bytes: u64,
}

fn is_remote_http_path(path: &str) -> bool {
    path.starts_with("http://") || path.starts_with("https://")
}
pub(super) fn cached_loudness_from_db(
    db: Option<&LoudnessDatabase>,
    path: &str,
    source_access: &MediaSourceAccess,
) -> Option<state::CachedLoudness> {
    let db = db?;
    let identity = match source_access.loudness_identity(path) {
        Ok(identity) => identity,
        Err(error) => {
            log::warn!("Loudness cache identity failed for '{}': {}", path, error);
            return None;
        }
    };
    match db.get_fresh(&identity) {
        Ok(Some(track)) => {
            let cached = state::CachedLoudness::from_track(&track);
            if cached.is_some() {
                log::info!("Using cached loudness for playback: {}", path);
            }
            cached
        }
        Ok(None) => None,
        Err(e) => {
            log::warn!("Loudness cache lookup failed for '{}': {}", path, e);
            None
        }
    }
}

fn target_sample_rate_for_device(
    original_sr: u32,
    config: &EngineSettings,
    device_id: Option<usize>,
) -> u32 {
    config.target_samplerate.unwrap_or_else(|| {
        let host = cpal::default_host();
        let device = match device_id {
            Some(id) => host.output_devices().ok().and_then(|mut d| d.nth(id)),
            None => host.default_output_device(),
        };
        device
            .and_then(|d| d.default_output_config().ok())
            .map(|c| c.sample_rate().0)
            .unwrap_or(original_sr)
    })
}

fn effective_resample_plan(
    original_sr: u32,
    target_sr: u32,
    config: &EngineSettings,
) -> (u32, bool) {
    let need_resample = target_sr != original_sr;
    if need_resample && !config.preemptive_resample {
        log::info!(
            "preemptive_resample=false: keeping original {} Hz (will resample at playback)",
            original_sr
        );
        (original_sr, false)
    } else {
        (target_sr, need_resample)
    }
}

/// Internal decode function for async loading.
pub(super) struct DecodeSource<'a> {
    pub path: &'a str,
    pub identity_path: &'a str,
    pub frame_range_ticks: Option<(u64, Option<u64>)>,
    pub source_access: &'a MediaSourceAccess,
    pub config: &'a EngineSettings,
    pub device_id: Option<usize>,
}
pub(super) fn decode_file_internal(
    input: DecodeSource<'_>,
    shared_state: &Arc<SharedState>,
    cache: &CachePolicy,
    load_cancel: &Arc<AtomicBool>,
    loudness_db: Option<Arc<LoudnessDatabase>>,
) -> Result<LoadResult, String> {
    let DecodeSource {
        path,
        identity_path,
        frame_range_ticks,
        source_access,
        config,
        device_id,
    } = input;

    let decode_started_at = std::time::Instant::now();
    shared_state.mark_decode_started();
    let cancel_token = DecodeCancelToken::from_flag(Arc::clone(load_cancel));
    let location = source_access.media_location(path)?;
    let opened = crate::decoder::OpenedMediaSource::open_with_credentials_and_cancel(
        location,
        source_access.credentials(),
        Some(cancel_token.clone()),
    )
    .map_err(|e| {
        log::error!("Failed to open decoder for {}: {}", path, e);
        e.to_string()
    })?;
    let mut builder = StreamingDecoder::probe_opened_source(opened, Some(cancel_token.clone()))
        .map_err(|error| format!("Failed to probe audio source '{}': {error}", path))?;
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
            .map_err(|error| {
                format!(
                    "Failed to apply CUE frame range for '{}': {error}",
                    identity_path
                )
            })?;
    }
    let mut decoder = builder.build().map_err(|error| error.to_string())?;

    let info = decoder.info().clone();
    let original_sr = info.sample_rate;
    let channels = info.channels;
    let cached_loudness =
        cached_loudness_from_db(loudness_db.as_deref(), identity_path, source_access);

    let target_sr = target_sample_rate_for_device(original_sr, config, device_id);
    let estimated_input_frames = info.total_frames.unwrap_or(0) as usize;
    let (final_target_sr, final_need_resample) =
        effective_resample_plan(original_sr, target_sr, config);

    let cache_path = if config.use_cache && final_need_resample && frame_range_ticks.is_none() {
        let cache_dir = &cache.directory;
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        // Cache identity includes the numerical implementation: old SoXR PCM
        // must not bypass the selected core 2.1 resampler after upgrading.
        hasher.update(b"audio-engine-core/2.1.0/resampler\0");
        hasher.update(crate::processor::RESAMPLER_BACKEND_NAME.as_bytes());
        hasher.update([0]);
        hasher.update(source_access.cache_key(identity_path).as_bytes());
        hasher.update(final_target_sr.to_le_bytes());
        let q_byte = match config.resample_quality {
            ResampleQuality::Low => 0,
            ResampleQuality::Standard => 1,
            ResampleQuality::High => 2,
            ResampleQuality::UltraHigh => 3,
        };
        hasher.update([q_byte]);
        hasher.update(estimated_input_frames.to_le_bytes());
        hasher.update([config.phase_response as u8]);

        if !is_remote_http_path(path) {
            if let Ok(metadata) = std::fs::metadata(path) {
                hasher.update(metadata.len().to_le_bytes());
                if let Ok(modified) = metadata.modified() {
                    if let Ok(duration) = modified.duration_since(std::time::UNIX_EPOCH) {
                        hasher.update(duration.as_secs().to_le_bytes());
                        hasher.update(duration.subsec_nanos().to_le_bytes());
                    }
                }
            }
        }
        let hash = hex::encode(hasher.finalize());
        Some(cache_dir.join(format!("{}.bin", hash)))
    } else {
        None
    };

    let existing_decoded_samples = published_decoded_samples(shared_state);

    if let Some(ref cp) = cache_path {
        if cp.exists() {
            let cache_reservation = if let Ok(metadata) = std::fs::metadata(cp) {
                record_budget_rejection(
                    shared_state,
                    ensure_cache_file_fits_budget(
                        DecodedBufferKind::ResampleCache,
                        path,
                        metadata.len(),
                        existing_decoded_samples,
                    ),
                )?;
                let cache_bytes = usize::try_from(metadata.len())
                    .map_err(|_| "resample cache size exceeds addressable memory".to_string())?;
                Some(record_budget_rejection(
                    shared_state,
                    reserve_decoded_buffer_bytes(DecodedBufferKind::ResampleCache, cache_bytes),
                )?)
            } else {
                None
            };
            if let Some(cached_samples) = cache_reservation
                .as_ref()
                .and_then(|_| load_cache_with_header(cp, final_target_sr, channels as u32))
            {
                record_budget_rejection(
                    shared_state,
                    ensure_decoded_samples_fit_budget(
                        DecodedBufferKind::ResampleCache,
                        path,
                        cached_samples.len(),
                        existing_decoded_samples,
                    ),
                )?;
                let total_frames = cached_samples.len() / channels;
                let reservation = cache_reservation.ok_or_else(|| {
                    "resample cache metadata was unavailable before allocation".to_string()
                })?;
                log::info!("Loaded from cache: {} frames", total_frames);
                return Ok(LoadResult {
                    samples: cached_samples,
                    reservation: Some(reservation),
                    sample_rate: final_target_sr,
                    channels,
                    total_frames: total_frames as u64,
                    file_path: identity_path.to_string(),
                    cached_loudness,
                    metadata: info.metadata,
                });
            } else {
                log::warn!("Cache validation failed, will re-decode");
            }
        }
    }

    if final_need_resample {
        log::info!(
            "Streaming resampling {} -> {} Hz",
            original_sr,
            final_target_sr
        );
    }

    let output_sample_capacity = record_budget_rejection(
        shared_state,
        reserve_decoded_buffer_capacity(
            DecodedBufferKind::CurrentTrack,
            path,
            crate::player::buffer_budget::DecodeShape {
                input_frames: info.total_frames.unwrap_or(0),
                input_sample_rate: original_sr,
                output_sample_rate: final_target_sr,
                channels,
                needs_resample: final_need_resample,
            },
            existing_decoded_samples,
        ),
    )?;
    let mut reservation = record_budget_rejection(
        shared_state,
        reserve_decoded_buffer_bytes(
            DecodedBufferKind::CurrentTrack,
            output_sample_capacity
                .checked_mul(std::mem::size_of::<f64>())
                .ok_or_else(|| "decoded buffer reservation overflowed".to_string())?,
        ),
    )?;
    let mut samples = Vec::with_capacity(output_sample_capacity);

    let mut resampler = if final_need_resample {
        match StreamingResampler::with_quality(
            channels,
            original_sr,
            final_target_sr,
            config.phase_response,
            config.resample_quality,
        ) {
            Ok(rs) => Some(rs),
            Err(e) => {
                return Err(format!(
                    "Failed to create resampler: {} -> {}: {}",
                    original_sr, final_target_sr, e
                ));
            }
        }
    } else {
        None
    };

    let total_estimated = estimated_input_frames.max(1);
    let mut chunk_count = 0;
    let mut decoded_frames = 0_u64;
    let mut decoded_chunk = Vec::new();
    let mut resample_scratch: Vec<f64> = Vec::new();

    while decoder
        .decode_next_into(&mut decoded_chunk)
        .map_err(|e| e.to_string())?
        .is_some()
    {
        if load_cancel.load(Ordering::Acquire) {
            return Err("Load cancelled".to_string());
        }
        decoded_frames += (decoded_chunk.len() / channels) as u64;
        if let Some(ref mut rs) = resampler {
            let chunk_input_frames = (decoded_chunk.len() / channels) as u64;
            let chunk_estimate = record_budget_rejection(
                shared_state,
                decoded_buffer_estimate(
                    chunk_input_frames,
                    original_sr,
                    final_target_sr,
                    channels,
                    true,
                ),
            )?;
            record_budget_rejection(
                shared_state,
                ensure_decoded_samples_fit_budget(
                    DecodedBufferKind::CurrentTrack,
                    path,
                    samples.len().saturating_add(chunk_estimate.samples),
                    existing_decoded_samples,
                ),
            )?;
            resample_stream::resample_append(
                rs,
                &decoded_chunk,
                |chunk| {
                    record_budget_rejection(
                        shared_state,
                        extend_decoded_buffer(&mut samples, &mut reservation, chunk),
                    )
                },
                &mut resample_scratch,
                channels,
            )?;
        } else {
            record_budget_rejection(
                shared_state,
                ensure_decoded_samples_fit_budget(
                    DecodedBufferKind::CurrentTrack,
                    path,
                    samples.len().saturating_add(decoded_chunk.len()),
                    existing_decoded_samples,
                ),
            )?;
            record_budget_rejection(
                shared_state,
                extend_decoded_buffer(&mut samples, &mut reservation, &decoded_chunk),
            )?;
        }
        record_budget_rejection(
            shared_state,
            ensure_decoded_samples_fit_budget(
                DecodedBufferKind::CurrentTrack,
                path,
                samples.len(),
                existing_decoded_samples,
            ),
        )?;
        decoded_chunk.clear();
        chunk_count += 1;

        let progress = ((decoded_frames as f64 / total_estimated as f64) * 100.0).min(99.0) as u64;
        shared_state
            .load_progress
            .store(progress, Ordering::Relaxed);

        if chunk_count % 100 == 0 {
            log::debug!(
                "Streaming progress: {} chunks, {} decoded frames, {}%",
                chunk_count,
                decoded_frames,
                progress
            );
        }
    }

    if let Some(ref mut rs) = resampler {
        resample_stream::flush_append(
            rs,
            |chunk| {
                record_budget_rejection(
                    shared_state,
                    extend_decoded_buffer(&mut samples, &mut reservation, chunk),
                )
            },
            &mut resample_scratch,
            channels,
        )?;
        record_budget_rejection(
            shared_state,
            ensure_decoded_samples_fit_budget(
                DecodedBufferKind::CurrentTrack,
                path,
                samples.len(),
                existing_decoded_samples,
            ),
        )?;
    }

    shared_state.load_progress.store(100, Ordering::Relaxed);
    let decode_duration_ms = decode_started_at
        .elapsed()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64;
    let throughput = decoded_frames
        .saturating_mul(1000)
        .checked_div(decode_duration_ms)
        .unwrap_or(decoded_frames);
    shared_state
        .last_decode_duration_ms
        .store(decode_duration_ms, Ordering::Relaxed);
    shared_state
        .last_decode_input_frames
        .store(decoded_frames, Ordering::Relaxed);
    shared_state
        .last_decode_output_samples
        .store(samples.len() as u64, Ordering::Relaxed);
    shared_state
        .last_decode_chunk_count
        .store(chunk_count, Ordering::Relaxed);
    shared_state
        .last_decode_throughput_frames_per_sec
        .store(throughput, Ordering::Relaxed);
    shared_state.mark_decode_finished();

    log::info!(
        "Streaming decode complete: {} chunks, {} output samples ({}→{} Hz)",
        chunk_count,
        samples.len(),
        original_sr,
        final_target_sr
    );

    if final_need_resample {
        if let Some(ref cp) = cache_path {
            if let Some(_writer) = shared_state.cache_writes.try_read() {
                if let Err(e) =
                    save_cache_with_header(cp, &samples, final_target_sr, channels as u32)
                {
                    log::warn!("Failed to save cache: {}", e);
                } else if let Some(cache_dir) = cp.parent() {
                    if let Err(e) = prune_cache_dir_to_limit(cache_dir, cache.max_bytes) {
                        log::warn!("Failed to prune resample cache: {}", e);
                    }
                }
            }
        }
    }

    let total_frames = samples.len() / channels;

    Ok(LoadResult {
        samples,
        reservation: Some(reservation),
        sample_rate: final_target_sr,
        channels,
        total_frames: total_frames as u64,
        file_path: identity_path.to_string(),
        cached_loudness,
        metadata: info.metadata,
    })
}
