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
                use std::{
                    collections::hash_map::DefaultHasher,
                    hash::{Hash, Hasher},
                };
                let mut hasher = DefaultHasher::new();
                title.trim().to_lowercase().hash(&mut hasher);
                artist
                    .as_deref()
                    .unwrap_or("")
                    .trim()
                    .to_lowercase()
                    .hash(&mut hasher);
                format!("{:016x}.json", hasher.finish())
            }
        };
        cache_dir
            .join(crate::application::cache::LYRIC_DIRECTORY)
            .join(name)
    }
}

#[derive(Deserialize, Serialize)]
struct CacheEntry<T> {
    selection: OnlineSelection,
    lines: T,
    format: crate::application::lyrics::LyricFormat,
    source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    matched_ncm_id: Option<u64>,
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
    if entry.lines.is_empty() {
        return None;
    }
    if entry.selection == *selection {
        return Some(CacheHit::Lyrics(CurrentLyrics {
            lyrics: entry.lines,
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
        || crate::application::lyrics::validate_lyric_lines(&value.lyrics).is_err()
    {
        return;
    }
    let path = key.path(cache_dir);
    let result = (|| -> Result<(), String> {
        let bytes = serde_json::to_vec(&CacheEntry {
            selection: selection.clone(),
            lines: &value.lyrics,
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

pub(super) fn clear_matched_id(path: &Path) -> std::io::Result<bool> {
    let mut bytes = Vec::new();
    match std::fs::File::open(path) {
        Ok(file) => file.take(MAX_ENTRY_BYTES + 1).read_to_end(&mut bytes)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if bytes.len() as u64 > MAX_ENTRY_BYTES {
        return Ok(false);
    }
    let Ok(mut entry) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Ok(false);
    };
    let Some(object) = entry.as_object_mut() else {
        return Ok(false);
    };
    if object
        .get("matched_ncm_id")
        .and_then(serde_json::Value::as_u64)
        .is_none()
    {
        return Ok(false);
    }
    object.remove("matched_ncm_id");
    let bytes = serde_json::to_vec(&entry).map_err(std::io::Error::other)?;
    crate::atomic_file::write(path, &bytes).map_err(std::io::Error::other)?;
    Ok(true)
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
    fn clearing_matched_id_preserves_cached_lyrics_and_unknown_fields() {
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

        assert!(clear_matched_id(&path).unwrap());
        let cleared: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(cleared.get("matched_ncm_id").is_none());
        assert_eq!(cleared["lines"][0]["text"], "keep this lyric");
        assert_eq!(cleared["future_field"]["value"], "keep this too");
        assert!(!clear_matched_id(&path).unwrap());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn corrupt_oversized_and_empty_entries_are_misses_and_writes_replace_atomically() {
        let directory =
            std::env::temp_dir().join(format!("sumi-lyric-cache-{}", rand::random::<u64>()));
        let key = track_key("Title");
        let selection = OnlineSelection::from(super::super::LyricResolutionOptions::default());
        let value = |text| CurrentLyrics {
            lyrics: read_embedded_lyric_lines(text),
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
            serde_json::to_vec(&first.lyrics).unwrap(),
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
}
