use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::collections::{HashMap, HashSet};

use super::library_memberships::{
    cleanup_media_targets_tx, mark_scan_media_seen_on, resolve_cleanup_targets_for_media_ids_tx,
};
use super::media_items::{
    ensure_media_identity_in_conn, record_media_metadata_with_scan_info_in_conn,
};
use super::{AppDatabase, DbError, MediaMetadataScanInput, media_id_for_path, now_epoch_secs_i64};
use crate::cue_sheet::{CueSheet, virtual_source_path};

#[derive(Debug, thiserror::Error)]
pub enum CueSheetError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("CUE source validation failed: {0}")]
    Validation(String),
    #[error("Invalid CUE data: {0}")]
    InvalidData(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CuePlaybackSource {
    pub physical_path: String,
    pub start_tick: u64,
    pub end_tick: Option<u64>,
    pub frame_range: (u64, u64),
    pub duration_secs: f64,
}

struct PhysicalAudioMetadata {
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    duration_secs: Option<f64>,
    sample_rate: Option<i64>,
    channels: Option<i64>,
    bitrate_bps: Option<f64>,
    bits_per_sample: Option<i64>,
    external_artwork_url: Option<String>,
    added_at: i64,
    size_bytes: Option<i64>,
    codec: Option<String>,
}

impl AppDatabase {
    /// Commit one sheet, any freshly probed physical audio, and its scan seen set together.
    pub(crate) fn store_scanned_cue_sheet(
        &self,
        scan_task_id: u64,
        sheet: &CueSheet,
        probes: &[MediaMetadataScanInput<'_>],
        validate_files: impl FnOnce() -> Result<(), String>,
    ) -> Result<super::LibraryCleanupReport, CueSheetError> {
        let _publication = self.media_publication()?;
        validate_files().map_err(CueSheetError::Validation)?;
        let mut conn = self.connection("storing scanned CUE sheet")?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| DbError::sqlite("begin CUE sheet transaction", source))?;
        let now = now_epoch_secs_i64();
        for probe in probes {
            record_media_metadata_with_scan_info_in_conn(&tx, probe, now)?;
        }
        let cue_id = &sheet.cue_id;
        let mut file_ids = HashMap::with_capacity(sheet.files.len());
        let mut tracks = Vec::with_capacity(sheet.tracks.len());
        for track in &sheet.tracks {
            let file = sheet.files.get(track.file_index).ok_or_else(|| {
                CueSheetError::InvalidData(format!(
                    "CUE track {:02} references a missing FILE entry",
                    track.number
                ))
            })?;
            let physical_path = file.path.to_string_lossy().into_owned();
            let physical_id = media_id_for_path(&physical_path);
            if file_ids
                .insert(physical_id, physical_path.clone())
                .is_some_and(|existing| existing != physical_path)
            {
                return Err(CueSheetError::InvalidData(format!(
                    "Distinct CUE FILE paths normalize to the same media identity: {physical_path}"
                )));
            }
            let source_path = virtual_source_path(&physical_path, cue_id, track.number);
            let media_id = media_id_for_path(&source_path);
            tracks.push((track, physical_path, source_path, media_id));
        }
        // An edit can move a track number to another FILE, which changes its media id.
        // Retire rows the sheet no longer produces before `(cue_id, track_number)` is reused.
        let mut cleanup = super::LibraryCleanupReport::default();
        let stale_media_ids = {
            let mut stmt = tx
                .prepare("SELECT media_id FROM cue_tracks WHERE cue_id = ?1")
                .map_err(|source| DbError::sqlite("prepare stale CUE track lookup", source))?;
            let rows = stmt
                .query_map(params![cue_id], |row| row.get::<_, String>(0))
                .map_err(|source| DbError::sqlite("query CUE tracks", source))?;
            let mut stale = rows
                .collect::<Result<Vec<_>, _>>()
                .map_err(|source| DbError::sqlite("decode CUE track", source))?;
            let current_ids = tracks.iter().map(|(.., id)| id).collect::<HashSet<_>>();
            stale.retain(|stored| !current_ids.contains(stored));
            stale
        };
        if !stale_media_ids.is_empty() {
            let stale_targets = resolve_cleanup_targets_for_media_ids_tx(&tx, &stale_media_ids)?;
            cleanup = cleanup_media_targets_tx(&tx, &stale_targets)?;
            for media_id in &stale_media_ids {
                tx.execute(
                    "DELETE FROM cue_tracks WHERE media_id = ?1",
                    params![media_id],
                )
                .map_err(|source| DbError::sqlite("remove stale CUE track", source))?;
            }
        }
        tx.execute(
            r#"
            INSERT INTO cue_sheets (cue_id, source_path, title, performer, encoding, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
            ON CONFLICT(cue_id) DO UPDATE SET
                source_path = excluded.source_path,
                title = excluded.title,
                performer = excluded.performer,
                encoding = excluded.encoding,
                updated_at = excluded.updated_at
            "#,
            params![
                cue_id,
                sheet.source_path.to_string_lossy().as_ref(),
                sheet.title,
                sheet.performer,
                encoding_name(sheet.encoding),
                now,
            ],
        )
        .map_err(|source| DbError::sqlite("record CUE sheet", source))?;
        let mut seen = Vec::with_capacity(sheet.files.len() + sheet.tracks.len());
        let mut physical_metadata = Vec::with_capacity(sheet.files.len());
        for file in &sheet.files {
            let physical_path = file.path.to_string_lossy().into_owned();
            let physical_id = ensure_media_identity_in_conn(&tx, &physical_path, now)?;
            let physical = tx
                .query_row(
                    r#"
                    SELECT title, artist, album, duration_secs, sample_rate, channels, bitrate_bps,
                           bits_per_sample, external_artwork_url, added_at, size_bytes, codec
                    FROM media_items WHERE media_id = ?1
                    "#,
                    params![physical_id],
                    |row| {
                        Ok(PhysicalAudioMetadata {
                            title: row.get("title")?,
                            artist: row.get("artist")?,
                            album: row.get("album")?,
                            duration_secs: row.get("duration_secs")?,
                            sample_rate: row.get("sample_rate")?,
                            channels: row.get("channels")?,
                            bitrate_bps: row.get("bitrate_bps")?,
                            bits_per_sample: row.get("bits_per_sample")?,
                            external_artwork_url: row.get("external_artwork_url")?,
                            added_at: row.get("added_at")?,
                            size_bytes: row.get("size_bytes")?,
                            codec: row.get("codec")?,
                        })
                    },
                )
                .optional()
                .map_err(|source| DbError::sqlite("inspect CUE audio file", source))?
                .ok_or_else(|| {
                    CueSheetError::InvalidData(format!(
                        "CUE audio file has no indexed metadata: {physical_path}"
                    ))
                })?;
            seen.push(physical_id.clone());
            physical_metadata.push((physical_id, physical));
        }

        for (track, physical_path, source_path, media_id) in tracks {
            let (physical_id, physical) = &physical_metadata[track.file_index];
            let duration_secs = physical.duration_secs.ok_or_else(|| {
                CueSheetError::InvalidData(format!(
                    "CUE audio duration is unknown: {physical_path}"
                ))
            })?;
            let sample_rate = physical.sample_rate.ok_or_else(|| {
                CueSheetError::InvalidData(format!(
                    "CUE audio sample rate is unknown: {physical_path}"
                ))
            })?;
            if !duration_secs.is_finite() || duration_secs <= 0.0 || sample_rate <= 0 {
                return Err(CueSheetError::InvalidData(format!(
                    "CUE audio metadata is invalid: {physical_path}"
                )));
            }
            if track
                .end_frame
                .is_some_and(|end_tick| end_tick <= track.start_frame)
            {
                return Err(CueSheetError::InvalidData(format!(
                    "CUE track {:02} extends beyond its audio file",
                    track.number
                )));
            }
            let segment_duration = track.end_frame.map_or_else(
                || duration_secs - track.start_frame as f64 / 75.0,
                |end_tick| (end_tick - track.start_frame) as f64 / 75.0,
            );
            if !segment_duration.is_finite() || segment_duration <= 0.0 {
                return Err(CueSheetError::InvalidData(format!(
                    "CUE track {:02} extends beyond its audio file",
                    track.number
                )));
            }
            let start_tick = i64::try_from(track.start_frame).map_err(|_| {
                CueSheetError::InvalidData("CUE track start exceeds the database range".into())
            })?;
            let end_tick = track
                .end_frame
                .map(i64::try_from)
                .transpose()
                .map_err(|_| {
                    CueSheetError::InvalidData("CUE track end exceeds the database range".into())
                })?;

            let track_title = track
                .title
                .as_deref()
                .or(physical.title.as_deref())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Track {:02}", track.number));
            let track_artist = track
                .performer
                .as_deref()
                .or(sheet.performer.as_deref())
                .or(physical.artist.as_deref());
            let track_album = sheet.title.as_deref().or(physical.album.as_deref());
            tx.execute(
                r#"
                INSERT INTO media_items (
                    media_id, source_path, source_kind, title, artist, album, track_number,
                    duration_secs, sample_rate, channels, bitrate_bps, bits_per_sample,
                    external_artwork_url, added_at, updated_at, size_bytes, codec
                ) VALUES (?1, ?2, 'local', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
                ON CONFLICT(media_id) DO UPDATE SET
                    source_path = excluded.source_path,
                    source_kind = 'local',
                    title = excluded.title,
                    artist = excluded.artist,
                    album = excluded.album,
                    track_number = excluded.track_number,
                    duration_secs = excluded.duration_secs,
                    sample_rate = excluded.sample_rate,
                    channels = excluded.channels,
                    bitrate_bps = excluded.bitrate_bps,
                    bits_per_sample = excluded.bits_per_sample,
                    external_artwork_url = excluded.external_artwork_url,
                    updated_at = excluded.updated_at,
                    size_bytes = excluded.size_bytes,
                    codec = excluded.codec
                "#,
                params![
                    media_id,
                    source_path,
                    track_title,
                    track_artist,
                    track_album,
                    track.number as i64,
                    segment_duration,
                    sample_rate,
                    physical.channels,
                    physical.bitrate_bps,
                    physical.bits_per_sample,
                    physical.external_artwork_url,
                    physical.added_at,
                    now,
                    physical.size_bytes,
                    physical.codec,
                ],
            )
            .map_err(|source| DbError::sqlite("record virtual CUE track", source))?;
            tx.execute(
                r#"
                INSERT INTO cue_tracks (
                    media_id, cue_id, track_number, source_path, physical_media_id,
                    start_tick, end_tick, file_index, title, performer
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                ON CONFLICT(media_id) DO UPDATE SET
                    cue_id = excluded.cue_id,
                    track_number = excluded.track_number,
                    source_path = excluded.source_path,
                    physical_media_id = excluded.physical_media_id,
                    start_tick = excluded.start_tick,
                    end_tick = excluded.end_tick,
                    file_index = excluded.file_index,
                    title = excluded.title,
                    performer = excluded.performer
                "#,
                params![
                    media_id,
                    cue_id,
                    track.number as i64,
                    source_path,
                    physical_id,
                    start_tick,
                    end_tick,
                    track.file_index as i64,
                    track.title,
                    track_artist,
                ],
            )
            .map_err(|source| DbError::sqlite("map virtual CUE track", source))?;
            tx.execute(
                "DELETE FROM cover_art_cache WHERE cover_art_id = ?1",
                params![format!("{media_id}:cover")],
            )
            .map_err(|source| DbError::sqlite("refresh virtual CUE artwork", source))?;
            tx.execute(
                r#"
                INSERT INTO cover_art_cache (
                    cover_art_id, media_id, mime_type, image_bytes, file_path, byte_len, created_at
                )
                SELECT ?1, ?2, mime_type, image_bytes, file_path, byte_len, created_at
                FROM cover_art_cache
                WHERE media_id = ?3
                ORDER BY created_at DESC, cover_art_id DESC
                LIMIT 1
                "#,
                params![format!("{media_id}:cover"), media_id, physical_id],
            )
            .map_err(|source| DbError::sqlite("share physical CUE artwork", source))?;
            seen.push(media_id);
        }

        mark_scan_media_seen_on(&tx, scan_task_id, &seen)?;
        tx.execute(
            "INSERT OR IGNORE INTO temp.library_cue_scan_seen (task_id, cue_id) VALUES (?1, ?2)",
            params![scan_task_id as i64, cue_id],
        )
        .map_err(|source| DbError::sqlite("mark CUE sheet seen", source))?;
        tx.commit()
            .map_err(|source| DbError::sqlite("commit CUE sheet transaction", source))?;
        Ok(cleanup)
    }

    pub fn cue_playback_source(
        &self,
        source_path: &str,
    ) -> Result<Option<CuePlaybackSource>, CueSheetError> {
        let conn = self.read_snapshot("reading CUE playback source")?;
        let source = conn
            .query_row(
                r#"
            SELECT physical_media.source_path, cue_tracks.start_tick, cue_tracks.end_tick,
                   physical_media.sample_rate, physical_media.duration_secs
            FROM cue_tracks
            JOIN media_items AS physical_media
              ON physical_media.media_id = cue_tracks.physical_media_id
            WHERE cue_tracks.source_path = ?1
            "#,
                params![source_path],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                        row.get::<_, Option<f64>>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(|source| DbError::sqlite("resolve CUE playback source", source))?;
        source
            .map(
                |(physical_path, start_tick, end_tick, sample_rate, duration_secs)| {
                    let start_tick = u64::try_from(start_tick).map_err(|_| {
                        CueSheetError::InvalidData("CUE track start is invalid".into())
                    })?;
                    let end_tick = end_tick.map(u64::try_from).transpose().map_err(|_| {
                        CueSheetError::InvalidData("CUE track end is invalid".into())
                    })?;
                    let sample_rate = sample_rate
                        .and_then(|rate| u32::try_from(rate).ok())
                        .filter(|rate| *rate > 0)
                        .ok_or_else(|| {
                            CueSheetError::InvalidData("CUE audio sample rate is unknown".into())
                        })?;
                    let duration_secs = duration_secs
                        .filter(|duration| duration.is_finite() && *duration > 0.0)
                        .ok_or_else(|| {
                            CueSheetError::InvalidData("CUE audio duration is unknown".into())
                        })?;
                    let frame_range = crate::cue_sheet::frame_range_for_audio(
                        start_tick,
                        end_tick,
                        sample_rate,
                        None,
                        Some(duration_secs),
                    )
                    .map_err(CueSheetError::InvalidData)?;
                    Ok(CuePlaybackSource {
                        physical_path,
                        start_tick,
                        end_tick,
                        frame_range,
                        duration_secs,
                    })
                },
            )
            .transpose()
    }
}

fn encoding_name(encoding: crate::cue_sheet::CueTextEncoding) -> &'static str {
    match encoding {
        crate::cue_sheet::CueTextEncoding::Auto => "auto",
        crate::cue_sheet::CueTextEncoding::Utf8 => "utf-8",
        crate::cue_sheet::CueTextEncoding::Utf16Le => "utf-16le",
        crate::cue_sheet::CueTextEncoding::Utf16Be => "utf-16be",
        crate::cue_sheet::CueTextEncoding::Gb18030 => "gb18030",
        crate::cue_sheet::CueTextEncoding::ShiftJis => "shift-jis",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cue_sheet::{CueFile, CueSheet, CueTextEncoding, CueTrack};
    use std::fs;
    use std::path::PathBuf;

    struct TestDatabaseDirectory(PathBuf);

    impl TestDatabaseDirectory {
        fn new() -> Self {
            let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
            let directory = workspace.join(".trellis/tmp").join(format!(
                "cue-sheet-reopen-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir_all(&directory).unwrap();
            Self(directory)
        }

        fn database_path(&self) -> PathBuf {
            self.0.join("state.db")
        }
    }

    impl Drop for TestDatabaseDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn table_row_count(db: &AppDatabase, table: &str) -> i64 {
        db.conn
            .lock()
            .unwrap()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    fn store_sheet(db: &AppDatabase, sheet: &CueSheet) -> Vec<String> {
        db.begin_library_scan_seen_set(1).unwrap();
        let _cleanup = db
            .store_scanned_cue_sheet(1, sheet, &[], || Ok(()))
            .unwrap();
        let conn = db.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT media_id FROM temp.library_scan_seen WHERE task_id = 1")
            .unwrap();
        let rows = stmt.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    }

    #[test]
    fn distinct_cue_file_paths_cannot_share_one_normalized_media_id() {
        let db = AppDatabase::in_memory().unwrap();
        let paths = ["D:/Music/Song.flac", "d:/music/song.flac"];
        let sheet = CueSheet {
            cue_id: "collision-cue".into(),
            source_path: PathBuf::from("D:/Music/collision.cue"),
            encoding: CueTextEncoding::Utf8,
            title: None,
            performer: None,
            files: paths
                .iter()
                .map(|path| CueFile {
                    path: PathBuf::from(path),
                    file_type: "FLAC".into(),
                })
                .collect(),
            tracks: vec![
                CueTrack {
                    number: 1,
                    file_index: 0,
                    title: None,
                    performer: None,
                    index00: None,
                    start_frame: 0,
                    end_frame: Some(75),
                },
                CueTrack {
                    number: 2,
                    file_index: 1,
                    title: None,
                    performer: None,
                    index00: None,
                    start_frame: 75,
                    end_frame: Some(150),
                },
            ],
        };
        let error = db
            .store_scanned_cue_sheet(1, &sheet, &[], || Ok(()))
            .unwrap_err();
        assert!(matches!(
            error,
            CueSheetError::InvalidData(message)
                if message.contains("normalize to the same media identity")
        ));
        assert_eq!(table_row_count(&db, "media_items"), 0);
    }

    #[test]
    fn cue_database_failures_preserve_sqlite_sources() {
        let db = AppDatabase::in_memory().unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_cue_insert BEFORE INSERT ON cue_sheets BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;",
            )
            .unwrap();
        let sheet = CueSheet {
            cue_id: "database-error-cue".into(),
            source_path: PathBuf::from("D:/Music/database-error.cue"),
            encoding: CueTextEncoding::Utf8,
            title: None,
            performer: None,
            files: Vec::new(),
            tracks: Vec::new(),
        };

        let error = db
            .store_scanned_cue_sheet(1, &sheet, &[], || Ok(()))
            .unwrap_err();
        assert!(matches!(
            error,
            CueSheetError::Database(DbError::Sqlite {
                context: "record CUE sheet",
                ..
            })
        ));
    }

    #[test]
    fn physical_identity_repair_preserves_other_cue_sheet_mappings() {
        let db = AppDatabase::in_memory().unwrap();
        let path = "https://music.example.test/shared.flac";
        let legacy_id = "legacy-physical-id";
        let canonical_id = media_id_for_path(path);
        let other_sheet_path = "https://music.example.test/other.cue";
        let other_virtual_path = virtual_source_path(path, "other-cue", 1);
        let other_virtual_id = media_id_for_path(&other_virtual_path);
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO media_items(media_id,source_path,source_kind,title,added_at,updated_at,duration_secs,sample_rate) VALUES(?1,?2,'remote','Physical',1,1,10.0,44100)",
                rusqlite::params![legacy_id, path],
            ).unwrap();
            conn.execute(
                "INSERT INTO cue_sheets(cue_id,source_path,encoding,created_at,updated_at) VALUES('other-cue',?1,'utf8',1,1)",
                [other_sheet_path],
            ).unwrap();
            conn.execute(
                "INSERT INTO media_items(media_id,source_path,source_kind,title,added_at,updated_at,duration_secs,sample_rate) VALUES(?1,?2,'local','Other sheet track',1,1,10.0,44100)",
                rusqlite::params![other_virtual_id, other_virtual_path],
            ).unwrap();
            conn.execute(
                "INSERT INTO cue_tracks(media_id,cue_id,track_number,source_path,physical_media_id,start_tick,file_index,title) VALUES(?1,'other-cue',1,?2,?3,0,0,'Other sheet track')",
                rusqlite::params![other_virtual_id, other_virtual_path, legacy_id],
            ).unwrap();
        }
        let sheet = CueSheet {
            cue_id: "repair-cue".into(),
            source_path: PathBuf::from("https://music.example.test/repair.cue"),
            encoding: CueTextEncoding::Utf8,
            title: None,
            performer: None,
            files: vec![CueFile {
                path: path.into(),
                file_type: "FLAC".into(),
            }],
            tracks: vec![CueTrack {
                number: 1,
                file_index: 0,
                title: Some("Repair track".into()),
                performer: None,
                index00: None,
                start_frame: 0,
                end_frame: Some(75),
            }],
        };
        let metadata = crate::decoder::TrackMetadata::default();
        let probe = MediaMetadataScanInput {
            source_path: path,
            metadata: &metadata,
            codec: crate::app_database::MediaCodecUpdate::Unchanged,
            duration_secs: Some(10.0),
            sample_rate: Some(44_100),
            channels: Some(2),
            bitrate_bps: None,
            bits_per_sample: None,
            mtime: None,
            created_at: None,
            size_bytes: None,
            cover_art_file: None,
        };
        db.begin_library_scan_seen_set(2).unwrap();
        let _cleanup = db
            .store_scanned_cue_sheet(2, &sheet, &[probe], || Ok(()))
            .unwrap();

        let mapping: String = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT physical_media_id FROM cue_tracks WHERE media_id=?1",
                [other_virtual_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(mapping, canonical_id);
        assert_eq!(
            db.cue_playback_source(&other_virtual_path)
                .unwrap()
                .unwrap()
                .physical_path,
            path
        );
    }

    #[test]
    fn cue_file_validation_failure_rolls_back_probe_before_writes() {
        let db = AppDatabase::in_memory().unwrap();
        let path = "D:/music/changed.flac";
        let sheet = CueSheet {
            cue_id: "fixture-cue".into(),
            source_path: PathBuf::from("D:/music/disc.cue"),
            encoding: CueTextEncoding::Utf8,
            title: None,
            performer: None,
            files: vec![CueFile {
                path: path.into(),
                file_type: "WAVE".into(),
            }],
            tracks: vec![],
        };
        let metadata = crate::decoder::TrackMetadata::default();
        let probe = MediaMetadataScanInput {
            source_path: path,
            metadata: &metadata,
            codec: crate::app_database::MediaCodecUpdate::Unchanged,
            duration_secs: Some(4.0),
            sample_rate: Some(48_000),
            channels: Some(2),
            bitrate_bps: None,
            bits_per_sample: None,
            mtime: None,
            created_at: None,
            size_bytes: None,
            cover_art_file: None,
        };
        let error = db
            .store_scanned_cue_sheet(1, &sheet, &[probe], || {
                assert!(
                    db.conn.try_lock().is_ok(),
                    "CUE validation must not hold SQLite"
                );
                Err("file changed".into())
            })
            .unwrap_err();
        assert!(matches!(
            error,
            CueSheetError::Validation(message) if message == "file changed"
        ));
        assert_eq!(table_row_count(&db, "media_items"), 0);
        assert_eq!(table_row_count(&db, "cue_sheets"), 0);
    }

    #[test]
    fn cue_seen_failure_rolls_back_probes_and_virtual_tracks() {
        let db = AppDatabase::in_memory().unwrap();
        let path = "D:/music/disc.flac";
        let sheet = CueSheet {
            cue_id: "fixture-cue".into(),
            source_path: PathBuf::from("D:/music/disc.cue"),
            encoding: CueTextEncoding::Utf8,
            title: None,
            performer: None,
            files: vec![CueFile {
                path: path.into(),
                file_type: "WAVE".into(),
            }],
            tracks: vec![CueTrack {
                number: 1,
                file_index: 0,
                title: Some("One".into()),
                performer: None,
                index00: None,
                start_frame: 0,
                end_frame: None,
            }],
        };
        let metadata = crate::decoder::TrackMetadata::default();
        let probe = MediaMetadataScanInput {
            source_path: path,
            metadata: &metadata,
            codec: crate::app_database::MediaCodecUpdate::Unchanged,
            duration_secs: Some(4.0),
            sample_rate: Some(48_000),
            channels: Some(2),
            bitrate_bps: None,
            bits_per_sample: None,
            mtime: None,
            created_at: None,
            size_bytes: None,
            cover_art_file: None,
        };
        db.begin_library_scan_seen_set(1).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TEMP TRIGGER fail_cue_seen BEFORE INSERT ON library_cue_scan_seen
             BEGIN SELECT RAISE(ABORT, 'injected CUE seen failure'); END;",
            )
            .unwrap();

        let error = db
            .store_scanned_cue_sheet(1, &sheet, &[probe], || Ok(()))
            .unwrap_err();
        assert!(matches!(
            error,
            CueSheetError::Database(DbError::Sqlite {
                context: "mark CUE sheet seen",
                ..
            })
        ));
        let conn = db.conn.lock().unwrap();
        for table in [
            "media_items",
            "cue_sheets",
            "cue_tracks",
            "temp.library_scan_seen",
        ] {
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0, "partial rows in {table}");
        }
    }

    #[test]
    fn stores_eof_as_open_ended_and_projects_segment_duration() {
        let db = AppDatabase::in_memory().unwrap();
        let physical_path = "D:/music/disc.flac";
        let physical_media_id = db.record_media_stub(physical_path).unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "UPDATE media_items SET duration_secs = 4.0, sample_rate = 48000, channels = 2 WHERE media_id = ?1",
                params![physical_media_id],
            )
            .unwrap();
        }
        let sheet = CueSheet {
            cue_id: "fixture-cue".into(),
            source_path: PathBuf::from("D:/music/disc.cue"),
            encoding: CueTextEncoding::Utf8,
            title: Some("Album".into()),
            performer: None,
            files: vec![CueFile {
                path: PathBuf::from(physical_path),
                file_type: "WAVE".into(),
            }],
            tracks: vec![
                CueTrack {
                    number: 1,
                    file_index: 0,
                    title: Some("One".into()),
                    performer: None,
                    index00: None,
                    start_frame: 75,
                    end_frame: Some(150),
                },
                CueTrack {
                    number: 2,
                    file_index: 0,
                    title: Some("Two".into()),
                    performer: None,
                    index00: None,
                    start_frame: 150,
                    end_frame: None,
                },
            ],
        };

        let stored = store_sheet(&db, &sheet);
        assert_eq!(stored.len(), 3);
        let first_path = virtual_source_path(physical_path, "fixture-cue", 1);
        let first = db.cue_playback_source(&first_path).unwrap().unwrap();
        assert_eq!(first.start_tick, 75);
        assert_eq!(first.end_tick, Some(150));
        let last_path = virtual_source_path(physical_path, "fixture-cue", 2);
        let last = db.cue_playback_source(&last_path).unwrap().unwrap();
        assert_eq!(last.start_tick, 150);
        assert_eq!(last.end_tick, None);

        let last_media_id = media_id_for_path(&last_path);
        let conn = db.conn.lock().unwrap();
        let duration = conn
            .query_row(
                "SELECT duration_secs FROM media_items WHERE media_id = ?1",
                params![last_media_id],
                |row| row.get::<_, f64>(0),
            )
            .unwrap();
        assert_eq!(duration, 2.0);
    }

    #[test]
    fn cue_track_collections_survive_database_reopen() {
        let directory = TestDatabaseDirectory::new();
        let database_path = directory.database_path();
        let physical_path = "D:/music/disc.flac";
        let virtual_path = virtual_source_path(physical_path, "fixture-cue", 1);
        let media_id = media_id_for_path(&virtual_path);
        let playlist_id;

        {
            let db = AppDatabase::open(&database_path).unwrap();
            let physical_media_id = db.record_media_stub(physical_path).unwrap();
            {
                let conn = db.conn.lock().unwrap();
                conn.execute(
                    "UPDATE media_items SET duration_secs = 4.0, sample_rate = 48000, channels = 2 WHERE media_id = ?1",
                    params![physical_media_id],
                )
                .unwrap();
            }
            store_sheet(
                &db,
                &CueSheet {
                    cue_id: "fixture-cue".into(),
                    source_path: PathBuf::from("D:/music/disc.cue"),
                    encoding: CueTextEncoding::Utf8,
                    title: Some("Album".into()),
                    performer: None,
                    files: vec![CueFile {
                        path: PathBuf::from(physical_path),
                        file_type: "WAVE".into(),
                    }],
                    tracks: vec![CueTrack {
                        number: 1,
                        file_index: 0,
                        title: Some("One".into()),
                        performer: None,
                        index00: None,
                        start_frame: 75,
                        end_frame: Some(150),
                    }],
                },
            );

            db.set_local_track_liked(&media_id, true).unwrap();
            let playlist = db.create_local_playlist("CUE", None).unwrap();
            playlist_id = playlist.playlist_id;
            db.add_media_to_local_playlist(&playlist_id, std::slice::from_ref(&media_id))
                .unwrap();
            db.append_queue_entry("active", &virtual_path).unwrap();
            db.append_playback_history(None, &virtual_path, "play", Some(0.5), None)
                .unwrap();
        }

        let db = AppDatabase::open(&database_path).unwrap();
        assert_eq!(db.local_liked_media_ids().unwrap(), vec![media_id.clone()]);
        let playlist = db.get_local_playlist(&playlist_id).unwrap().unwrap();
        assert_eq!(playlist.items.len(), 1);
        assert_eq!(playlist.items[0].media_id, media_id);
        assert_eq!(
            db.list_queue_entries("active").unwrap()[0]
                .source
                .path()
                .unwrap(),
            virtual_path
        );
        assert_eq!(
            db.recent_playback_history(1).unwrap()[0].source_path,
            virtual_path
        );
        assert_eq!(
            db.cue_playback_source(&virtual_path)
                .unwrap()
                .unwrap()
                .frame_range,
            (48_000, 96_000)
        );
    }

    #[test]
    fn edited_cue_preserves_track_identity_and_removes_deleted_tracks() {
        let db = AppDatabase::in_memory().unwrap();
        let physical_path = "D:/music/disc.flac";
        let physical_media_id = db.record_media_stub(physical_path).unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "UPDATE media_items SET duration_secs = 8.0, sample_rate = 48000, channels = 2 WHERE media_id = ?1",
                params![physical_media_id],
            )
            .unwrap();
        }
        let source_path = PathBuf::from("D:/music/disc.cue");
        let first_path = virtual_source_path(physical_path, "fixture-cue", 1);
        let second_path = virtual_source_path(physical_path, "fixture-cue", 2);
        let first_id = media_id_for_path(&first_path);
        let second_id = media_id_for_path(&second_path);
        let original = CueSheet {
            cue_id: "fixture-cue".into(),
            source_path: source_path.clone(),
            encoding: CueTextEncoding::Utf8,
            title: Some("Album".into()),
            performer: None,
            files: vec![CueFile {
                path: PathBuf::from(physical_path),
                file_type: "WAVE".into(),
            }],
            tracks: vec![
                CueTrack {
                    number: 1,
                    file_index: 0,
                    title: Some("One".into()),
                    performer: None,
                    index00: None,
                    start_frame: 0,
                    end_frame: Some(300),
                },
                CueTrack {
                    number: 2,
                    file_index: 0,
                    title: Some("Two".into()),
                    performer: None,
                    index00: None,
                    start_frame: 300,
                    end_frame: None,
                },
            ],
        };
        store_sheet(&db, &original);
        let playlist = db.create_local_playlist("CUE", None).unwrap();
        db.add_media_to_local_playlist(
            &playlist.playlist_id,
            &[first_id.clone(), second_id.clone()],
        )
        .unwrap();

        let updated = CueSheet {
            cue_id: original.cue_id.clone(),
            source_path,
            encoding: CueTextEncoding::Utf8,
            title: Some("Album revised".into()),
            performer: None,
            files: original.files.clone(),
            tracks: vec![CueTrack {
                number: 1,
                file_index: 0,
                title: Some("One revised".into()),
                performer: None,
                index00: None,
                start_frame: 75,
                end_frame: Some(375),
            }],
        };
        let stored = store_sheet(&db, &updated);

        assert!(stored.contains(&first_id));
        assert!(!stored.contains(&second_id));
        assert_eq!(
            db.cue_playback_source(&first_path)
                .unwrap()
                .unwrap()
                .start_tick,
            75
        );
        assert!(db.cue_playback_source(&second_path).unwrap().is_none());
        let playlist = db
            .get_local_playlist(&playlist.playlist_id)
            .unwrap()
            .unwrap();
        assert_eq!(playlist.items.len(), 1);
        assert_eq!(playlist.items[0].media_id, first_id);
    }

    #[test]
    fn edited_cue_moves_a_track_to_another_file() {
        let db = AppDatabase::in_memory().unwrap();
        let files = ["D:/music/disc1.flac", "D:/music/disc2.flac"];
        for path in files {
            let media_id = db.record_media_stub(path).unwrap();
            db.conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE media_items SET duration_secs = 8.0, sample_rate = 48000, channels = 2 WHERE media_id = ?1",
                    params![media_id],
                )
                .unwrap();
        }
        let track = |number, file_index| CueTrack {
            number,
            file_index,
            title: None,
            performer: None,
            index00: None,
            start_frame: 0,
            end_frame: None,
        };
        let mut sheet = CueSheet {
            cue_id: "fixture-cue".into(),
            source_path: PathBuf::from("D:/music/disc.cue"),
            encoding: CueTextEncoding::Utf8,
            title: None,
            performer: None,
            files: files
                .map(|path| CueFile {
                    path: PathBuf::from(path),
                    file_type: "WAVE".into(),
                })
                .into(),
            tracks: vec![track(1, 0), track(2, 0)],
        };
        store_sheet(&db, &sheet);
        let old_path = virtual_source_path(files[0], "fixture-cue", 2);
        let old_id = media_id_for_path(&old_path);
        let playlist = db.create_local_playlist("CUE", None).unwrap();
        db.add_media_to_local_playlist(&playlist.playlist_id, std::slice::from_ref(&old_id))
            .unwrap();

        sheet.tracks[1].file_index = 1;
        let stored = store_sheet(&db, &sheet);

        let new_path = virtual_source_path(files[1], "fixture-cue", 2);
        assert!(stored.contains(&media_id_for_path(&new_path)));
        assert!(!stored.contains(&old_id));
        assert!(db.cue_playback_source(&new_path).unwrap().is_some());
        assert!(db.cue_playback_source(&old_path).unwrap().is_none());
        let conn = db.conn.lock().unwrap();
        let old_rows = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM media_items WHERE media_id = ?1) + (SELECT COUNT(*) FROM local_playlist_items WHERE media_id = ?1)",
                params![old_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(old_rows, 0);
    }

    #[test]
    fn library_root_cue_encoding_survives_database_reads() {
        let db = AppDatabase::in_memory().unwrap();
        let root_id = db
            .upsert_library_root(
                None,
                "D:/music",
                super::super::LibraryRootSourceKind::Local,
                "Music",
                super::super::LibraryRootScanStatus::Completed,
            )
            .unwrap();

        db.set_library_root_cue_encoding(root_id, CueTextEncoding::ShiftJis)
            .unwrap();

        let root = db
            .list_library_roots()
            .unwrap()
            .into_iter()
            .find(|root| root.root_id == root_id)
            .unwrap();
        assert_eq!(root.cue_encoding, "shift-jis");
    }
}
