//! Stable-track cache for the result of a specific online selection policy.
use super::{CurrentLyrics, OnlineSelection};
use crate::application::lyrics::LyricLine;
use crate::track_metadata::ProviderTrackMetadata;
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

const MAX_ENTRY_BYTES: u64 = 2 * 1024 * 1024;
const WORD_SPACING_PARSER_VERSION: u32 = 2;
const PARSER_VERSION: u32 = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum OnlineLyricKey {
    Track {
        id: crate::TrackId,
        metadata: Option<ProviderTrackMetadata>,
        title: String,
        artist: Option<String>,
        duration_secs: Option<u64>,
    },
    Metadata {
        title: String,
        artist: Option<String>,
        matched_id: Option<crate::TrackId>,
    },
}

impl OnlineLyricKey {
    pub(super) fn requires_ncm_account(&self) -> bool {
        match self {
            Self::Track { id, .. } => id.ncm().is_some(),
            Self::Metadata { .. } => true,
        }
    }

    pub(super) fn from_metadata(title: Option<&str>, artist: Option<&str>) -> Option<Self> {
        let title = title.map(str::trim).filter(|title| !title.is_empty())?;
        Some(Self::Metadata {
            title: title.to_owned(),
            artist: artist
                .map(str::trim)
                .filter(|artist| !artist.is_empty())
                .map(str::to_owned),
            matched_id: None,
        })
    }

    fn path(&self, cache_dir: &Path) -> PathBuf {
        let name = match self {
            Self::Track { id, .. } => {
                format!("{}-{}.json", id.provider(), id.local())
            }
            Self::Metadata { title, artist, .. } => {
                format!(
                    "{}.json",
                    metadata_cache_hash(title, artist.as_deref().unwrap_or(""))
                )
            }
        };
        cache_dir
            .join(crate::application::cache::LYRIC_DIRECTORY)
            .join(name)
    }
}

pub(super) fn metadata_cache_hash(title: &str, artist: &str) -> String {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    for field in [title.trim().to_lowercase(), artist.trim().to_lowercase()] {
        hasher.update((field.len() as u64).to_be_bytes());
        hasher.update(field.as_bytes());
    }
    hex::encode(hasher.finalize())
}

#[derive(Deserialize, Serialize)]
struct CacheEntry<T> {
    #[serde(default)]
    parser_version: u32,
    selection: OnlineSelection,
    lines: T,
    format: crate::application::lyrics::LyricFormat,
    source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    matched_ncm_id: Option<u64>,
}

fn is_stale_cache_entry(
    parser_version: u32,
    format: crate::application::lyrics::LyricFormat,
) -> bool {
    use crate::application::lyrics::LyricFormat::*;
    let required = match format {
        Krc | Qrc | Ttml | Yrc => PARSER_VERSION,
        Lys | Eslrc => WORD_SPACING_PARSER_VERSION,
        _ => 0,
    };
    parser_version < required
}

pub(super) enum CacheHit {
    Lyrics(CurrentLyrics),
    MatchedId(crate::TrackId),
}

pub(super) fn read(
    cache_dir: &Path,
    key: &OnlineLyricKey,
    selection: &OnlineSelection,
) -> Option<CacheHit> {
    let mut bytes = Vec::new();
    std::fs::File::open(key.path(cache_dir))
        .ok()?
        .take(MAX_ENTRY_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_ENTRY_BYTES {
        return None;
    }
    let entry: CacheEntry<Vec<LyricLine>> = serde_json::from_slice(&bytes).ok()?;
    crate::application::lyrics::validate_lyric_lines(&entry.lines).ok()?;
    if entry.lines.is_empty()
        || crate::application::lyrics::is_instrumental_placeholder(&entry.lines)
    {
        return None;
    }
    if entry.selection == *selection && !is_stale_cache_entry(entry.parser_version, entry.format) {
        return Some(CacheHit::Lyrics(CurrentLyrics {
            lyrics: entry.lines.into(),
            format: entry.format,
            source: entry.source,
        }));
    }
    match key {
        OnlineLyricKey::Metadata { .. } => entry
            .matched_ncm_id
            .filter(|id| *id != 0)
            .map(crate::TrackId::Ncm)
            .map(CacheHit::MatchedId),
        _ => None,
    }
}

/// Cache failure must not discard successfully resolved display lyrics.
pub(super) fn write(
    cache_dir: &Path,
    key: &OnlineLyricKey,
    selection: &OnlineSelection,
    value: &CurrentLyrics,
    matched_ncm_id: Option<u64>,
) {
    if value.lyrics.is_empty()
        || crate::application::lyrics::is_instrumental_placeholder(&value.lyrics)
        || crate::application::lyrics::validate_lyric_lines(&value.lyrics).is_err()
    {
        return;
    }
    let path = key.path(cache_dir);
    let result = (|| -> Result<(), String> {
        let bytes = serde_json::to_vec(&CacheEntry {
            parser_version: PARSER_VERSION,
            selection: selection.clone(),
            lines: value.lyrics.as_slice(),
            format: value.format,
            source: value.source.clone(),
            matched_ncm_id: matched_ncm_id
                .filter(|_| matches!(key, OnlineLyricKey::Metadata { .. })),
        })
        .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > MAX_ENTRY_BYTES {
            return Err("Lyric cache entry exceeds 2 MiB".into());
        }
        let parent = path.parent().ok_or("Lyric cache directory is missing")?;
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Create lyric cache directory: {error}"))?;
        crate::atomic_file::write(&path, &bytes)
    })();
    if let Err(error) = result {
        log::warn!("Failed to cache lyrics '{}': {error}", path.display());
    }
}

pub(super) fn with_cache_epoch<R>(
    cache_writes: &parking_lot::RwLock<u64>,
    expected_epoch: u64,
    write: impl FnOnce() -> R,
) -> Option<R> {
    let current = cache_writes.try_read()?;
    (*current == expected_epoch).then(write)
}

fn is_metadata_cache_path(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()) == Some("json")
        && path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem.len() == 64 && stem.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn entry_has_matched_ncm_id(entry: &serde_json::Value) -> bool {
    entry
        .get("matched_ncm_id")
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|id| id != 0)
}

pub(super) fn remove_matched_lyrics(path: &Path) -> std::io::Result<bool> {
    if is_metadata_cache_path(path) {
        return match std::fs::remove_file(path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        };
    }
    remove_matching_entry(path, entry_has_matched_ncm_id)
}

pub(super) fn remove_ttml_lyrics(path: &Path) -> std::io::Result<bool> {
    remove_matching_entry(path, |entry| {
        entry.get("format").and_then(serde_json::Value::as_str) == Some("ttml")
    })
}

pub(super) fn lyric_cache_flags(path: &Path) -> std::io::Result<(bool, bool)> {
    let Some(entry) = read_cache_entry(path)? else {
        return Ok((is_metadata_cache_path(path), false));
    };
    let matched = is_metadata_cache_path(path) || entry_has_matched_ncm_id(&entry);
    let ttml = entry.get("format").and_then(serde_json::Value::as_str) == Some("ttml");
    Ok((matched, ttml))
}

fn remove_matching_entry(
    path: &Path,
    matches: impl FnOnce(&serde_json::Value) -> bool,
) -> std::io::Result<bool> {
    if !entry_matches(path, matches)? {
        return Ok(false);
    }
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn entry_matches(
    path: &Path,
    matches: impl FnOnce(&serde_json::Value) -> bool,
) -> std::io::Result<bool> {
    let Some(entry) = read_cache_entry(path)? else {
        return Ok(false);
    };
    Ok(matches(&entry))
}

fn read_cache_entry(path: &Path) -> std::io::Result<Option<serde_json::Value>> {
    let mut bytes = Vec::new();
    match std::fs::File::open(path) {
        Ok(file) => file.take(MAX_ENTRY_BYTES + 1).read_to_end(&mut bytes)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if bytes.len() as u64 > MAX_ENTRY_BYTES {
        return Ok(None);
    }
    let Ok(entry) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Ok(None);
    };
    Ok(Some(entry))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::lyrics::read_embedded_lyric_lines;

    fn track_key(title: &str) -> OnlineLyricKey {
        OnlineLyricKey::Track {
            id: crate::TrackId::Ncm(42),
            metadata: None,
            title: title.into(),
            artist: Some("Artist".into()),
            duration_secs: Some(180),
        }
    }

    #[test]
    fn track_cache_identity_does_not_depend_on_display_metadata() {
        assert_eq!(
            track_key("old title").path(Path::new("cache")),
            track_key("new title").path(Path::new("cache"))
        );
    }

    #[test]
    fn metadata_cache_names_remain_normalized_and_distinct_from_song_ids() {
        let directory = Path::new("cache");
        let first = OnlineLyricKey::from_metadata(Some(" Title "), Some(" ARTIST ")).unwrap();
        let second = OnlineLyricKey::from_metadata(Some("title"), Some("artist")).unwrap();
        assert_eq!(first.path(directory), second.path(directory));
        assert_ne!(first.path(directory), track_key("Title").path(directory));
        assert_eq!(
            track_key("Title").path(directory),
            directory.join("online-lyrics").join("ncm-42.json")
        );
        assert!(OnlineLyricKey::from_metadata(Some(" "), None).is_none());
    }

    #[test]
    fn metadata_cache_hash_is_stable_and_length_delimited() {
        assert_eq!(
            metadata_cache_hash(" Title ", " ARTIST "),
            metadata_cache_hash("title", "artist")
        );
        assert_ne!(
            metadata_cache_hash("ab", "c"),
            metadata_cache_hash("a", "bc")
        );
        assert_eq!(metadata_cache_hash("title", "artist").len(), 64);
    }

    #[test]
    fn clearing_matched_lyrics_removes_the_stale_selected_result() {
        let directory =
            std::env::temp_dir().join(format!("sumi-lyric-match-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("entry.json");
        let entry = serde_json::json!({
            "matched_ncm_id": 42,
            "lines": [{"text": "keep this lyric"}],
            "future_field": {"value": "keep this too"}
        });
        std::fs::write(&path, serde_json::to_vec(&entry).unwrap()).unwrap();

        assert!(remove_matched_lyrics(&path).unwrap());
        assert!(!path.exists());
        assert!(!remove_matched_lyrics(&path).unwrap());

        let metadata_path =
            directory.join(format!("{}.json", metadata_cache_hash("Song", "Singer")));
        std::fs::write(&metadata_path, br#"{"format":"lrc","lines":[]}"#).unwrap();
        assert_eq!(lyric_cache_flags(&metadata_path).unwrap(), (true, false));
        assert!(remove_matched_lyrics(&metadata_path).unwrap());
        assert!(!metadata_path.exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn cache_writer_rejects_a_result_from_before_clear() {
        let cache_writes = parking_lot::RwLock::new(0);
        let wrote = std::sync::atomic::AtomicBool::new(false);

        *cache_writes.write() += 1;
        let accepted = with_cache_epoch(&cache_writes, 0, || {
            wrote.store(true, std::sync::atomic::Ordering::Release);
        });

        assert!(accepted.is_none());
        assert!(!wrote.load(std::sync::atomic::Ordering::Acquire));
    }

    #[test]
    fn ttml_clear_removes_ttml_but_preserves_other_lyric_formats() {
        let directory =
            std::env::temp_dir().join(format!("sumi-lyric-format-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&directory).unwrap();
        let ttml = directory.join("ttml.json");
        let lrc = directory.join("lrc.json");
        std::fs::write(&ttml, br#"{"format":"ttml","lines":[]}"#).unwrap();
        std::fs::write(&lrc, br#"{"format":"lrc","lines":[]}"#).unwrap();

        assert!(remove_ttml_lyrics(&ttml).unwrap());
        assert!(!ttml.exists());
        assert!(!remove_ttml_lyrics(&lrc).unwrap());
        assert!(lrc.exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn corrupt_oversized_and_empty_entries_are_misses_and_writes_replace_atomically() {
        let directory =
            std::env::temp_dir().join(format!("sumi-lyric-cache-{}", rand::random::<u64>()));
        let key = track_key("Title");
        let selection = OnlineSelection::from(super::super::LyricResolutionOptions::default());
        let value = |text| CurrentLyrics {
            lyrics: read_embedded_lyric_lines(text).into(),
            source: Some("amll:ncm:ttml".into()),
            format: crate::application::lyrics::LyricFormat::Ttml,
        };
        let assert_cached_text = |text| {
            let Some(CacheHit::Lyrics(value)) = read(&directory, &key, &selection) else {
                panic!("expected cached lyrics");
            };
            assert_eq!(value.lyrics[0].text, text);
            assert_eq!(value.source.as_deref(), Some("amll:ncm:ttml"));
            assert_eq!(value.format, crate::application::lyrics::LyricFormat::Ttml);
        };
        let first = value("[00:01.00]first");
        write(&directory, &key, &selection, &first, None);
        assert_cached_text("first");
        write(
            &directory,
            &key,
            &selection,
            &value("[00:02.00]replacement"),
            None,
        );
        assert_cached_text("replacement");
        let mut changed = selection.clone();
        changed.source_order.reverse();
        assert!(read(&directory, &key, &changed).is_none());
        changed = selection.clone();
        changed.format_order.reverse();
        assert!(read(&directory, &key, &changed).is_none());
        changed = selection.clone();
        changed.amll_mirror = Some(String::new());
        assert!(read(&directory, &key, &changed).is_none());
        write(&directory, &key, &changed, &first, None);
        changed.amll_mirror = Some("https://mirror.example/%s".into());
        assert!(read(&directory, &key, &changed).is_none());
        assert_eq!(
            std::fs::read_dir(directory.join("online-lyrics"))
                .unwrap()
                .count(),
            1
        );
        std::fs::write(
            key.path(&directory),
            serde_json::to_vec(first.lyrics.as_slice()).unwrap(),
        )
        .unwrap();
        assert!(read(&directory, &key, &selection).is_none());
        for bytes in [
            b"broken".to_vec(),
            b"[]".to_vec(),
            vec![b' '; MAX_ENTRY_BYTES as usize + 1],
        ] {
            std::fs::write(key.path(&directory), bytes).unwrap();
            assert!(read(&directory, &key, &selection).is_none());
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn reparses_previously_misaligned_krc_even_if_it_had_translation() {
        use crate::application::lyrics::LyricFormat;
        assert!(is_stale_cache_entry(4, LyricFormat::Krc));
        assert!(!is_stale_cache_entry(PARSER_VERSION, LyricFormat::Krc));
    }

    #[test]
    fn stale_unversioned_word_timed_cache_entries_reparse_while_keeping_lrc_and_matched_ids() {
        let directory =
            std::env::temp_dir().join(format!("sumi-lyric-spacing-{}", rand::random::<u64>()));
        let selection = OnlineSelection::from(super::super::LyricResolutionOptions::default());
        let track = track_key("Because we are tiny in this world");
        let metadata = OnlineLyricKey::from_metadata(
            Some("Because we are tiny in this world"),
            Some("Artist"),
        )
        .unwrap();

        let write_legacy = |key: &OnlineLyricKey, format: &str, matched_ncm_id: Option<u64>| {
            let path = key.path(&directory);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let entry = serde_json::json!({
                "selection": selection,
                "lines": [{"time": 1.0, "end_time": 2.0, "text": "Becausewearetinyinthisworld"}],
                "format": format,
                "source": "ncm:yrc",
                "matched_ncm_id": matched_ncm_id,
            });
            std::fs::write(path, serde_json::to_vec(&entry).unwrap()).unwrap();
        };

        write_legacy(&track, "yrc", None);
        assert!(read(&directory, &track, &selection).is_none());

        write_legacy(&metadata, "yrc", Some(99));
        assert!(matches!(
            read(&directory, &metadata, &selection),
            Some(CacheHit::MatchedId(crate::TrackId::Ncm(99)))
        ));

        write_legacy(&track, "lrc", None);
        assert!(matches!(
            read(&directory, &track, &selection),
            Some(CacheHit::Lyrics(_))
        ));

        let krc_v2_path = track.path(&directory);
        let krc_v2 = serde_json::json!({
            "parser_version": WORD_SPACING_PARSER_VERSION,
            "selection": selection,
            "lines": [{"time": 1.0, "end_time": 2.0, "text": "Untranslated KRC"}],
            "format": "krc",
            "source": "kugou:krc",
        });
        std::fs::write(&krc_v2_path, serde_json::to_vec(&krc_v2).unwrap()).unwrap();
        assert!(read(&directory, &track, &selection).is_none());

        std::fs::remove_dir_all(directory).unwrap();
    }
}
