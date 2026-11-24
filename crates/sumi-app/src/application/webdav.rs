//! Configured WebDAV sources and bounded browse operations.
use super::{analysis, changes::Domain, jobs::Ticket, state::AppState, AppError, AppServices};
pub use crate::app_database::WebDavSourceRecord;
use crate::webdav::{normalize_source_key as normalize_webdav_source_key, DavEntry, WebDavConfig};
use std::{sync::Arc, time::Instant};

const WEBDAV_DISPLAY_NAME_MAX_LEN: usize = 120;

pub struct SaveSource {
    pub source_key: String,
    pub display_name: Option<String>,
    pub base_url: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub make_default: bool,
}

pub struct BrowseResult {
    pub source_key: String,
    pub path: String,
    pub entries: Vec<DavEntry>,
}

#[derive(Clone)]
pub struct WebDavService(AppServices);

impl WebDavService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn sources(&self) -> Result<Ticket<Vec<WebDavSourceRecord>>, AppError> {
        let state = self.0.state()?;
        state.db_jobs.clone().spawn_blocking(move |cancel| {
            cancel.check()?;
            state.app_db.list_webdav_sources().map_err(AppError::Failed)
        })
    }

    pub fn source(&self, key: String) -> Result<Ticket<WebDavSourceRecord>, AppError> {
        let key = normalize_webdav_source_key(&key).map_err(AppError::InvalidInput)?;
        let state = self.0.state()?;
        state.db_jobs.clone().spawn_blocking(move |cancel| {
            cancel.check()?;
            find_source(&state, &key)
        })
    }

    pub fn save(&self, input: SaveSource) -> Result<Ticket<WebDavSourceRecord>, AppError> {
        let key = normalize_webdav_source_key(&input.source_key).map_err(AppError::InvalidInput)?;
        let name = normalize_webdav_display_name(input.display_name.as_deref(), &key)
            .map_err(AppError::InvalidInput)?;
        let config = build_webdav_config(&input.base_url, &input.username, &input.password)
            .map_err(AppError::InvalidInput)?;
        self.mutate(move |state| {
            ensure_source_editable(state, &key, false)?;
            state
                .app_db
                .upsert_webdav_source(&key, &name, &config, input.make_default)
                .map_err(AppError::Failed)?;
            let source = find_source(state, &key)?;
            // Updating an already-default source must also replace its runtime
            // credentials when the save request does not set make_default.
            if source.is_default {
                *state.webdav_config.lock() = config;
            }
            Ok(source)
        })
    }

    pub fn set_default(&self, key: String) -> Result<Ticket<WebDavSourceRecord>, AppError> {
        let key = normalize_webdav_source_key(&key).map_err(AppError::InvalidInput)?;
        self.mutate(move |state| {
            let config = state
                .app_db
                .set_default_webdav_source(&key)
                .map_err(AppError::Failed)?
                .ok_or_else(|| AppError::NotFound("WebDAV source not found".into()))?;
            *state.webdav_config.lock() = config;
            find_source(state, &key)
        })
    }

    pub fn delete(&self, key: String) -> Result<Ticket<()>, AppError> {
        let key = normalize_webdav_source_key(&key).map_err(AppError::InvalidInput)?;
        self.mutate(move |state| {
            ensure_source_editable(state, &key, true)?;
            find_source(state, &key)?;
            let fallback = state
                .app_db
                .delete_webdav_source(&key)
                .map_err(AppError::Failed)?;
            if let Some(fallback) = fallback {
                *state.webdav_config.lock() = fallback;
            }
            Ok(())
        })
    }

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
            super::state_view::record_webdav_probe(&owned, started.elapsed(), result.is_ok());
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

    fn mutate<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Arc<AppState>) -> Result<T, AppError> + Send + 'static,
    ) -> Result<Ticket<T>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let result = operation(&owned)?;
            owned.changes.publish(&[Domain::Providers]);
            Ok(result)
        })
    }
}

fn ensure_source_editable(state: &AppState, key: &str, deleting: bool) -> Result<(), AppError> {
    let roots = state
        .app_db
        .list_library_roots()
        .map_err(AppError::Failed)?;
    let scheduler = state.analysis.library_scans.lock();
    if roots
        .iter()
        .any(|r| r.source_key.as_deref() == Some(key) && (deleting || scheduler.active(r.root_id)))
    {
        return Err(AppError::Conflict(
            if deleting {
                "请先移除此媒体源的曲库目录，再删除媒体源"
            } else {
                "此媒体源有扫描或排队任务，请完成或取消扫描后再修改"
            }
            .into(),
        ));
    }
    Ok(())
}

fn find_source(state: &AppState, key: &str) -> Result<WebDavSourceRecord, AppError> {
    state
        .app_db
        .get_webdav_source(key)
        .map_err(AppError::Failed)?
        .ok_or_else(|| AppError::NotFound("WebDAV source not found".into()))
}

fn build_webdav_config(
    base_url: &str,
    username: &Option<String>,
    password: &Option<String>,
) -> Result<WebDavConfig, String> {
    Ok(WebDavConfig {
        base_url: normalize_webdav_base_url(base_url)?,
        username: username
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string),
        password: password
            .as_deref()
            .filter(|value| !value.is_empty())
            .map(ToString::to_string),
    })
}

fn normalize_webdav_base_url(base_url: &str) -> Result<String, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("base_url is required".to_string());
    }
    if trimmed.chars().any(char::is_control) || trimmed.contains('\\') {
        return Err("base_url contains invalid path characters".to_string());
    }
    if has_parent_path_segment(trimmed) {
        return Err("WebDAV base_url contains path traversal segments".to_string());
    }

    let candidate = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{}", trimmed)
    };
    let url =
        reqwest::Url::parse(&candidate).map_err(|e| format!("Invalid WebDAV base_url: {}", e))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("WebDAV base_url must use http or https".to_string());
    }
    if url.host_str().is_none() {
        return Err("WebDAV base_url must include a host".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("WebDAV base_url must not include embedded credentials".to_string());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("WebDAV base_url must not include query or fragment components".to_string());
    }

    Ok(url.as_str().trim_end_matches('/').to_string())
}

fn normalize_webdav_display_name(
    display_name: Option<&str>,
    fallback: &str,
) -> Result<String, String> {
    let value = display_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(fallback);
    if value.len() > WEBDAV_DISPLAY_NAME_MAX_LEN {
        return Err("display_name is too long".to_string());
    }
    if value.chars().any(char::is_control) {
        return Err("display_name contains control characters".to_string());
    }
    Ok(value.to_string())
}

fn normalize_webdav_browse_path(path: Option<&str>) -> Result<String, String> {
    let value = path
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("/");
    crate::webdav::validate_browse_path(value).map_err(|error| error.to_string())?;
    Ok(value.to_string())
}

fn has_parent_path_segment(value: &str) -> bool {
    let path = value
        .split_once("://")
        .and_then(|(_, rest)| rest.find('/').map(|slash| &rest[slash..]))
        .unwrap_or(value);
    let path = path.split(['?', '#']).next().unwrap_or(path);
    path.split('/').any(is_parent_path_segment)
}

fn is_parent_path_segment(segment: &str) -> bool {
    if segment == ".." {
        return true;
    }
    segment.to_ascii_lowercase().replace("%2e", ".") == ".."
}

#[cfg(test)]
mod tests {
    use super::{
        build_webdav_config, normalize_webdav_base_url, normalize_webdav_browse_path,
        normalize_webdav_display_name, normalize_webdav_source_key,
    };

    #[test]
    fn normalize_webdav_base_url_requires_http_url_without_credentials() {
        assert_eq!(
            normalize_webdav_base_url(" nas.example.test/dav/ ").unwrap(),
            "http://nas.example.test/dav"
        );
        assert!(normalize_webdav_base_url("ftp://nas.example.test/dav").is_err());
        assert!(normalize_webdav_base_url("https://user:pass@nas.example.test/dav").is_err());
        assert!(normalize_webdav_base_url("https://nas.example.test/dav?token=1").is_err());
        assert!(normalize_webdav_base_url("https://nas.example.test/dav/../secret").is_err());
        assert!(normalize_webdav_base_url("https://nas.example.test/dav/%2e%2e/secret").is_err());
    }

    #[test]
    fn normalize_webdav_source_key_rejects_path_like_input() {
        assert_eq!(
            normalize_webdav_source_key(" archive-1 ").unwrap(),
            "archive-1"
        );
        assert!(normalize_webdav_source_key("").is_err());
        assert!(normalize_webdav_source_key("../archive").is_err());
        assert!(normalize_webdav_source_key("archive/key").is_err());
    }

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

    #[test]
    fn build_webdav_config_trims_optional_credentials() {
        let config = build_webdav_config(
            "https://nas.example.test/dav/",
            &Some(" user ".to_string()),
            &Some("".to_string()),
        )
        .unwrap();

        assert_eq!(config.base_url, "https://nas.example.test/dav");
        assert_eq!(config.username.as_deref(), Some("user"));
        assert_eq!(config.password, None);
    }

    #[test]
    fn normalize_webdav_display_name_uses_source_key_fallback() {
        assert_eq!(
            normalize_webdav_display_name(Some("  "), "primary").unwrap(),
            "primary"
        );
        assert!(normalize_webdav_display_name(Some("bad\nname"), "primary").is_err());
    }
}

#[cfg(test)]
mod service_tests {
    use super::*;
    use crate::application::{AppOptions, AppRuntime};

    #[test]
    fn editing_default_source_updates_runtime_credentials_without_new_default_flag() {
        let directory = std::env::temp_dir().join(format!("sumi-webdav-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let webdav = services.webdav();
        for (make_default, password) in [(true, "old"), (false, "new")] {
            let source = webdav
                .save(SaveSource {
                    source_key: "nas".into(),
                    display_name: None,
                    base_url: "https://nas.example.test/dav".into(),
                    username: Some("user".into()),
                    password: Some(password.into()),
                    make_default,
                })
                .unwrap()
                .blocking_result()
                .unwrap();
            assert!(source.is_default);
            assert_eq!(
                services
                    .state()
                    .unwrap()
                    .webdav_config
                    .lock()
                    .password
                    .as_deref(),
                Some(password)
            );
        }
        let revision = services.subscribe().unwrap().initial.providers;
        assert!(revision > 0);
        assert!(matches!(
            webdav.delete("absent".into()).unwrap().blocking_result(),
            Err(AppError::NotFound(_))
        ));
        assert_eq!(services.subscribe().unwrap().initial.providers, revision);
        webdav
            .delete("nas".into())
            .unwrap()
            .blocking_result()
            .unwrap();
        assert!(!services
            .state()
            .unwrap()
            .webdav_config
            .lock()
            .is_configured());
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}
