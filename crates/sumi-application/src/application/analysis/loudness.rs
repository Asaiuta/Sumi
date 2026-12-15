use super::{AnalysisCancelToken, decoder_error};
use crate::application::AppError;
use crate::application::state::AppState;

pub(crate) fn try_get_cached_loudness(
    data: &AppState,
    path: &str,
    source_access: &crate::player::MediaSourceAccess,
) -> Option<crate::loudness_db::TrackLoudness> {
    let db = data.analysis.loudness_db.as_ref()?;
    let identity = match source_access.loudness_identity(path) {
        Ok(identity) => identity,
        Err(error) => {
            log::warn!("Loudness cache identity failed for '{}': {}", path, error);
            return None;
        }
    };

    match db.get_fresh(&identity) {
        Ok(Some(track)) => {
            log::info!("Using cached loudness for: {}", path);
            Some(track)
        }
        Ok(None) => None,
        Err(e) => {
            log::warn!("Loudness cache read failed for '{}': {}", path, e);
            None
        }
    }
}

pub(crate) fn try_store_loudness(data: &AppState, track: &crate::loudness_db::TrackLoudness) {
    if let Some(db) = data.analysis.loudness_db.as_ref()
        && let Err(e) = db.upsert(track)
    {
        log::warn!(
            "Failed to store loudness cache for '{}': {}",
            track.source.display_label(),
            e
        );
    }
}

pub(crate) fn analyze_track_loudness(
    path: String,
    source_access: crate::player::MediaSourceAccess,
    frame_range: Option<(u64, u64)>,
    cancel_token: AnalysisCancelToken,
) -> Result<crate::loudness_db::TrackLoudness, AppError> {
    use crate::analysis::LoudnessMeter;
    use crate::decoder::StreamingDecoder;
    use crate::loudness_db::{DEFAULT_STREAMING_TARGET_LUFS, TrackLoudness};

    cancel_token.check()?;
    let location = source_access
        .media_location(&path)
        .map_err(AppError::Failed)?;
    let opened = crate::decoder::OpenedMediaSource::open_with_policy_and_credentials_and_cancel(
        location.clone(),
        source_access.credentials(),
        Some(cancel_token.decode_token()),
        source_access.http_policy(),
    )
    .map_err(decoder_error)?;
    let mut builder =
        StreamingDecoder::probe_opened_source(opened, Some(cancel_token.decode_token()))
            .map_err(decoder_error)?;
    if let Some((start, end)) = frame_range {
        builder = builder
            .with_frame_range(start, end)
            .map_err(decoder_error)?;
    }
    let mut decoder = builder.build().map_err(decoder_error)?;

    let sample_rate = decoder.info().sample_rate;
    let channels = decoder.info().channels;
    let mut meter = LoudnessMeter::new(channels, sample_rate).map_err(|e| {
        AppError::Failed(format!(
            "Failed to create loudness meter for '{}': {}",
            path, e
        ))
    })?;

    let mut total_samples = 0usize;
    let mut chunk = Vec::new();
    loop {
        cancel_token.check()?;
        chunk.clear();
        let Some(sample_count) = decoder
            .decode_next_into(&mut chunk)
            .map_err(decoder_error)?
        else {
            break;
        };
        if sample_count == 0 {
            continue;
        }
        meter.process(&chunk).map_err(|e| {
            AppError::Failed(format!("Loudness analysis failed for '{}': {}", path, e))
        })?;
        total_samples += sample_count;
    }

    let integrated_lufs = meter.integrated_loudness();
    let integrated_lufs = if integrated_lufs.is_finite() {
        integrated_lufs
    } else {
        -70.0
    };
    let loudness_range = meter.loudness_range();
    let true_peak_linear = meter.true_peak().max(1e-10);
    let true_peak_dbtp = 20.0 * true_peak_linear.log10();

    let track_loudness = TrackLoudness::new(
        &location,
        integrated_lufs,
        true_peak_dbtp,
        if loudness_range > 0.0 {
            Some(loudness_range)
        } else {
            None
        },
        DEFAULT_STREAMING_TARGET_LUFS,
    );

    log::info!(
        "Loudness scan complete: {} -> {:.1} LUFS, {:.1} dBTP, {} samples",
        path,
        integrated_lufs,
        true_peak_dbtp,
        total_samples
    );

    Ok(track_loudness)
}
