use crate::TrackId;
use reqwest::Url;

pub(crate) mod kugou;
pub(crate) mod lyrics;
pub(crate) mod qq;
pub(crate) mod url_policy;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedCatalogStream {
    pub track_id: TrackId,
    pub url: String,
    pub host: String,
    pub quality: crate::stream_quality::StreamQuality,
}

fn url_host(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_owned))
        .unwrap_or_default()
}
