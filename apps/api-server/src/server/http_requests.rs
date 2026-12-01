//! Request DTOs owned by the HTTP adapter.

use serde::Deserialize;

#[derive(Deserialize)]
pub struct LoadRequest {
    pub(crate) path: String,
    pub(crate) autoplay: Option<bool>,
    pub(crate) source_key: Option<String>,
}

#[derive(Deserialize)]
pub struct WebDavSourceUpsertRequest {
    pub(crate) source_key: String,
    pub(crate) display_name: Option<String>,
    pub(crate) base_url: String,
    pub(crate) username: Option<String>,
    pub(crate) password: Option<String>,
    pub(crate) is_default: Option<bool>,
}

#[derive(Deserialize)]
pub struct WebDavDefaultRequest {
    pub(crate) source_key: String,
}

#[derive(Deserialize)]
pub struct WebDavBrowseRequest {
    pub(crate) path: Option<String>,
}

#[derive(Deserialize)]
pub struct SeekRequest {
    pub(crate) position: f64,
}

#[derive(Deserialize)]
pub struct VolumeRequest {
    pub(crate) volume: f32,
}

#[derive(Deserialize)]
pub struct ConfigureOutputRequest {
    pub(crate) device_id: Option<usize>,
    pub(crate) exclusive: Option<bool>,
}

#[derive(Deserialize)]
pub struct ConfigureUpsamplingRequest {
    pub(crate) target_samplerate: Option<u32>,
}

#[derive(Deserialize)]
pub struct ConfigureNormalizationRequest {
    pub(crate) enabled: Option<bool>,
    pub(crate) target_lufs: Option<f64>,
    pub(crate) mode: Option<String>, // "track" / "album" / "streaming"
    pub(crate) album_gain_db: Option<f64>,
    pub(crate) preamp_db: Option<f64>,
}

#[derive(Deserialize)]
pub struct ScanBackgroundRequest {
    pub(crate) path: String,
    pub(crate) store: Option<bool>, // Whether to store in database (default: true)
    pub(crate) source_key: Option<String>,
}

#[derive(Deserialize)]
pub struct QueueNextRequest {
    pub(crate) path: String,
    pub(crate) source_key: Option<String>,
    pub(crate) entry_id: Option<i64>,
}

#[derive(Deserialize)]
pub struct LoadIrRequest {
    pub(crate) path: String,
}
