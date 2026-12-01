//! File replacement and scan publication share the existing database writer gate.
use super::{
    now_epoch_secs_i64, AppDatabase, LibraryRootSourceKind, MediaCodecUpdate,
    MediaMetadataScanInput,
};
use crate::{decoder::TrackMetadata, metadata::editor::Snapshot};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};

pub(crate) struct TagTarget {
    pub path: String,
    pub root: String,
}

impl TagTarget {
    pub(crate) fn regular_path(&self) -> Result<PathBuf, String> {
        if self.path.contains(crate::cue_sheet::VIRTUAL_SOURCE_MARKER) {
            return Err("CUE virtual tracks cannot write physical file tags".into());
        }
        let path = Path::new(&self.path);
        let root = Path::new(&self.root);
        // Playback stores canonical Windows paths (including the verbatim prefix),
        // while roots can retain their original spelling. Compare resolved paths.
        if !path.is_absolute() || !root.is_absolute() {
            return Err("File is outside its authorized library root".into());
        }
        for ancestor in path.ancestors() {
            let meta = std::fs::symlink_metadata(ancestor).map_err(|e| e.to_string())?;
            if meta.file_type().is_symlink() {
                return Err("Linked paths cannot be edited".into());
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err("Reparse paths cannot be edited".into());
                }
            }
        }
        let canonical = path.canonicalize().map_err(|e| e.to_string())?;
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        if !canonical.starts_with(root) {
            return Err("File escaped its library root".into());
        }
        Ok(canonical)
    }
}

fn target(conn: &Connection, id: &str) -> Result<TagTarget, String> {
    conn.query_row(
        "SELECT m.source_path, r.source_path FROM media_items m
         JOIN library_root_memberships x ON x.media_id = m.media_id
         JOIN library_roots r ON r.root_id = x.root_id
         WHERE m.media_id = ?1 AND m.source_kind = 'local' AND r.source_kind = ?2
         ORDER BY length(r.source_path) DESC LIMIT 1",
        params![id, LibraryRootSourceKind::Local.as_db_str()],
        |row| {
            Ok(TagTarget {
                path: row.get(0)?,
                root: row.get(1)?,
            })
        },
    )
    .optional()
    .map_err(|e| format!("Resolve editable library item: {e}"))?
    .ok_or_else(|| "Only files in an authorized local library can be edited".into())
}

impl AppDatabase {
    pub(crate) fn repair_tag_edit(
        &self,
        original: &Snapshot,
        saved: &crate::metadata::editor::Version,
        metadata: &TrackMetadata,
    ) -> Result<(), String> {
        self.commit_tag_edit(original, metadata, |target| {
            if target.regular_path()? != original.path {
                return Err("File authorization changed".into());
            }
            saved.verify(&original.path)
        })?
    }
    pub(crate) fn tag_target(&self, id: &str) -> Result<TagTarget, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        target(&conn, id)
    }

    /// Outer failure means the original was not replaced. An inner failure means
    /// the file is saved and the database requires repair; never report it as an
    /// unsaved edit. No file copying or tag parsing runs under this writer lock.
    pub(crate) fn commit_tag_edit(
        &self,
        original: &Snapshot,
        metadata: &TrackMetadata,
        replace: impl FnOnce(TagTarget) -> Result<(), String>,
    ) -> Result<Result<(), String>, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let authorized = target(&conn, &original.media_id)?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Begin metadata update: {e}"))?;
        replace(authorized)?;
        let indexed = (|| {
            let version = crate::metadata::editor::Version::read(&original.path)?;
            let mtime = version
                .modified
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_millis() as f64;
            // Explicit cover removal must also retire the previous cached bytes.
            tx.execute(
                "DELETE FROM cover_art_cache WHERE media_id = ?1",
                [&original.media_id],
            )
            .map_err(|e| e.to_string())?;
            super::media_items::update_media_metadata_in_conn(
                &tx,
                &original.media_id,
                &MediaMetadataScanInput {
                    source_path: &original.path.to_string_lossy(),
                    metadata,
                    duration_secs: None,
                    sample_rate: None,
                    channels: None,
                    bitrate_bps: None,
                    bits_per_sample: None,
                    mtime: Some(mtime),
                    created_at: None,
                    size_bytes: Some(version.size),
                    codec: MediaCodecUpdate::Unchanged,
                    cover_art_file: None,
                },
                now_epoch_secs_i64(),
            )
            .map_err(|error| error.to_string())?;
            // Normal playback reads preserve empty online metadata. User edits
            // instead need authoritative clears, without changing that policy.
            tx.execute(
                "UPDATE media_items SET title = ?2, artist = ?3, album = ?4 WHERE media_id = ?1",
                params![
                    original.media_id,
                    metadata.title,
                    metadata.artist,
                    metadata.album
                ],
            )
            .map_err(|e| e.to_string())?;
            tx.commit()
                .map_err(|e| format!("Commit edited metadata: {e}"))
        })();
        Ok(indexed)
    }
}
