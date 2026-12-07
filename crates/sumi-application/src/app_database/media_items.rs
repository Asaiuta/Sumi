use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::decoder::TrackMetadata;

use super::library_memberships::reconcile_library_membership_identity;
use super::online_track_sources::online_track_source_from_row;
use super::{
    AppDatabase, CoverArtRecord, DbError, DbResult, MediaCodecUpdate, MediaItemRecord,
    MediaMetadataBatchWriteError, MediaMetadataBatchWriteReport, MediaMetadataRecordError,
    MediaMetadataScanInput, media_id_for_path, media_item_from_row, now_epoch_secs_i64,
};

impl AppDatabase {
    pub fn record_media_stub(&self, source_path: &str) -> DbResult<String> {
        let media_id = media_id_for_path(source_path);
        let source_kind = media_source_kind(source_path);
        let mut conn = self.connection("recording media stub")?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| DbError::sqlite("begin media item transaction", source))?;
        record_media_stub_statements(
            &tx,
            &media_id,
            source_path,
            source_kind,
            now_epoch_secs_i64(),
        )?;
        tx.commit()
            .map_err(|source| DbError::sqlite("commit media item transaction", source))?;
        Ok(media_id)
    }

    pub fn record_media_metadata(
        &self,
        source_path: &str,
        metadata: &TrackMetadata,
        duration_secs: Option<f64>,
        sample_rate: Option<u32>,
        channels: Option<usize>,
    ) -> DbResult<String> {
        self.record_media_metadata_with_scan_info(crate::app_database::MediaMetadataScanInput {
            source_path,
            metadata,
            duration_secs,
            sample_rate,
            channels,
            bitrate_bps: None,
            bits_per_sample: None,
            mtime: None,
            created_at: None,
            size_bytes: None,
            codec: crate::app_database::MediaCodecUpdate::Unchanged,
            cover_art_file: None,
        })
    }

    pub fn record_media_metadata_with_scan_info(
        &self,
        input: MediaMetadataScanInput<'_>,
    ) -> DbResult<String> {
        let mut conn = self.connection("recording media metadata")?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| DbError::sqlite("begin media metadata transaction", source))?;
        let result = record_media_metadata_savepoint(&tx, |conn| {
            record_media_metadata_with_scan_info_in_conn(conn, &input, now_epoch_secs_i64())
        })?;
        tx.commit()
            .map_err(|source| DbError::sqlite("commit media metadata transaction", source))?;
        result
    }

    pub fn record_media_metadata_batch_with_scan_info(
        &self,
        records: &[MediaMetadataScanInput<'_>],
    ) -> DbResult<Vec<Result<String, MediaMetadataRecordError>>> {
        if records.is_empty() {
            return Ok(Vec::new());
        }

        let mut conn = self.connection("recording media metadata batch")?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| DbError::sqlite("begin media metadata batch transaction", source))?;
        let now = now_epoch_secs_i64();
        let mut results = Vec::with_capacity(records.len());

        for record in records {
            let result = record_media_metadata_savepoint(&tx, |conn| {
                record_media_metadata_with_scan_info_in_conn(conn, record, now)
            })?;
            results.push(result.map_err(MediaMetadataRecordError::from));
        }

        tx.commit()
            .map_err(|source| DbError::sqlite("commit media metadata batch transaction", source))?;
        Ok(results)
    }

    pub fn record_local_scan_metadata_batch(
        &self,
        records: &[MediaMetadataScanInput<'_>],
    ) -> DbResult<MediaMetadataBatchWriteReport> {
        if records.is_empty() {
            return Ok(MediaMetadataBatchWriteReport {
                results: Vec::new(),
                fallback_count: 0,
            });
        }
        let mut conn = self.connection("recording local scan metadata batch")?;
        Self::record_local_scan_metadata_batch_locked(&mut conn, records, &[])
    }

    /// Serialize validation/publication with tag replacement without holding SQLite
    /// during filesystem checks. Queued results cannot overwrite completed edits.
    pub(crate) fn record_local_scan_metadata_batch_checked_with_cover_cleanup(
        &self,
        records: &[MediaMetadataScanInput<'_>],
        clear_cover_art_source_paths: &[String],
        validate: impl FnOnce() -> Result<(), String>,
    ) -> Result<MediaMetadataBatchWriteReport, MediaMetadataBatchWriteError> {
        if records.is_empty() {
            return Ok(MediaMetadataBatchWriteReport {
                results: Vec::new(),
                fallback_count: 0,
            });
        }

        let _publication = self.media_publication()?;
        validate().map_err(MediaMetadataBatchWriteError::Validation)?;
        let mut conn = self.connection("recording local scan metadata batch")?;
        Self::record_local_scan_metadata_batch_locked(
            &mut conn,
            records,
            clear_cover_art_source_paths,
        )
        .map_err(MediaMetadataBatchWriteError::Database)
    }

    pub fn record_external_media_metadata(
        &self,
        source_path: &str,
        title: Option<&str>,
        artist: Option<&str>,
        album: Option<&str>,
        duration_secs: Option<f64>,
        external_artwork_url: Option<&str>,
    ) -> DbResult<String> {
        let media_id = self.record_media_stub(source_path)?;
        let conn = self.connection("updating external media metadata")?;
        let now = now_epoch_secs_i64();
        conn.execute(
            r#"
            UPDATE media_items
            SET title = COALESCE(?2, title),
                artist = COALESCE(?3, artist),
                album = COALESCE(?4, album),
                duration_secs = COALESCE(?5, duration_secs),
                external_artwork_url = COALESCE(?6, external_artwork_url),
                updated_at = ?7
            WHERE media_id = ?1
            "#,
            params![
                media_id,
                title,
                artist,
                album,
                duration_secs,
                external_artwork_url,
                now,
            ],
        )
        .map_err(|source| DbError::sqlite("update external media metadata", source))?;
        Ok(media_id_for_path(source_path))
    }

    pub fn media_metadata_for_path(&self, source_path: &str) -> DbResult<Option<MediaItemRecord>> {
        let conn = self.read_snapshot("reading media metadata")?;
        let sql = format!(
            "{} WHERE media_id = ?1 OR source_path = ?2 LIMIT 1",
            super::media_item_select_sql("", "media_items")
        );
        conn.query_row(
            &sql,
            params![media_id_for_path(source_path), source_path],
            media_item_from_row,
        )
        .optional()
        .map_err(|source| DbError::sqlite("read media metadata for path", source))
    }

    fn record_local_scan_metadata_batch_locked(
        conn: &mut Connection,
        records: &[MediaMetadataScanInput<'_>],
        clear_cover_art_source_paths: &[String],
    ) -> DbResult<MediaMetadataBatchWriteReport> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| {
                DbError::sqlite("begin local scan metadata batch transaction", source)
            })?;
        let now = now_epoch_secs_i64();
        let (results, fallback_count) =
            match record_local_scan_fast_batch_savepoint(&tx, records, now)? {
                Ok(results) => (results.into_iter().map(Ok).collect(), 0),
                Err(_) => record_local_scan_metadata_batch_with_fallback(&tx, records, now)?,
            };

        for (record, result) in records.iter().zip(&results) {
            if result.is_ok()
                && clear_cover_art_source_paths
                    .iter()
                    .any(|path| path == record.source_path)
            {
                let media_id = media_id_for_path(record.source_path);
                tx.execute(
                    "DELETE FROM cover_art_cache WHERE media_id = ?1",
                    params![media_id],
                )
                .map_err(|source| DbError::sqlite("clear removed local scan cover art", source))?;
            }
        }

        tx.commit().map_err(|source| {
            DbError::sqlite("commit local scan metadata batch transaction", source)
        })?;
        Ok(MediaMetadataBatchWriteReport {
            results,
            fallback_count,
        })
    }

    pub fn get_cover_art_for_media(
        &self,
        media_id: &str,
    ) -> DbResult<Option<(CoverArtRecord, Vec<u8>)>> {
        let normalized_media_id = media_id_for_path(media_id);
        let cover_row = {
            let conn = self.read_snapshot("reading cover art cache")?;
            conn.query_row(
                r#"
                SELECT cover_art_id, media_id, mime_type, image_bytes, file_path, byte_len, created_at
                FROM cover_art_cache
                WHERE media_id = ?1 OR media_id = ?2
                ORDER BY created_at DESC, cover_art_id DESC
                LIMIT 1
                "#,
                params![media_id, normalized_media_id],
                |row| {
                    Ok((
                        CoverArtRecord {
                            cover_art_id: row.get(0)?,
                            media_id: row.get(1)?,
                            mime_type: row.get(2)?,
                            byte_len: row.get::<_, i64>(5)? as u64,
                            created_at_epoch_secs: row.get::<_, i64>(6)? as u64,
                        },
                        row.get::<_, Option<Vec<u8>>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(|source| DbError::sqlite("read cover art cache", source))?
        };

        let Some((record, image_bytes, file_path)) = cover_row else {
            return Ok(None);
        };
        if let Some(bytes) = image_bytes {
            return Ok(Some((record, bytes)));
        }
        let Some(file_path) = file_path else {
            return Ok(None);
        };
        match std::fs::read(&file_path) {
            Ok(bytes) => Ok(Some((record, bytes))),
            Err(e) => {
                log::warn!(
                    "Ignoring unreadable file-backed cover art '{}': {}",
                    file_path,
                    e
                );
                if let Err(error) = self.delete_cover_art_cache_entry(&record.cover_art_id) {
                    log::warn!("Could not remove stale cover art cache entry: {error}");
                }
                Ok(None)
            }
        }
    }

    pub fn source_path_for_media_id(&self, media_id: &str) -> DbResult<Option<String>> {
        let normalized_media_id = media_id_for_path(media_id);
        let conn = self.read_snapshot("reading media source path")?;
        conn.query_row(
            r#"
            SELECT source_path
            FROM media_items
            WHERE media_id = ?1 OR media_id = ?2 OR source_path = ?3
            LIMIT 1
            "#,
            params![media_id, normalized_media_id, media_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|source| DbError::sqlite("read media source path", source))
    }

    fn delete_cover_art_cache_entry(&self, cover_art_id: &str) -> DbResult<()> {
        let conn = self.connection("deleting stale cover art cache entry")?;
        conn.execute(
            "DELETE FROM cover_art_cache WHERE cover_art_id = ?1",
            params![cover_art_id],
        )
        .map_err(|source| DbError::sqlite("delete stale cover art cache entry", source))?;
        Ok(())
    }
}

fn media_source_kind(source_path: &str) -> &'static str {
    if crate::source_policy::looks_like_http_url(source_path) {
        "remote"
    } else {
        "local"
    }
}

fn record_local_scan_fast_batch_savepoint(
    conn: &Connection,
    records: &[MediaMetadataScanInput<'_>],
    now: i64,
) -> DbResult<Result<Vec<String>, DbError>> {
    conn.execute_batch("SAVEPOINT local_scan_metadata_batch")
        .map_err(|source| DbError::sqlite("start local scan metadata batch savepoint", source))?;

    let mut results = Vec::with_capacity(records.len());
    for record in records {
        match record_local_scan_metadata_fast_in_conn(conn, record, now) {
            Ok(media_id) => results.push(media_id),
            Err(error) => {
                conn.execute_batch(
                    "ROLLBACK TO SAVEPOINT local_scan_metadata_batch; RELEASE SAVEPOINT local_scan_metadata_batch;",
                )
                .map_err(|source| {
                    DbError::sqlite("roll back failed local scan metadata batch", source)
                })?;
                return Ok(Err(error));
            }
        }
    }

    conn.execute_batch("RELEASE SAVEPOINT local_scan_metadata_batch")
        .map_err(|source| DbError::sqlite("release local scan metadata batch savepoint", source))?;
    Ok(Ok(results))
}

fn record_local_scan_metadata_batch_with_fallback(
    conn: &Connection,
    records: &[MediaMetadataScanInput<'_>],
    now: i64,
) -> DbResult<(Vec<Result<String, MediaMetadataRecordError>>, usize)> {
    let mut results = Vec::with_capacity(records.len());
    let mut fallback_count = 0_usize;

    for record in records {
        match record_media_metadata_savepoint(conn, |conn| {
            record_local_scan_metadata_fast_in_conn(conn, record, now)
        })? {
            Ok(media_id) => results.push(Ok(media_id)),
            Err(fast_error) => {
                fallback_count += 1;
                let fallback_result = record_media_metadata_savepoint(conn, |conn| {
                    record_media_metadata_with_scan_info_in_conn(conn, record, now)
                })?;
                results.push(fallback_result.map_err(|fallback_error| {
                    MediaMetadataRecordError::FastPathFallback {
                        fast_error,
                        fallback_error,
                    }
                }));
            }
        }
    }

    Ok((results, fallback_count))
}

fn record_media_metadata_savepoint<F>(
    conn: &Connection,
    write: F,
) -> DbResult<Result<String, DbError>>
where
    F: FnOnce(&Connection) -> DbResult<String>,
{
    conn.execute_batch("SAVEPOINT media_metadata_record")
        .map_err(|source| DbError::sqlite("start media metadata record savepoint", source))?;
    match write(conn) {
        Ok(media_id) => {
            conn.execute_batch("RELEASE SAVEPOINT media_metadata_record")
                .map_err(|source| {
                    DbError::sqlite("release media metadata record savepoint", source)
                })?;
            Ok(Ok(media_id))
        }
        Err(error) => {
            conn.execute_batch(
                "ROLLBACK TO SAVEPOINT media_metadata_record; RELEASE SAVEPOINT media_metadata_record;",
            )
            .map_err(|source| {
                DbError::sqlite("roll back failed media metadata record", source)
            })?;
            Ok(Err(error))
        }
    }
}

pub(super) fn record_media_metadata_with_scan_info_in_conn(
    conn: &Connection,
    record: &MediaMetadataScanInput<'_>,
    now: i64,
) -> DbResult<String> {
    let media_id = media_id_for_path(record.source_path);
    record_media_stub_statements(
        conn,
        &media_id,
        record.source_path,
        media_source_kind(record.source_path),
        now,
    )?;
    update_media_metadata_in_conn(conn, &media_id, record, now)?;
    Ok(media_id)
}

fn record_local_scan_metadata_fast_in_conn(
    conn: &Connection,
    record: &MediaMetadataScanInput<'_>,
    now: i64,
) -> DbResult<String> {
    let media_id = media_id_for_path(record.source_path);
    conn.execute(
        r#"
        INSERT INTO media_items (media_id, source_path, source_kind, added_at, updated_at)
        VALUES (?1, ?2, 'local', ?3, ?3)
        ON CONFLICT(media_id) DO UPDATE SET
            source_path = excluded.source_path,
            source_kind = 'local',
            updated_at = excluded.updated_at
        "#,
        params![media_id, record.source_path, now],
    )
    .map_err(|source| DbError::sqlite("fast-record local scan media item", source))?;
    update_media_metadata_in_conn(conn, &media_id, record, now)?;
    Ok(media_id)
}

pub(super) fn update_media_metadata_in_conn(
    conn: &Connection,
    media_id: &str,
    record: &MediaMetadataScanInput<'_>,
    now: i64,
) -> DbResult<()> {
    let MediaMetadataScanInput {
        metadata,
        codec,
        duration_secs,
        sample_rate,
        channels,
        bitrate_bps,
        bits_per_sample,
        mtime,
        created_at,
        size_bytes,
        cover_art_file,
        ..
    } = *record;
    let (replace_codec, codec) = match codec {
        MediaCodecUpdate::Unchanged => (false, None),
        MediaCodecUpdate::Probed(value) => (true, value),
    };
    conn.execute(
        r#"
        UPDATE media_items
        SET title = COALESCE(NULLIF(?2, ''), title),
            artist = COALESCE(NULLIF(?3, ''), artist),
            album = COALESCE(NULLIF(?4, ''), album),
            track_number = ?5,
            disc_number = ?6,
            genre = ?7,
            year = ?8,
            duration_secs = COALESCE(?9, duration_secs),
            sample_rate = COALESCE(?10, sample_rate),
            channels = COALESCE(?11, channels),
            bitrate_bps = COALESCE(?12, bitrate_bps),
            bits_per_sample = COALESCE(?13, bits_per_sample),
            codec = CASE WHEN ?18 THEN ?17 ELSE codec END,
            mtime = COALESCE(?15, mtime),
            size_bytes = COALESCE(?16, size_bytes),
            file_created_at = COALESCE(?19, file_created_at),
            updated_at = ?14
        WHERE media_id = ?1
        "#,
        params![
            media_id,
            metadata.title,
            metadata.artist,
            metadata.album,
            metadata.track_number.map(|v| v as i64),
            metadata.disc_number.map(|v| v as i64),
            metadata.genre,
            metadata.year.map(|v| v as i64),
            duration_secs,
            sample_rate.map(|v| v as i64),
            channels.map(|v| v as i64),
            bitrate_bps,
            bits_per_sample.map(|v| v as i64),
            now,
            mtime,
            size_bytes.map(|v| v as i64),
            codec,
            replace_codec,
            created_at,
        ],
    )
    .map_err(|source| DbError::sqlite("update media metadata", source))?;

    if let Some(cover_art_file) = cover_art_file {
        let cover_art_id = format!("{}:cover", media_id);
        conn.execute(
            r#"
            INSERT INTO cover_art_cache (cover_art_id, media_id, mime_type, image_bytes, file_path, byte_len, created_at)
            VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6)
            ON CONFLICT(cover_art_id) DO UPDATE SET
                mime_type = excluded.mime_type,
                image_bytes = excluded.image_bytes,
                file_path = excluded.file_path,
                byte_len = excluded.byte_len,
                created_at = excluded.created_at
            "#,
            params![
                cover_art_id,
                media_id,
                cover_art_file.mime_type,
                cover_art_file.path,
                cover_art_file.byte_len as i64,
                now,
            ],
        )
        .map_err(|source| DbError::sqlite("update cover art cache", source))?;
    } else if let Some(ref art) = metadata.cover_art {
        let cover_art_id = format!("{}:cover", media_id);
        conn.execute(
            r#"
            INSERT INTO cover_art_cache (cover_art_id, media_id, mime_type, image_bytes, file_path, byte_len, created_at)
            VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6)
            ON CONFLICT(cover_art_id) DO UPDATE SET
                mime_type = excluded.mime_type,
                image_bytes = excluded.image_bytes,
                file_path = excluded.file_path,
                byte_len = excluded.byte_len,
                created_at = excluded.created_at
            "#,
            params![
                cover_art_id,
                media_id,
                metadata.cover_art_mime,
                art,
                art.len() as i64,
                now,
            ],
        )
        .map_err(|source| DbError::sqlite("update cover art cache", source))?;
    }

    Ok(())
}

pub(super) fn ensure_media_identity_in_conn(
    conn: &Connection,
    source_path: &str,
    now: i64,
) -> DbResult<String> {
    let media_id = media_id_for_path(source_path);
    record_media_stub_statements(
        conn,
        &media_id,
        source_path,
        media_source_kind(source_path),
        now,
    )?;
    Ok(media_id)
}

fn record_media_stub_statements(
    conn: &Connection,
    media_id: &str,
    source_path: &str,
    source_kind: &str,
    now: i64,
) -> DbResult<()> {
    let existing_media_ids = {
        let mut statement = conn
            .prepare("SELECT media_id FROM media_items WHERE media_id = ?1 OR source_path = ?2")
            .map_err(|source| DbError::sqlite("prepare media identity lookup", source))?;
        let rows = statement
            .query_map(params![media_id, source_path], |row| {
                row.get::<_, String>(0)
            })
            .map_err(|source| DbError::sqlite("query media identity", source))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|source| DbError::sqlite("decode media identity", source))?
    };
    let existing_by_id = existing_media_ids
        .iter()
        .find(|existing_id| existing_id.as_str() == media_id)
        .map(String::as_str);
    let existing_by_path = existing_media_ids
        .iter()
        .find(|existing_id| existing_id.as_str() != media_id)
        .map(String::as_str);

    match (existing_by_id, existing_by_path) {
        (Some(_), Some(path_media_id)) => {
            merge_media_identity(conn, path_media_id, media_id, now)?;
        }
        (None, Some(path_media_id)) => {
            rename_media_identity(conn, path_media_id, media_id, source_path, source_kind, now)?;
        }
        _ => {}
    }

    conn.execute(
        r#"
        INSERT INTO media_items (media_id, source_path, source_kind, added_at, updated_at)
        VALUES (?1, ?2, ?3, ?4, ?4)
        ON CONFLICT(media_id) DO UPDATE SET
            source_path = excluded.source_path,
            source_kind = excluded.source_kind,
            updated_at = excluded.updated_at
        "#,
        params![media_id, source_path, source_kind, now],
    )
    .map_err(|source| DbError::sqlite("record media item", source))?;
    Ok(())
}

fn rename_media_identity(
    conn: &Connection,
    old_media_id: &str,
    new_media_id: &str,
    source_path: &str,
    source_kind: &str,
    now: i64,
) -> DbResult<()> {
    let legacy_source_path = format!("{}#legacy-media-id:{}", source_path, old_media_id);
    conn.execute(
        "UPDATE media_items SET source_path = ?1, updated_at = ?2 WHERE media_id = ?3",
        params![legacy_source_path, now, old_media_id],
    )
    .map_err(|source| DbError::sqlite("release legacy media source path", source))?;
    conn.execute(
        r#"
        INSERT INTO media_items (
            media_id, source_path, source_kind, title, artist, album, track_number, disc_number,
            genre, year, duration_secs, sample_rate, channels, bitrate_bps, bits_per_sample,
            external_artwork_url, added_at,
            updated_at, mtime, size_bytes, codec
        )
        SELECT ?1, ?2, ?3, title, artist, album, track_number, disc_number,
               genre, year, duration_secs, sample_rate, channels, bitrate_bps, bits_per_sample,
               external_artwork_url, added_at,
               ?4, mtime, size_bytes, codec
        FROM media_items
        WHERE media_id = ?5
        "#,
        params![new_media_id, source_path, source_kind, now, old_media_id],
    )
    .map_err(|source| DbError::sqlite("create normalized media item", source))?;
    update_media_identity_references(conn, old_media_id, new_media_id)?;
    reconcile_ncm_track_source_merge(conn, old_media_id, new_media_id, now)?;
    reconcile_local_playlist_items_merge(conn, old_media_id, new_media_id)?;
    super::local_track_likes::reconcile_local_likes(conn, old_media_id, new_media_id)?;
    conn.execute(
        "DELETE FROM media_items WHERE media_id = ?1",
        params![old_media_id],
    )
    .map_err(|source| DbError::sqlite("remove legacy media item", source))?;
    Ok(())
}

fn merge_media_identity(
    conn: &Connection,
    old_media_id: &str,
    canonical_media_id: &str,
    now: i64,
) -> DbResult<()> {
    conn.execute(
        r#"
        UPDATE media_items
        SET title = COALESCE(NULLIF(title, ''), (SELECT NULLIF(title, '') FROM media_items WHERE media_id = ?2)),
            artist = COALESCE(NULLIF(artist, ''), (SELECT NULLIF(artist, '') FROM media_items WHERE media_id = ?2)),
            album = COALESCE(NULLIF(album, ''), (SELECT NULLIF(album, '') FROM media_items WHERE media_id = ?2)),
            track_number = COALESCE(track_number, (SELECT track_number FROM media_items WHERE media_id = ?2)),
            disc_number = COALESCE(disc_number, (SELECT disc_number FROM media_items WHERE media_id = ?2)),
            genre = COALESCE(NULLIF(genre, ''), (SELECT NULLIF(genre, '') FROM media_items WHERE media_id = ?2)),
            year = COALESCE(year, (SELECT year FROM media_items WHERE media_id = ?2)),
            duration_secs = COALESCE(duration_secs, (SELECT duration_secs FROM media_items WHERE media_id = ?2)),
            sample_rate = COALESCE(sample_rate, (SELECT sample_rate FROM media_items WHERE media_id = ?2)),
            channels = COALESCE(channels, (SELECT channels FROM media_items WHERE media_id = ?2)),
            bitrate_bps = COALESCE(bitrate_bps, (SELECT bitrate_bps FROM media_items WHERE media_id = ?2)),
            bits_per_sample = COALESCE(bits_per_sample, (SELECT bits_per_sample FROM media_items WHERE media_id = ?2)),
            codec = COALESCE(codec, (SELECT codec FROM media_items WHERE media_id = ?2)),
            external_artwork_url = COALESCE(NULLIF(external_artwork_url, ''), (SELECT NULLIF(external_artwork_url, '') FROM media_items WHERE media_id = ?2)),
            mtime = COALESCE(mtime, (SELECT mtime FROM media_items WHERE media_id = ?2)),
            size_bytes = COALESCE(size_bytes, (SELECT size_bytes FROM media_items WHERE media_id = ?2)),
            updated_at = ?3
        WHERE media_id = ?1
        "#,
        params![canonical_media_id, old_media_id, now],
    )
    .map_err(|source| DbError::sqlite("merge media item identity", source))?;
    update_media_identity_references(conn, old_media_id, canonical_media_id)?;
    reconcile_ncm_track_source_merge(conn, old_media_id, canonical_media_id, now)?;
    reconcile_local_playlist_items_merge(conn, old_media_id, canonical_media_id)?;
    super::local_track_likes::reconcile_local_likes(conn, old_media_id, canonical_media_id)?;
    conn.execute(
        "DELETE FROM media_items WHERE media_id = ?1",
        params![old_media_id],
    )
    .map_err(|source| DbError::sqlite("delete merged media item", source))?;
    Ok(())
}

fn update_media_identity_references(
    conn: &Connection,
    old_media_id: &str,
    new_media_id: &str,
) -> DbResult<()> {
    if old_media_id == new_media_id {
        return Ok(());
    }

    let updates = [
        (
            "cover_art_cache",
            "media_id",
            "UPDATE cover_art_cache SET media_id = ?1 WHERE media_id = ?2",
        ),
        (
            "cue_tracks",
            "physical_media_id",
            "UPDATE cue_tracks SET physical_media_id = ?1 WHERE physical_media_id = ?2",
        ),
        (
            "playback_sessions",
            "media_id",
            "UPDATE playback_sessions SET media_id = ?1 WHERE media_id = ?2",
        ),
        (
            "playback_history",
            "media_id",
            "UPDATE playback_history SET media_id = ?1 WHERE media_id = ?2",
        ),
        (
            "playback_queue_entries",
            "media_id",
            "UPDATE playback_queue_entries SET media_id = ?1 WHERE media_id = ?2",
        ),
        (
            "local_playlists",
            "cover_media_id",
            "UPDATE local_playlists SET cover_media_id = ?1 WHERE cover_media_id = ?2",
        ),
    ];

    for (_, _, sql) in updates {
        conn.execute(sql, params![new_media_id, old_media_id])
            .map_err(|source| DbError::sqlite("retarget media identity reference", source))?;
    }

    reconcile_library_membership_identity(conn, old_media_id, new_media_id)?;

    Ok(())
}

fn reconcile_ncm_track_source_merge(
    conn: &Connection,
    old_media_id: &str,
    canonical_media_id: &str,
    now: i64,
) -> DbResult<()> {
    let old_row = conn
        .query_row(
            r#"
            SELECT media_id, source_path, provider || ':' || track_id, source_page_url, resolved_at, scrobbled_at, scrobble_secs
            FROM online_track_sources
            WHERE media_id = ?1
            "#,
            params![old_media_id],
            online_track_source_from_row,
        )
        .optional()
        .map_err(|source| DbError::sqlite("read legacy NCM track source", source))?;
    let Some(old_row) = old_row else {
        return Ok(());
    };

    let canonical_row = conn
        .query_row(
            r#"
            SELECT media_id, source_path, provider || ':' || track_id, source_page_url, resolved_at, scrobbled_at, scrobble_secs
            FROM online_track_sources
            WHERE media_id = ?1
            "#,
            params![canonical_media_id],
            online_track_source_from_row,
        )
        .optional()
        .map_err(|source| DbError::sqlite("read canonical NCM track source", source))?;

    let merged_source_path = old_row.source_path.clone();
    let merged_source_page_url = old_row.source_page_url.clone();
    let merged_resolved_at = old_row.resolved_at_epoch_secs;
    let merged_scrobbled_at = old_row.scrobbled_at_epoch_secs;
    let merged_scrobble_secs = old_row.scrobble_secs;

    if canonical_row.is_some() {
        conn.execute(
            r#"
            UPDATE online_track_sources
            SET source_path = ?2,
                source_page_url = COALESCE(source_page_url, ?3),
                resolved_at = COALESCE(resolved_at, ?4),
                scrobbled_at = COALESCE(scrobbled_at, ?5),
                scrobble_secs = COALESCE(scrobble_secs, ?6)
            WHERE media_id = ?1
            "#,
            params![
                canonical_media_id,
                merged_source_path,
                merged_source_page_url,
                merged_resolved_at,
                merged_scrobbled_at,
                merged_scrobble_secs,
            ],
        )
        .map_err(|source| DbError::sqlite("merge NCM track source", source))?;
        conn.execute(
            "DELETE FROM online_track_sources WHERE media_id = ?1",
            params![old_media_id],
        )
        .map_err(|source| DbError::sqlite("delete merged NCM track source", source))?;
        return Ok(());
    }

    conn.execute(
        r#"
        UPDATE online_track_sources
        SET media_id = ?1,
            source_path = ?2,
            resolved_at = ?3
        WHERE media_id = ?4
        "#,
        params![canonical_media_id, merged_source_path, now, old_media_id],
    )
    .map_err(|source| DbError::sqlite("retarget NCM track source", source))?;

    Ok(())
}

fn reconcile_local_playlist_items_merge(
    conn: &Connection,
    old_media_id: &str,
    canonical_media_id: &str,
) -> DbResult<()> {
    conn.execute(
        r#"
        DELETE FROM local_playlist_items
        WHERE media_id = ?1
          AND EXISTS (
              SELECT 1
              FROM local_playlist_items dup
              WHERE dup.playlist_id = local_playlist_items.playlist_id
                AND dup.media_id = ?2
          )
        "#,
        params![old_media_id, canonical_media_id],
    )
    .map_err(|source| DbError::sqlite("remove duplicate local playlist items", source))?;
    conn.execute(
        "UPDATE local_playlist_items SET media_id = ?1 WHERE media_id = ?2",
        params![canonical_media_id, old_media_id],
    )
    .map_err(|source| DbError::sqlite("retarget local playlist items", source))?;
    Ok(())
}
