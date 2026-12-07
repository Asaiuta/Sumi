//! Stable-ID cache for provider lyrics; legacy local-metadata keys stay readable.
use crate::application::lyrics::{LyricLine, OnlineLyricFormat};
use crate::track_metadata::ProviderTrackMetadata;
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

const MAX_ENTRY_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum OnlineLyricKey {
    Track(crate::TrackId),
    CatalogTrack {
        id: crate::TrackId,
        metadata: Option<ProviderTrackMetadata>,
        title: String,
        artist: Option<String>,
        duration_secs: Option<u64>,
    },
    Metadata {
        title: String,
        artist: Option<String>,
    },
}

impl OnlineLyricKey {
    pub(super) fn requires_ncm_account(&self) -> bool {
        matches!(self, Self::Track(_) | Self::Metadata { .. })
    }

    pub(super) fn from_metadata(title: Option<&str>, artist: Option<&str>) -> Option<Self> {
        let title = title.map(str::trim).filter(|title| !title.is_empty())?;
        Some(Self::Metadata {
            title: title.to_owned(),
            artist: artist
                .map(str::trim)
                .filter(|artist| !artist.is_empty())
                .map(str::to_owned),
        })
    }

    fn path(&self, cache_dir: &Path) -> PathBuf {
        let name = match self {
            Self::Track(id) | Self::CatalogTrack { id, .. } => {
                format!("{}-{}.json", id.provider(), id.local())
            }
            Self::Metadata { title, artist } => {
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

    fn selection_order(&self, format_order: &[OnlineLyricFormat]) -> Vec<OnlineLyricFormat> {
        match self {
            Self::Track(_) | Self::Metadata { .. } => {
                OnlineLyricFormat::complete_order(format_order)
            }
            Self::CatalogTrack { .. } => Vec::new(),
        }
    }
}

#[derive(Deserialize, Serialize)]
struct CacheEntry<T> {
    format_order: Vec<OnlineLyricFormat>,
    lines: T,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredLyrics {
    WithOrder(CacheEntry<Vec<LyricLine>>),
    Legacy(Vec<LyricLine>),
}

pub(super) fn read(
    cache_dir: &Path,
    key: &OnlineLyricKey,
    format_order: &[OnlineLyricFormat],
) -> Option<Vec<LyricLine>> {
    let mut bytes = Vec::new();
    std::fs::File::open(key.path(cache_dir))
        .ok()?
        .take(MAX_ENTRY_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_ENTRY_BYTES {
        return None;
    }
    let expected = key.selection_order(format_order);
    let lines = match serde_json::from_slice(&bytes).ok()? {
        StoredLyrics::WithOrder(entry) if entry.format_order == expected => entry.lines,
        // Legacy NetEase entries were written with the default parser order.
        StoredLyrics::Legacy(lines)
            if expected.is_empty() || expected == OnlineLyricFormat::DEFAULT_ORDER =>
        {
            lines
        }
        _ => return None,
    };
    crate::application::lyrics::validate_lyric_lines(&lines).ok()?;
    (!lines.is_empty()).then_some(lines)
}

/// Cache failure must not discard successfully resolved display lyrics.
pub(super) fn write(
    cache_dir: &Path,
    key: &OnlineLyricKey,
    format_order: &[OnlineLyricFormat],
    lines: &[LyricLine],
) {
    if lines.is_empty() || crate::application::lyrics::validate_lyric_lines(lines).is_err() {
        return;
    }
    let path = key.path(cache_dir);
    let result = (|| -> Result<(), String> {
        let bytes = serde_json::to_vec(&CacheEntry {
            format_order: key.selection_order(format_order),
            lines,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::lyrics::read_embedded_lyric_lines;

    #[test]
    fn metadata_cache_names_remain_normalized_and_distinct_from_song_ids() {
        let directory = Path::new("cache");
        let first = OnlineLyricKey::from_metadata(Some(" Title "), Some(" ARTIST ")).unwrap();
        let second = OnlineLyricKey::from_metadata(Some("title"), Some("artist")).unwrap();
        assert_eq!(first.path(directory), second.path(directory));
        assert_ne!(
            first.path(directory),
            OnlineLyricKey::Track(crate::TrackId::Ncm(42)).path(directory)
        );
        assert_eq!(
            OnlineLyricKey::Track(crate::TrackId::Ncm(42)).path(directory),
            directory.join("online-lyrics").join("ncm-42.json")
        );
        assert!(OnlineLyricKey::from_metadata(Some(" "), None).is_none());
    }

    #[test]
    fn corrupt_oversized_and_empty_entries_are_misses_and_writes_replace_atomically() {
        let directory =
            std::env::temp_dir().join(format!("sumi-lyric-cache-{}", rand::random::<u64>()));
        let key = OnlineLyricKey::Track(crate::TrackId::Ncm(42));
        let lines = read_embedded_lyric_lines("[00:01.00]first");
        write(&directory, &key, &[], &lines);
        assert_eq!(read(&directory, &key, &[]).unwrap()[0].text, "first");
        write(
            &directory,
            &key,
            &[],
            &read_embedded_lyric_lines("[00:02.00]replacement"),
        );
        assert_eq!(read(&directory, &key, &[]).unwrap()[0].text, "replacement");
        assert_eq!(
            std::fs::read_dir(directory.join("online-lyrics"))
                .unwrap()
                .count(),
            1
        );
        std::fs::write(key.path(&directory), serde_json::to_vec(&lines).unwrap()).unwrap();
        assert_eq!(read(&directory, &key, &[]).unwrap()[0].text, "first");
        assert!(read(&directory, &key, &[OnlineLyricFormat::Lrc]).is_none());
        for bytes in [
            b"broken".to_vec(),
            b"[]".to_vec(),
            vec![b' '; MAX_ENTRY_BYTES as usize + 1],
        ] {
            std::fs::write(key.path(&directory), bytes).unwrap();
            assert!(read(&directory, &key, &[]).is_none());
        }
        std::fs::remove_dir_all(directory).unwrap();
    }
}
