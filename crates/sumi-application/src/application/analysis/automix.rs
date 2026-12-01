use super::service::{AnalysisService, AnalysisSource};
use crate::application::playback::source_access::resolve_media_source;
use crate::application::{
    jobs::{Cancellation, Ticket},
    AppError,
};
use std::fs;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct AutomixCacheKey {
    path: String,
    source_key: Option<String>,
    mode: audio_automix::AutomixAnalysisMode,
    frame_range: Option<(u64, u64)>,
    max_analyze_time_millis: u64,
    len: u64,
    modified_epoch_millis: u128,
}

#[derive(Clone, serde::Deserialize)]
pub struct AutomixRequest {
    pub path: String,
    pub source_key: Option<String>,
    #[serde(default)]
    pub mode: audio_automix::AutomixAnalysisMode,
    pub max_analyze_time_sec: Option<f64>,
}

pub struct AutomixResult {
    pub source: AnalysisSource,
    pub analysis: audio_automix::AutomixAnalysis,
}

impl AnalysisService {
    pub fn automix(
        &self,
        input: AutomixRequest,
        cancel: Cancellation,
    ) -> Result<Ticket<AutomixResult>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.analysis.background_jobs.spawn_drain(async move {
            let db_state = owned.clone();
            let resolved = owned
                .control
                .submit_wait(move || {
                    resolve_media_source(&db_state.app_db, &input.path, input.source_key.as_deref())
                        .map_err(AppError::InvalidInput)
                })
                .await?
                .result()
                .await?;
            let frame_range = resolved.cue_range_frames;
            let options = audio_automix::AutomixAnalysisOptions {
                mode: input.mode,
                max_analyze_time_sec: input.max_analyze_time_sec.unwrap_or(60.0),
            }
            .normalized();
            let compute_state = owned.clone();
            let operation = owned.analysis.runtime.run(move |token| {
                token.check()?;
                let key = automix_cache_key(
                    &resolved.path,
                    resolved.source_key.as_deref(),
                    options.mode,
                    options.max_analyze_time_sec,
                    frame_range,
                );
                if let Some(value) = key.as_ref().and_then(|key| {
                    compute_state
                        .analysis
                        .automix_cache
                        .lock()
                        .get(key)
                        .cloned()
                }) {
                    return Ok(AutomixResult {
                        source: AnalysisSource::Cache,
                        analysis: value,
                    });
                }
                let location = resolved
                    .access
                    .media_location(&resolved.path)
                    .map_err(AppError::Failed)?;
                let credentials = resolved.access.credentials().cloned();
                let cancel = Some(token.decode_token());
                let value = match frame_range {
                    Some((start, end)) => audio_automix::analyze_automix_with_frame_range(
                        location,
                        credentials,
                        options,
                        start..end,
                        cancel,
                    ),
                    None => audio_automix::analyze_automix_with_cancel(
                        location,
                        credentials,
                        options,
                        cancel,
                    ),
                }
                .map_err(|error| match error {
                    audio_automix::AutomixError::Canceled => AppError::Cancelled,
                    audio_automix::AutomixError::Decoder(error) => super::decoder_error(error),
                    error => AppError::Failed(error.to_string()),
                })?;
                token.check()?;
                if let Some(key) = key {
                    let mut cache = compute_state.analysis.automix_cache.lock();
                    // A runtime owns a bounded cache; no process-global state survives restart.
                    if cache.len() >= 128 {
                        cache.clear();
                    }
                    cache.insert(key, value.clone());
                }
                Ok(AutomixResult {
                    source: AnalysisSource::Fresh,
                    analysis: value,
                })
            });
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(AppError::Cancelled),
                result = operation => result,
            }
        })
    }
}

fn automix_cache_key(
    path: &str,
    source_key: Option<&str>,
    mode: audio_automix::AutomixAnalysisMode,
    max_analyze_time_sec: f64,
    frame_range: Option<(u64, u64)>,
) -> Option<AutomixCacheKey> {
    let metadata = fs::metadata(path).ok()?;
    let modified_epoch_millis = metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis())
        .unwrap_or(0);

    Some(AutomixCacheKey {
        path: path.to_string(),
        source_key: source_key.map(str::to_string),
        mode,
        frame_range,
        max_analyze_time_millis: (max_analyze_time_sec * 1_000.0).round() as u64,
        len: metadata.len(),
        modified_epoch_millis,
    })
}

#[cfg(test)]
mod tests {
    use super::automix_cache_key;
    use audio_automix::AutomixAnalysisMode;
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    #[test]
    fn automix_cache_key_changes_when_file_changes() {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "audioplayer-automix-cache-key-{}.tmp",
            std::process::id()
        ));
        fs::write(&path, b"head").unwrap();
        let path_str = path.to_string_lossy().to_string();
        let first =
            automix_cache_key(&path_str, None, AutomixAnalysisMode::Full, 60.0, None).unwrap();

        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"-tail").unwrap();
        file.flush().unwrap();

        let second =
            automix_cache_key(&path_str, None, AutomixAnalysisMode::Full, 60.0, None).unwrap();
        fs::remove_file(&path).unwrap();

        assert_ne!(first, second);
    }

    #[test]
    fn automix_cache_key_separates_head_and_full_modes() {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "audioplayer-automix-cache-mode-{}.tmp",
            std::process::id()
        ));
        fs::write(&path, b"same").unwrap();
        let path_str = path.to_string_lossy().to_string();

        let head =
            automix_cache_key(&path_str, None, AutomixAnalysisMode::Head, 60.0, None).unwrap();
        let full =
            automix_cache_key(&path_str, None, AutomixAnalysisMode::Full, 60.0, None).unwrap();
        fs::remove_file(&path).unwrap();

        assert_ne!(head, full);
    }

    #[test]
    fn automix_cache_key_separates_source_identities() {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "audioplayer-automix-cache-source-{}.tmp",
            std::process::id()
        ));
        fs::write(&path, b"same").unwrap();
        let path_str = path.to_string_lossy().to_string();

        let first = automix_cache_key(
            &path_str,
            Some("first"),
            AutomixAnalysisMode::Full,
            60.0,
            None,
        )
        .unwrap();
        let second = automix_cache_key(
            &path_str,
            Some("second"),
            AutomixAnalysisMode::Full,
            60.0,
            None,
        )
        .unwrap();
        fs::remove_file(&path).unwrap();

        assert_ne!(first, second);
    }

    #[test]
    fn automix_cache_key_separates_cue_segments_of_one_file() {
        let path = std::env::temp_dir().join(format!(
            "audioplayer-automix-cache-range-{}.tmp",
            std::process::id()
        ));
        fs::write(&path, b"same").unwrap();
        let path = path.to_string_lossy().to_string();

        let first = automix_cache_key(
            &path,
            None,
            AutomixAnalysisMode::Full,
            60.0,
            Some((0, 10_000)),
        )
        .unwrap();
        let second = automix_cache_key(
            &path,
            None,
            AutomixAnalysisMode::Full,
            60.0,
            Some((10_000, 20_000)),
        )
        .unwrap();
        fs::remove_file(path).unwrap();

        assert_ne!(first, second);
    }
}
