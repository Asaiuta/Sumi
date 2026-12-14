use std::path::{Path, PathBuf};

pub(in crate::application) const LOCAL_SCAN_EMBEDDED_COVER_FILE_CACHE_MIN_BYTES: usize = 64 * 1024;
const COVER_NAMES: &[&str] = &["cover", "folder", "front", "album"];
const COVER_EXTENSIONS: &[(&str, &str)] = &[
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("png", "image/png"),
    ("webp", "image/webp"),
];

pub(in crate::application) struct LocalCoverArtFile {
    pub(in crate::application) path: String,
    pub(in crate::application) mime_type: Option<String>,
    pub(in crate::application) byte_len: u64,
}

struct ExternalCoverFile {
    path: PathBuf,
    mime_type: String,
    byte_len: u64,
}

fn external_cover_file_for_media(path: &Path, max_bytes: u64) -> Option<ExternalCoverFile> {
    let dir = path.parent()?;
    let stem = path.file_stem().and_then(|value| value.to_str());
    let mut stem_candidates = Vec::with_capacity(COVER_EXTENSIONS.len());
    if let Some(stem) = stem {
        for (ext, _) in COVER_EXTENSIONS {
            let candidate = dir.join(format!("{}.{}", stem, ext));
            if let Some(cover) = external_cover_file_for_candidate(&candidate, max_bytes) {
                return Some(cover);
            }
            stem_candidates.push(candidate);
        }
    }
    for name in COVER_NAMES {
        for (ext, _) in COVER_EXTENSIONS {
            let candidate = dir.join(format!("{}.{}", name, ext));
            if stem_candidates.contains(&candidate) {
                continue;
            }
            if let Some(cover) = external_cover_file_for_candidate(&candidate, max_bytes) {
                return Some(cover);
            }
        }
    }

    None
}

fn external_cover_file_for_candidate(
    candidate: &Path,
    max_bytes: u64,
) -> Option<ExternalCoverFile> {
    let metadata = std::fs::metadata(candidate).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let byte_len = metadata.len();
    if byte_len > max_bytes {
        log::warn!(
            "Skipping external cover '{}' because it is {} bytes (limit: {} bytes)",
            candidate.display(),
            byte_len,
            max_bytes
        );
        return None;
    }

    let ext = candidate
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = COVER_EXTENSIONS
        .iter()
        .find(|(candidate_ext, _)| *candidate_ext == ext)
        .map(|(_, mime)| (*mime).to_string())
        .unwrap_or_else(|| "application/octet-stream".to_string());
    Some(ExternalCoverFile {
        path: candidate.to_path_buf(),
        mime_type: mime,
        byte_len,
    })
}

fn external_cover_for_media(path: &Path, max_bytes: u64) -> Option<(Vec<u8>, String)> {
    let cover = external_cover_file_for_media(path, max_bytes)?;
    match std::fs::read(&cover.path) {
        Ok(bytes) => Some((bytes, cover.mime_type)),
        Err(e) => {
            log::warn!(
                "Failed to read external cover '{}': {}",
                cover.path.display(),
                e
            );
            None
        }
    }
}

pub(in crate::application) fn persist_local_scan_cover_art(
    cache_dir: &Path,
    canonical_path: &str,
    metadata: &mut crate::decoder::TrackMetadata,
) -> Option<LocalCoverArtFile> {
    let bytes = metadata.cover_art.as_ref()?;
    if bytes.len() < LOCAL_SCAN_EMBEDDED_COVER_FILE_CACHE_MIN_BYTES {
        return None;
    }
    let mime_type = metadata.cover_art_mime.clone();
    let extension = cover_cache_extension(mime_type.as_deref());
    let file_name = format!("{}.{}", cover_cache_key(canonical_path), extension);
    let file_path = cache_dir.join(file_name);
    if let Err(e) = std::fs::create_dir_all(cache_dir) {
        log::warn!(
            "Falling back to database cover storage because cover cache dir '{}' could not be created: {}",
            cache_dir.display(),
            e
        );
        return None;
    }
    if let Err(e) = std::fs::write(&file_path, bytes) {
        log::warn!(
            "Falling back to database cover storage because cover cache file '{}' could not be written: {}",
            file_path.display(),
            e
        );
        return None;
    }

    let byte_len = bytes.len() as u64;
    metadata.cover_art = None;
    Some(LocalCoverArtFile {
        path: file_path.to_string_lossy().to_string(),
        mime_type,
        byte_len,
    })
}

pub(in crate::application) fn scan_cover_art_file_reference(
    path: &Path,
    canonical_path: &str,
    metadata: &mut crate::decoder::TrackMetadata,
    max_bytes: u64,
    cache_dir: &Path,
) -> Option<LocalCoverArtFile> {
    if metadata.cover_art.is_some() {
        return persist_local_scan_cover_art(cache_dir, canonical_path, metadata);
    }
    let cover = external_cover_file_for_media(path, max_bytes)?;
    metadata.cover_art_mime = Some(cover.mime_type.clone());
    Some(LocalCoverArtFile {
        path: cover.path.to_string_lossy().to_string(),
        mime_type: Some(cover.mime_type),
        byte_len: cover.byte_len,
    })
}

fn cover_cache_key(canonical_path: &str) -> String {
    use sha2::{Digest, Sha256};

    let media_id = crate::app_database::media_id_for_path(canonical_path);
    let mut hasher = Sha256::new();
    hasher.update(media_id.as_bytes());
    hex::encode(hasher.finalize())
}

fn cover_cache_extension(mime_type: Option<&str>) -> &'static str {
    match mime_type.unwrap_or("").to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        _ => "bin",
    }
}

pub(in crate::application) fn cached_cover_file_is_available(file_path: Option<&str>) -> bool {
    file_path.is_none_or(|path| Path::new(path).is_file())
}

pub(in crate::application) fn metadata_with_external_cover(
    path: &Path,
    metadata: &crate::decoder::TrackMetadata,
    max_bytes: u64,
) -> crate::decoder::TrackMetadata {
    if metadata.cover_art.is_some() {
        return metadata.clone();
    }
    let Some((bytes, mime)) = external_cover_for_media(path, max_bytes) else {
        return metadata.clone();
    };
    let mut next = metadata.clone();
    next.cover_art = Some(bytes);
    next.cover_art_mime = Some(mime);
    next
}

#[cfg(test)]
mod tests {
    use super::{
        LOCAL_SCAN_EMBEDDED_COVER_FILE_CACHE_MIN_BYTES, external_cover_for_media,
        metadata_with_external_cover, persist_local_scan_cover_art,
    };
    use std::fs;

    fn unique_temp_dir(name: &str) -> std::path::PathBuf {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "audio_player_local_cover_{}_{}_{}",
            name,
            std::process::id(),
            suffix
        ))
    }

    #[test]
    fn metadata_with_external_cover_uses_sidecar_art_when_missing() {
        let temp_dir = unique_temp_dir("cover");
        let _ = fs::create_dir_all(&temp_dir);

        let cover_path = temp_dir.join("cover.jpg");
        fs::write(&cover_path, [1_u8, 2, 3, 4]).unwrap();

        let track_path = temp_dir.join("song.flac");
        let metadata = crate::decoder::TrackMetadata::default();

        let enriched = metadata_with_external_cover(&track_path, &metadata, 1024);

        assert_eq!(enriched.cover_art.as_deref(), Some(&[1_u8, 2, 3, 4][..]));
        assert_eq!(enriched.cover_art_mime.as_deref(), Some("image/jpeg"));
        assert_eq!(
            external_cover_for_media(&track_path, 1024),
            Some((vec![1_u8, 2, 3, 4], "image/jpeg".to_string()))
        );

        let _ = fs::remove_file(cover_path);
        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn stem_sidecar_keeps_priority_over_shared_cover_name() {
        let temp_dir = unique_temp_dir("cover_priority");
        fs::create_dir_all(&temp_dir).unwrap();
        let track_path = temp_dir.join("song.flac");
        fs::write(temp_dir.join("song.png"), [1_u8, 2]).unwrap();
        fs::write(temp_dir.join("cover.jpg"), [3_u8, 4]).unwrap();

        assert_eq!(
            external_cover_for_media(&track_path, 1024),
            Some((vec![1_u8, 2], "image/png".to_string()))
        );

        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn metadata_with_external_cover_skips_sidecar_art_over_budget() {
        let temp_dir = unique_temp_dir("large_cover");
        let _ = fs::create_dir_all(&temp_dir);

        let cover_path = temp_dir.join("cover.jpg");
        fs::write(&cover_path, [1_u8, 2, 3, 4]).unwrap();

        let track_path = temp_dir.join("song.flac");
        let metadata = crate::decoder::TrackMetadata::default();

        let enriched = metadata_with_external_cover(&track_path, &metadata, 3);

        assert!(enriched.cover_art.is_none());
        assert!(external_cover_for_media(&track_path, 3).is_none());

        let _ = fs::remove_file(cover_path);
        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn persist_local_scan_cover_art_writes_cache_file_and_strips_db_blob_payload() {
        let temp_dir = unique_temp_dir("cover_cache");
        let cache_dir = temp_dir.join("cache");
        let cover_bytes = vec![5_u8; LOCAL_SCAN_EMBEDDED_COVER_FILE_CACHE_MIN_BYTES];
        let mut metadata = crate::decoder::TrackMetadata {
            cover_art: Some(cover_bytes.clone()),
            cover_art_mime: Some("image/png".to_string()),
            ..crate::decoder::TrackMetadata::default()
        };

        let cover = persist_local_scan_cover_art(
            &cache_dir,
            "D:/Music/Artist/Album/Track.flac",
            &mut metadata,
        )
        .expect("cover file should be cached");

        assert!(metadata.cover_art.is_none());
        assert_eq!(metadata.cover_art_mime.as_deref(), Some("image/png"));
        assert_eq!(
            cover.byte_len,
            LOCAL_SCAN_EMBEDDED_COVER_FILE_CACHE_MIN_BYTES as u64
        );
        assert_eq!(cover.mime_type.as_deref(), Some("image/png"));
        assert!(cover.path.ends_with(".png"));
        assert_eq!(fs::read(&cover.path).unwrap(), cover_bytes);

        let _ = fs::remove_dir_all(temp_dir);
    }
}
