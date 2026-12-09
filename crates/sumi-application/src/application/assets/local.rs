use crate::application::{
    assets::local_cover::metadata_with_external_cover, lyrics,
    playback::source_access::same_media_identity, state::AppState,
};
use encoding_rs::{GBK, UTF_8, UTF_16BE, UTF_16LE};
use std::{
    io::Read,
    path::{Path, PathBuf},
};
pub(super) fn runtime_cover_art_for_media(
    data: &AppState,
    media_id: &str,
) -> Option<(String, Vec<u8>)> {
    let shared = &data.player_shared;
    let identity = shared.track_identity();
    let current_path = identity.path()?.to_owned();
    if !same_media_identity(&current_path, media_id) {
        return None;
    }

    let metadata = &identity.metadata;
    let bytes = metadata.cover_art.clone()?;
    let mime = metadata
        .cover_art_mime
        .clone()
        .unwrap_or_else(|| "application/octet-stream".to_string());
    Some((mime, bytes))
}

pub(super) fn resolve_local_cover_bytes(
    source_path: &str,
    cover_max_bytes: u64,
) -> Option<(String, Vec<u8>, crate::decoder::TrackMetadata, Option<f64>)> {
    let path = Path::new(source_path);
    let local_metadata = match crate::metadata::read_local_metadata(source_path) {
        Ok(value) => value,
        Err(e) => {
            log::warn!(
                "Cover art metadata read failed for '{}': {}",
                source_path,
                e
            );
            return None;
        }
    };
    let metadata = metadata_with_external_cover(path, &local_metadata.metadata, cover_max_bytes);

    let bytes = metadata.cover_art.clone()?;
    let mime = metadata
        .cover_art_mime
        .clone()
        .unwrap_or_else(|| "application/octet-stream".to_string());
    let duration_secs = local_metadata.duration_secs;

    Some((mime, bytes, metadata, duration_secs))
}

/// None in runtime metadata is unknown until the tag owner has read it.
pub(super) enum EmbeddedLyrics {
    Unknown,
    Prepared(Option<String>),
}

impl EmbeddedLyrics {
    pub fn from_runtime(text: Option<String>) -> Self {
        text.filter(|text| !text.trim().is_empty())
            .map_or(Self::Unknown, |text| Self::Prepared(Some(text)))
    }
    fn prepare_with(
        &mut self,
        read: impl FnOnce() -> Result<Option<String>, crate::metadata::LoftyMetadataError>,
    ) -> Result<(), crate::metadata::LoftyMetadataError> {
        if matches!(self, Self::Unknown) {
            *self = Self::Prepared(read()?);
        }
        Ok(())
    }
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Unknown => None,
            Self::Prepared(text) => text.as_deref(),
        }
    }
}

pub(super) fn read_current_local_lyrics(
    path: &str,
    embedded: &mut EmbeddedLyrics,
    cancel: &crate::application::jobs::Cancellation,
) -> Result<Option<(Vec<lyrics::LyricLine>, String)>, crate::application::AppError> {
    use crate::application::AppError;
    cancel.check()?;
    if let Some((lyric_text, source)) = read_sidecar_lyrics(path).map_err(AppError::Failed)? {
        cancel.check()?;
        let lines = parse_lyric_text_for_display(&lyric_text, &source).map_err(AppError::Failed)?;
        if !lines.is_empty() {
            return Ok(Some((lines, source)));
        }
    }
    cancel.check()?;
    if let Err(error) = embedded.prepare_with(|| crate::metadata::read_local_lyrics(path)) {
        log::debug!("Embedded lyric tag read failed for '{path}': {error}");
        return Ok(None);
    }
    cancel.check()?;
    embedded
        .text()
        .map(read_embedded_lyrics_if_present)
        .transpose()
        .map(|lines| lines.flatten().map(|lines| (lines, "embedded".to_owned())))
        .map_err(AppError::Failed)
}

fn parse_lyric_text_for_display(
    lyric_text: &str,
    source: &str,
) -> Result<Vec<lyrics::LyricLine>, String> {
    let mut lyric_lines = lyrics::read_lyric_lines_from_source(lyric_text, source)?;
    if lyric_lines.is_empty() && source != "ttml" {
        lyric_lines = lyrics::read_lyric_lines_from_source(lyric_text, "embedded")?;
    }
    Ok(lyric_lines)
}

pub(super) fn read_embedded_lyrics_if_present(
    lyric_text: &str,
) -> Result<Option<Vec<lyrics::LyricLine>>, String> {
    let lyric_lines = lyrics::read_lyric_lines_from_source(lyric_text, "embedded")?;
    Ok((!lyric_lines.is_empty()).then_some(lyric_lines))
}

fn read_sidecar_lyrics(path: &str) -> Result<Option<(String, String)>, String> {
    let track_path = Path::new(path);
    let stem = match track_path.file_stem().and_then(|value| value.to_str()) {
        Some(value) if !value.trim().is_empty() => value,
        _ => return Ok(None),
    };
    let parent = match track_path.parent() {
        Some(value) => value,
        None => return Ok(None),
    };

    const EXTENSIONS: [&str; 9] = [
        "ttml", "yrc", "lrc", "qrc", "lys", "eslrc", "srt", "ass", "ssa",
    ];
    // Probe direct names before paying for any directory enumeration. Keep one
    // result per format so a case variant of TTML still wins over a direct LRC.
    let mut candidates: Vec<Option<PathBuf>> = EXTENSIONS
        .iter()
        .map(|extension| {
            let same_stem = parent.join(format!("{stem}.{extension}"));
            if same_stem.is_file() {
                return Some(same_stem);
            }
            let suffixed = PathBuf::from(format!("{path}.{extension}"));
            suffixed.is_file().then_some(suffixed)
        })
        .collect();
    if let Some(candidate) = &candidates[0] {
        let content = read_lyric_file_lossy(candidate).map_err(|error| {
            format!(
                "Failed to read lyric file '{}': {error}",
                candidate.display()
            )
        })?;
        if !content.trim().is_empty() {
            return Ok(Some((content, EXTENSIONS[0].to_owned())));
        }
    }
    if candidates.iter().any(Option::is_none)
        && let Ok(entries) = std::fs::read_dir(parent)
    {
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name();
            let Some((candidate_stem, candidate_extension)) =
                name.to_str().and_then(|name| name.rsplit_once('.'))
            else {
                continue;
            };
            if !candidate_stem.eq_ignore_ascii_case(stem) {
                continue;
            }
            if let Some(position) = EXTENSIONS
                .iter()
                .position(|extension| candidate_extension.eq_ignore_ascii_case(extension))
                && candidates[position].is_none()
                && entry.file_type().is_ok_and(|kind| kind.is_file())
            {
                candidates[position] = Some(parent.join(name));
            }
        }
    }
    for (extension, candidate) in EXTENSIONS.into_iter().zip(candidates) {
        let Some(candidate) = candidate else { continue };
        let content = read_lyric_file_lossy(&candidate).map_err(|error| {
            format!(
                "Failed to read lyric file '{}': {error}",
                candidate.display()
            )
        })?;
        if !content.trim().is_empty() {
            return Ok(Some((content, extension.to_owned())));
        }
    }
    Ok(None)
}

pub(super) fn read_lyric_file_lossy(path: &Path) -> Result<String, std::io::Error> {
    const MAX_BYTES: u64 = lyrics::MAX_LYRIC_INPUT_BYTES as u64;
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > MAX_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Lyric file exceeds 2 MiB",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Lyric file exceeds 2 MiB",
        ));
    }
    let decoded = decode_lyric_bytes(&bytes);
    if decoded.len() > lyrics::MAX_LYRIC_INPUT_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Decoded lyric file exceeds 2 MiB",
        ));
    }
    Ok(decoded)
}

pub(super) fn decode_lyric_bytes(bytes: &[u8]) -> String {
    if let Some(content) = decode_bom_prefixed_lyric_bytes(bytes) {
        return content;
    }

    if let Some(content) = decode_utf16_without_bom(bytes) {
        return content;
    }

    let (content, _, had_errors) = UTF_8.decode(bytes);
    if !had_errors {
        return content.into_owned();
    }

    let (content, _, _) = GBK.decode(bytes);
    content.into_owned()
}

fn decode_bom_prefixed_lyric_bytes(bytes: &[u8]) -> Option<String> {
    if let Some(content) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let (content, _, _) = UTF_8.decode(content);
        return Some(content.into_owned());
    }
    if let Some(content) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let (content, _, _) = UTF_16LE.decode(content);
        return Some(content.into_owned());
    }
    if let Some(content) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (content, _, _) = UTF_16BE.decode(content);
        return Some(content.into_owned());
    }

    None
}

fn decode_utf16_without_bom(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(2) {
        return None;
    }

    let pairs = bytes.len() / 2;
    let even_zeroes = bytes.iter().step_by(2).filter(|byte| **byte == 0).count();
    let odd_zeroes = bytes
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|byte| **byte == 0)
        .count();
    let likely_utf16le = odd_zeroes * 2 >= pairs && even_zeroes * 8 <= pairs;
    let likely_utf16be = even_zeroes * 2 >= pairs && odd_zeroes * 8 <= pairs;

    if likely_utf16le {
        let (content, _, _) = UTF_16LE.decode(bytes);
        return Some(content.into_owned());
    }
    if likely_utf16be {
        let (content, _, _) = UTF_16BE.decode(bytes);
        return Some(content.into_owned());
    }

    None
}

#[cfg(test)]
mod tests {
    use super::{EmbeddedLyrics, decode_lyric_bytes, read_current_local_lyrics};
    use crate::application::jobs::Cancellation;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn embedded_preparation_distinguishes_unknown_from_confirmed_missing_and_reuses_both_results() {
        for text in [None, Some("[00:01]prepared".to_owned())] {
            let mut state = EmbeddedLyrics::from_runtime(None);
            assert!(matches!(state, EmbeddedLyrics::Unknown));
            let reads = std::cell::Cell::new(0);
            state
                .prepare_with(|| {
                    reads.set(reads.get() + 1);
                    Ok(text.clone())
                })
                .unwrap();
            state
                .prepare_with(|| {
                    reads.set(reads.get() + 1);
                    panic!("confirmed tag result must not be probed twice")
                })
                .unwrap();
            assert_eq!(reads.get(), 1);
            assert_eq!(state.text(), text.as_deref());
            assert!(matches!(state, EmbeddedLyrics::Prepared(_)));
        }
    }

    #[test]
    fn sidecar_discovery_preserves_format_priority_and_rejects_oversized_input() {
        let directory = temp_lyric_dir("bounded_priority");
        let track = directory.join("Song.flac");
        fs::write(track.with_extension("lrc"), "[00:01]lower format").unwrap();
        fs::write(
            directory.join("song.TTML"),
            "<tt><p begin='1s'>higher format</p></tt>",
        )
        .unwrap();
        let result = read_current_local_lyrics(
            track.to_str().unwrap(),
            &mut EmbeddedLyrics::Prepared(None),
            &Cancellation::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(result.1, "ttml");
        assert_eq!(result.0[0].text, "higher format");
        let oversized = directory.join("oversized.lrc");
        let file = fs::File::create(&oversized).unwrap();
        file.set_len(crate::application::lyrics::MAX_LYRIC_INPUT_BYTES as u64 + 1)
            .unwrap();
        assert!(super::read_lyric_file_lossy(&oversized).is_err());
        fs::remove_dir_all(directory).unwrap();
    }

    fn temp_lyric_dir(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("audio_player_{name}_{unique}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn read_current_local_lyrics_uses_runtime_embedded_when_present() {
        let result = read_current_local_lyrics(
            "D:/music/example.flac",
            &mut EmbeddedLyrics::Prepared(Some("[00:01.00]Hello world".into())),
            &Cancellation::default(),
        )
        .unwrap();

        let Some((lines, source)) = result else {
            panic!("expected embedded lyrics");
        };

        assert_eq!(source, "embedded");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Hello world");
    }

    #[test]
    fn read_current_local_lyrics_finds_sidecar_case_insensitively() {
        let dir = temp_lyric_dir("case_sidecar");
        let track_path = dir.join("Example.flac");
        let lyric_path = dir.join("example.LRC");
        fs::write(&track_path, b"not-a-real-audio-file").unwrap();
        fs::write(&lyric_path, "[00:01.00]Case matched").unwrap();

        let result = read_current_local_lyrics(
            track_path.to_str().unwrap(),
            &mut EmbeddedLyrics::Unknown,
            &Cancellation::default(),
        )
        .unwrap();

        let Some((lines, source)) = result else {
            panic!("expected sidecar lyrics");
        };
        assert_eq!(source, "lrc");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Case matched");

        let _ = fs::remove_file(track_path);
        let _ = fs::remove_file(lyric_path);
        let _ = fs::remove_dir(dir);
    }

    #[test]
    fn read_current_local_lyrics_accepts_plain_text_sidecar() {
        let dir = temp_lyric_dir("plain_sidecar");
        let track_path = dir.join("Plain.flac");
        let lyric_path = dir.join("Plain.lrc");
        fs::write(&track_path, b"not-a-real-audio-file").unwrap();
        fs::write(&lyric_path, "First line\n\n[by:tag]\nSecond line").unwrap();

        let result = read_current_local_lyrics(
            track_path.to_str().unwrap(),
            &mut EmbeddedLyrics::Unknown,
            &Cancellation::default(),
        )
        .unwrap();

        let Some((lines, source)) = result else {
            panic!("expected plain sidecar lyrics");
        };
        assert_eq!(source, "lrc");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "First line");
        assert_eq!(lines[1].text, "Second line");

        let _ = fs::remove_file(track_path);
        let _ = fs::remove_file(lyric_path);
        let _ = fs::remove_dir(dir);
    }

    #[test]
    fn decode_lyric_bytes_accepts_gbk_sidecar_text() {
        let bytes = [
            0x5B, 0x30, 0x30, 0x3A, 0x30, 0x31, 0x2E, 0x30, 0x30, 0x5D, 0xC4, 0xE3, 0xBA, 0xC3,
        ];
        assert_eq!(decode_lyric_bytes(&bytes), "[00:01.00]你好");
    }

    #[test]
    fn decode_lyric_bytes_accepts_utf16le_without_bom() {
        let bytes = [
            0x5B, 0x00, 0x30, 0x00, 0x30, 0x00, 0x3A, 0x00, 0x30, 0x00, 0x31, 0x00, 0x2E, 0x00,
            0x30, 0x00, 0x30, 0x00, 0x5D, 0x00, 0x60, 0x4F, 0x7D, 0x59,
        ];
        assert_eq!(decode_lyric_bytes(&bytes), "[00:01.00]你好");
    }
}
