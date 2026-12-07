//! File replacement and scan publication share a gate independent of SQLite reads.
use super::{
    AppDatabase, DbError, LibraryRootSourceKind, MediaCodecUpdate, MediaMetadataScanInput,
    now_epoch_secs_i64,
};
use crate::{decoder::TrackMetadata, metadata::editor::Snapshot};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum TagEditError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("Only files in an authorized local library can be edited")]
    NotEditable,
    #[error("CUE virtual tracks cannot write physical file tags")]
    CueVirtualTrack,
    #[error("File is outside its authorized library root")]
    InvalidPath,
    #[error("Linked or reparse paths cannot be edited")]
    LinkedPath,
    #[error("File escaped its library root")]
    OutsideRoot,
    #[error("File metadata operation failed: {0}")]
    FileIo(#[from] std::io::Error),
    #[error("File authorization changed")]
    AuthorizationChanged,
    #[error("File verification failed: {0}")]
    FileVerification(String),
    #[error("File operation failed: {0}")]
    FileOperation(String),
}

pub(crate) struct TagTarget {
    pub path: String,
    pub root: String,
}

impl TagTarget {
    pub(crate) fn regular_path(&self) -> Result<PathBuf, TagEditError> {
        if self.path.contains(crate::cue_sheet::VIRTUAL_SOURCE_MARKER) {
            return Err(TagEditError::CueVirtualTrack);
        }
        let path = Path::new(&self.path);
        let root = Path::new(&self.root);
        // Playback stores canonical Windows paths (including the verbatim prefix),
        // while roots can retain their original spelling. Compare resolved paths.
        if !path.is_absolute() || !root.is_absolute() {
            return Err(TagEditError::InvalidPath);
        }
        for ancestor in path.ancestors() {
            let meta = std::fs::symlink_metadata(ancestor)?;
            if meta.file_type().is_symlink() {
                return Err(TagEditError::LinkedPath);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(TagEditError::LinkedPath);
                }
            }
        }
        let canonical = path.canonicalize()?;
        let root = root.canonicalize()?;
        if !canonical.starts_with(root) {
            return Err(TagEditError::OutsideRoot);
        }
        Ok(canonical)
    }
}

fn target(conn: &Connection, id: &str) -> Result<TagTarget, TagEditError> {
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
    .map_err(|source| DbError::sqlite("resolve editable library item", source))?
    .ok_or(TagEditError::NotEditable)
}

impl AppDatabase {
    pub(crate) fn repair_tag_edit(
        &self,
        original: &Snapshot,
        saved: &crate::metadata::editor::Version,
        metadata: &TrackMetadata,
    ) -> Result<(), TagEditError> {
        self.commit_tag_edit(original, metadata, |target| {
            if target.regular_path()? != original.path {
                return Err(TagEditError::AuthorizationChanged);
            }
            saved
                .verify(&original.path)
                .map_err(TagEditError::FileVerification)
        })?
    }
    pub(crate) fn tag_target(&self, id: &str) -> Result<TagTarget, TagEditError> {
        let conn = self.read_snapshot("resolving editable library item")?;
        target(&conn, id)
    }

    /// Outer failure means the original was not replaced. An inner failure means
    /// the file is saved and the database requires repair; never report it as an
    /// unsaved edit. No file copying or tag parsing runs under this writer lock.
    pub(crate) fn commit_tag_edit(
        &self,
        original: &Snapshot,
        metadata: &TrackMetadata,
        replace: impl FnOnce(TagTarget) -> Result<(), TagEditError>,
    ) -> Result<Result<(), TagEditError>, TagEditError> {
        let _publication = self.media_publication()?;
        let mut conn = self.connection("committing tag edit")?;
        let authorized = target(&conn, &original.media_id)?;
        let tx = conn
            .transaction()
            .map_err(|source| DbError::sqlite("begin tag edit metadata transaction", source))?;
        replace(authorized)?;
        let indexed = (|| -> Result<(), TagEditError> {
            let version = crate::metadata::editor::Version::read(&original.path)
                .map_err(TagEditError::FileVerification)?;
            let mtime = version
                .modified
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|error| TagEditError::FileVerification(error.to_string()))?
                .as_millis() as f64;
            // Explicit cover removal must also retire the previous cached bytes.
            tx.execute(
                "DELETE FROM cover_art_cache WHERE media_id = ?1",
                [&original.media_id],
            )
            .map_err(|source| DbError::sqlite("remove edited cover art cache", source))?;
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
            )?;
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
            .map_err(|source| DbError::sqlite("update edited media metadata", source))?;
            tx.commit()
                .map_err(|source| DbError::sqlite("commit tag edit metadata", source))?;
            Ok(())
        })();
        Ok(indexed)
    }
}
