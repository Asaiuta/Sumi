use anyhow::{Result, ensure};
use std::{io::Read, time::Duration};
#[derive(Clone)]
pub struct RemoteArtwork(reqwest::blocking::Client);
impl RemoteArtwork {
    pub fn new() -> Result<Self> {
        Ok(Self(
            reqwest::blocking::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(12))
                .build()?,
        ))
    }
    pub fn fetch(&self, url: &str) -> Result<Option<Vec<u8>>> {
        let url: reqwest::Url = url.parse()?;
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none(),
            "Invalid artwork URL"
        );
        Ok(read_artwork(self.0.get(url).send()?)?.map(|(bytes, _)| bytes))
    }
}
fn read_artwork(response: reqwest::blocking::Response) -> Result<Option<(Vec<u8>, String)>> {
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let response = response.error_for_status()?;
    let mime = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .split(';')
        .next()
        .unwrap_or_default()
        .to_owned();
    let mut bytes = Vec::new();
    response
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 16 * 1024 * 1024,
        "Artwork exceeds image budget"
    );
    bytes.shrink_to_fit();
    Ok(Some((bytes, mime)))
}
