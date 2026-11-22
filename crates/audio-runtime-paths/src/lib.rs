//! Runtime path and environment names shared by executable adapters.
//! Keep declarations here so callers use the same data and settings locations.

// --- Runtime directory / file locations ---
pub const FILE_AUDIO_SETTINGS: &str = "audio_settings.json";
pub const FILE_DOWNLOAD_SETTINGS: &str = "download-settings.json";
pub const FILE_ONLINE_SETTINGS: &str = "online-settings.json";
pub const ENV_AUDIO_APP_DATA_DIR: &str = "AUDIO_APP_DATA_DIR";
pub const ENV_APP_DATA_LEGACY: &str = "APP_DATA";
pub const ENV_AUDIO_CACHE_DIR: &str = "AUDIO_CACHE_DIR";
pub const ENV_AUDIO_LOG_DIR: &str = "AUDIO_LOG_DIR";
pub const ENV_AUDIO_SETTINGS_PATH: &str = "AUDIO_SETTINGS_PATH";
pub const ENV_AUDIO_LOUDNESS_DB_PATH: &str = "LOUDNESS_DB_PATH";
pub const ENV_AUDIO_APP_DB_PATH: &str = "AUDIO_APP_DB_PATH";

// --- Server wiring (auth, port, CORS, parent supervision) ---
pub const ENV_AUDIO_API_TOKEN: &str = "AUDIO_API_TOKEN";
pub const ENV_AUDIO_ALLOWED_ORIGINS: &str = "AUDIO_ALLOWED_ORIGINS";
pub const ENV_AUDIO_APP_ROOT_PID: &str = "AUDIO_APP_ROOT_PID";
