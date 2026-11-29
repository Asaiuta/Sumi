use super::{super::analysis, AppError, BrowseResult, Ticket, WebDavService};
use crate::webdav::normalize_source_key as normalize_webdav_source_key;
use std::time::Instant;

impl WebDavService {
    pub fn browse(&self, path: Option<String>) -> Result<Ticket<BrowseResult>, AppError> {
        self.browse_configured(None, path)
    }

    pub fn browse_source(
        &self,
        source_key: String,
        path: Option<String>,
    ) -> Result<Ticket<BrowseResult>, AppError> {
        let key = normalize_webdav_source_key(&source_key).map_err(AppError::InvalidInput)?;
        self.browse_configured(Some(key), path)
    }

    fn browse_configured(
        &self,
        key: Option<String>,
        path: Option<String>,
    ) -> Result<Ticket<BrowseResult>, AppError> {
        let path = normalize_webdav_browse_path(path.as_deref()).map_err(AppError::InvalidInput)?;
        let state = self.0.state()?;
        let owned = state.clone();
        // Capture the default configuration in caller order with source writes.
        // Never hold control while awaiting the blocking HTTP request.
        let configuration = state.control.submit(move || {
            let key = match key {
                Some(key) => key,
                None => owned
                    .app_db
                    .list_webdav_sources()
                    .map_err(AppError::Failed)?
                    .into_iter()
                    .find(|s| s.is_default)
                    .map(|s| s.source_key)
                    .ok_or_else(|| AppError::InvalidInput("WebDAV not configured".into()))?,
            };
            let config = owned
                .app_db
                .load_webdav_source_config(&key)
                .map_err(AppError::Failed)?
                .ok_or_else(|| AppError::NotFound("WebDAV source not found".into()))?
                .config;
            if !config.is_configured() {
                return Err(AppError::InvalidInput("WebDAV not configured".into()));
            }
            Ok((key, config))
        })?;
        let owned = state.clone();
        state.online.jobs.spawn_drain(async move {
            let (source_key, config) = configuration.result().await?;
            let request_path = path.clone();
            let started = Instant::now();
            let result = analysis::run_analysis_job(&owned, move |cancel| {
                cancel.check()?;
                let entries = config
                    .list(&request_path)
                    .map_err(|error| format!("WebDAV list failed: {error}"))?;
                cancel.check()?;
                Ok(entries)
            })
            .await;
            super::super::state_view::record_webdav_probe(
                &owned,
                started.elapsed(),
                result.is_ok(),
            );
            let entries = result.map_err(|error| {
                if analysis::is_analysis_timeout_error(&error) {
                    AppError::Timeout("Operation timed out".into())
                } else if analysis::is_analysis_cancelled_error(&error) {
                    AppError::Cancelled
                } else {
                    AppError::Failed(error)
                }
            })?;
            Ok(BrowseResult {
                source_key,
                path,
                entries,
            })
        })
    }
}

fn normalize_webdav_browse_path(path: Option<&str>) -> Result<String, String> {
    let value = path
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("/");
    crate::webdav::validate_browse_path(value).map_err(|error| error.to_string())?;
    Ok(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::normalize_webdav_browse_path;

    #[test]
    fn normalize_webdav_browse_path_rejects_absolute_or_traversal_input() {
        assert_eq!(normalize_webdav_browse_path(None).unwrap(), "/");
        assert_eq!(
            normalize_webdav_browse_path(Some("music")).unwrap(),
            "music"
        );
        assert!(normalize_webdav_browse_path(Some("https://evil.example/dav")).is_err());
        assert!(normalize_webdav_browse_path(Some("/music/../secret")).is_err());
        assert!(normalize_webdav_browse_path(Some("/music/%2e%2e/secret")).is_err());
        assert!(normalize_webdav_browse_path(Some(r"\windows")).is_err());
    }
}
