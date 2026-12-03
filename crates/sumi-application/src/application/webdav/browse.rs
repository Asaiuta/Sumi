use super::{AppError, BrowseResult, Ticket, WebDavService};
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

    /// Verify draft credentials against the root directory without registering a source.
    pub fn test_connection(&self, input: super::SaveSource) -> Result<Ticket<()>, AppError> {
        let config = super::build_webdav_config(&input.base_url, &input.username, &input.password)
            .map_err(AppError::InvalidInput)?;
        let state = self.0.state()?;
        let owned = state.clone();
        state.online.jobs.spawn(async move {
            list_directory(&owned, config, "/".into()).await?;
            Ok(())
        })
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
                    .map_err(AppError::Database)?
                    .into_iter()
                    .find(|s| s.is_default)
                    .map(|s| s.source_key)
                    .ok_or_else(|| AppError::InvalidInput("WebDAV not configured".into()))?,
            };
            let config = owned
                .app_db
                .load_webdav_source_config(&key)
                .map_err(AppError::Database)?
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
            let entries = list_directory(&owned, config, path.clone()).await?;
            Ok(BrowseResult {
                source_key,
                path,
                entries,
            })
        })
    }
}

async fn list_directory(
    state: &super::AppState,
    config: crate::webdav::WebDavConfig,
    path: String,
) -> Result<Vec<crate::webdav::DavEntry>, AppError> {
    let started = Instant::now();
    let result = state
        .analysis
        .runtime
        .run(move |cancel| {
            cancel.check()?;
            let entries = config
                .list(&path)
                .map_err(|error| AppError::Failed(format!("WebDAV list failed: {error}")))?;
            cancel.check()?;
            Ok(entries)
        })
        .await;
    state.webdav.record_probe(started.elapsed(), result.is_ok());
    result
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
