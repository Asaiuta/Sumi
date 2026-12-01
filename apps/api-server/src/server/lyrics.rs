use serde::Serialize;
use sumi_application::application::lyrics::LyricLine;

#[derive(Debug, Serialize)]
pub struct CurrentLyricsResponse {
    pub status: &'static str,
    pub lyrics: Vec<LyricLine>,
    pub source: Option<String>,
}

impl CurrentLyricsResponse {
    pub fn success(lyrics: Vec<LyricLine>, source: Option<String>) -> Self {
        Self {
            status: "success",
            lyrics,
            source,
        }
    }
}
