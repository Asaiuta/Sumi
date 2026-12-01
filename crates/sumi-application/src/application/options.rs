//! Explicit application startup inputs; independent of environment and HTTP.
use crate::{config::EngineSettings, runtime::RuntimePaths};
pub(crate) const DEFAULT_CACHE_MAX_BYTES: u64 = 10 * 1024 * 1024 * 1024;

#[derive(Clone)]
pub struct AppOptions {
    pub paths: RuntimePaths,
    pub engine_defaults: EngineSettings,
    pub limits: RuntimeLimits,
    pub initialize_logging: bool,
    pub webdav_fallback: Option<crate::webdav::WebDavConfig>,
}

impl AppOptions {
    pub fn in_directory(directory: impl Into<std::path::PathBuf>) -> Self {
        Self {
            paths: RuntimePaths::in_directory(directory),
            engine_defaults: EngineSettings::application_defaults(),
            limits: RuntimeLimits::default(),
            initialize_logging: false,
            webdav_fallback: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeLimits {
    pub analysis_max_concurrency: usize,
    pub analysis_max_blocking_threads: usize,
    pub analysis_task_timeout_secs: u64,
    pub library_scan_max_concurrency: usize,
    pub library_scan_max_workers: usize,
    pub library_scan_cover_max_bytes: u64,
    pub scan_task_max_entries: usize,
    pub scan_task_ttl_secs: u64,
    pub cache_max_bytes: u64,
}

impl Default for RuntimeLimits {
    fn default() -> Self {
        Self {
            analysis_max_concurrency: 2,
            analysis_max_blocking_threads: 2,
            analysis_task_timeout_secs: 180,
            library_scan_max_concurrency: 1,
            library_scan_max_workers: 2,
            library_scan_cover_max_bytes: 8 * 1024 * 1024,
            scan_task_max_entries: 512,
            scan_task_ttl_secs: 600,
            cache_max_bytes: DEFAULT_CACHE_MAX_BYTES,
        }
    }
}
