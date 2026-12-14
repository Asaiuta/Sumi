//! Small immutable projection, derived once per accepted library snapshot off-thread.
use std::collections::BTreeMap;
use sumi_application::application::library::LibraryCatalogRecord;

#[derive(Default)]
pub(super) struct LibrarySummary {
    pub duration_minutes: u64,
    pub formats: Vec<(String, u64)>,
    pub format_kinds: usize,
    pub known_formats: u64,
    pub lossless: u64,
}
impl LibrarySummary {
    pub fn derive(library: &LibraryCatalogRecord) -> Self {
        let mut raw = BTreeMap::<&str, u64>::new();
        let mut seconds = 0.;
        for track in library.tracks.iter() {
            if let Some(duration) = track.duration_secs.filter(|v| v.is_finite() && *v > 0.) {
                seconds += duration;
            }
            if let Some(codec) = track
                .codec
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                *raw.entry(codec).or_default() += 1;
            }
        }
        // Allocate normalized names per distinct spelling, not per song.
        let mut counts = BTreeMap::<String, u64>::new();
        for (codec, count) in raw {
            *counts.entry(codec.to_uppercase()).or_default() += count;
        }
        let mut formats: Vec<_> = counts.into_iter().collect();
        let format_kinds = formats.len();
        let known_formats = formats.iter().map(|(_, n)| n).sum();
        let lossless = formats
            .iter()
            .filter(|(codec, _)| {
                matches!(
                    codec.as_str(),
                    "FLAC" | "ALAC" | "APE" | "WV" | "TAK" | "TTA" | "DSF" | "DFF"
                )
            })
            .map(|(_, n)| n)
            .sum();
        formats.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        formats.truncate(4);
        Self {
            duration_minutes: seconds as u64 / 60,
            formats,
            format_kinds,
            known_formats,
            lossless,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_denominators_survive_top_four_and_codec_normalization() {
        let tracks = [" flac ", "FLAC", "mp3", "aac", "opus", "alac", "", "  "]
            .into_iter()
            .enumerate()
            .map(|(index, codec)| {
                let mut track = crate::local_catalog::test_support::track(
                    index as i64,
                    &index.to_string(),
                    "fixture",
                );
                track.title = Some("fixture".into());
                track.codec = Some(codec.into());
                track.duration_secs = Some(30.);
                track
            })
            .collect();
        let library = crate::local_catalog::test_support::library(tracks, vec![], vec![]);
        let summary = LibrarySummary::derive(&library);
        assert_eq!(summary.duration_minutes, 4);
        assert_eq!(summary.formats.len(), 4);
        assert_eq!(summary.format_kinds, 5);
        assert_eq!(summary.known_formats, 6);
        assert_eq!(summary.lossless, 3);
        assert_eq!(summary.formats[0], ("FLAC".into(), 2));
    }
}
