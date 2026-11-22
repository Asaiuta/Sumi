use rusqlite::{params, OptionalExtension, TransactionBehavior};

use super::{media_id_for_path, now_epoch_secs_i64, AppDatabase};
use crate::cue_sheet::{virtual_source_path, CueSheet};

#[derive(Debug, Clone, PartialEq)]
pub struct CuePlaybackSource {
    pub physical_path: String,
    pub start_tick: u64,
    pub end_tick: Option<u64>,
    pub frame_range: (u64, u64),
    pub duration_secs: f64,
}

impl AppDatabase {
    pub fn store_cue_sheet(&self, sheet: &CueSheet) -> Result<Vec<String>, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("Failed to start CUE sheet transaction: {error}"))?;
        let now = now_epoch_secs_i64();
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
                sheet.cue_id,
                sheet.source_path.to_string_lossy().as_ref(),
                sheet.title,
                sheet.performer,
                encoding_name(sheet.encoding),
                now,
            ],
        )
        .map_err(|error| format!("Failed to record CUE sheet: {error}"))?;
        let mut seen = Vec::with_capacity(sheet.files.len() + sheet.tracks.len());
        for file in &sheet.files {
            let physical_path = file.path.to_string_lossy().into_owned();
            let physical_id = media_id_for_path(&physical_path);
            let exists = tx
                .query_row(
                    "SELECT 1 FROM media_items WHERE media_id = ?1",
                    params![physical_id],
                    |_| Ok(()),
                )
                .optional()
                .map_err(|error| format!("Failed to inspect CUE audio file: {error}"))?
                .is_some();
            if !exists {
                return Err(format!(
                    "CUE audio file has no indexed metadata: {physical_path}"
                ));
            }
            seen.push(physical_id);
        }

        for track in &sheet.tracks {
            let file = sheet.files.get(track.file_index).ok_or_else(|| {
                format!(
                    "CUE track {:02} references a missing FILE entry",
                    track.number
                )
            })?;
            let physical_path = file.path.to_string_lossy().into_owned();
            let physical_id = media_id_for_path(&physical_path);
            let physical = tx
                .query_row(
                    r#"
                    SELECT title, artist, album, duration_secs, sample_rate, channels, bitrate_bps,
                           bits_per_sample, external_artwork_url, added_at, size_bytes, codec
                    FROM media_items WHERE media_id = ?1
                    "#,
                    params![physical_id],
                    |row| {
                        Ok((
                            row.get::<_, Option<String>>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, Option<String>>(2)?,
                            row.get::<_, Option<f64>>(3)?,
                            row.get::<_, Option<i64>>(4)?,
                            row.get::<_, Option<i64>>(5)?,
                            row.get::<_, Option<f64>>(6)?,
                            row.get::<_, Option<i64>>(7)?,
                            row.get::<_, Option<String>>(8)?,
                            row.get::<_, i64>(9)?,
                            row.get::<_, Option<i64>>(10)?,
                            row.get::<_, Option<String>>(11)?,
                        ))
                    },
                )
                .map_err(|error| format!("Failed to read CUE audio metadata: {error}"))?;
            let duration_secs = physical
                .3
                .ok_or_else(|| format!("CUE audio duration is unknown: {physical_path}"))?;
            let sample_rate = physical
                .4
                .ok_or_else(|| format!("CUE audio sample rate is unknown: {physical_path}"))?;
            if !duration_secs.is_finite() || duration_secs <= 0.0 || sample_rate <= 0 {
                return Err(format!("CUE audio metadata is invalid: {physical_path}"));
            }
            if track
                .end_frame
                .is_some_and(|end_tick| end_tick <= track.start_frame)
            {
                return Err(format!(
                    "CUE track {:02} extends beyond its audio file",
                    track.number
                ));
            }
            let segment_duration = track.end_frame.map_or_else(
                || duration_secs - track.start_frame as f64 / 75.0,
                |end_tick| (end_tick - track.start_frame) as f64 / 75.0,
            );
            if !segment_duration.is_finite() || segment_duration <= 0.0 {
                return Err(format!(
                    "CUE track {:02} extends beyond its audio file",
                    track.number
                ));
            }
            let start_tick = i64::try_from(track.start_frame)
                .map_err(|_| "CUE track start exceeds the database range".to_string())?;
            let end_tick = track
                .end_frame
                .map(i64::try_from)
                .transpose()
                .map_err(|_| "CUE track end exceeds the database range".to_string())?;

            let source_path = virtual_source_path(&physical_path, &sheet.cue_id, track.number);
            let media_id = media_id_for_path(&source_path);
            let track_title = track
                .title
                .as_deref()
                .or(physical.0.as_deref())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Track {:02}", track.number));
            let track_artist = track
                .performer
                .as_deref()
                .or(sheet.performer.as_deref())
                .or(physical.1.as_deref());
            let track_album = sheet.title.as_deref().or(physical.2.as_deref());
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
                    physical.5,
                    physical.6,
                    physical.7,
                    physical.8,
                    physical.9,
                    now,
                    physical.10,
                    physical.11,
                ],
            )
            .map_err(|error| format!("Failed to record virtual CUE track: {error}"))?;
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
                    sheet.cue_id,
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
            .map_err(|error| format!("Failed to map virtual CUE track: {error}"))?;
            tx.execute(
                "DELETE FROM cover_art_cache WHERE cover_art_id = ?1",
                params![format!("{media_id}:cover")],
            )
            .map_err(|error| format!("Failed to refresh virtual CUE artwork: {error}"))?;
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
            .map_err(|error| format!("Failed to share physical CUE artwork: {error}"))?;
            seen.push(media_id);
        }

        tx.commit()
            .map_err(|error| format!("Failed to commit CUE sheet: {error}"))?;
        Ok(seen)
    }

    pub fn cue_playback_source(
        &self,
        source_path: &str,
    ) -> Result<Option<CuePlaybackSource>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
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
            .map_err(|error| format!("Failed to resolve CUE playback source: {error}"))?;
        source
            .map(
                |(physical_path, start_tick, end_tick, sample_rate, duration_secs)| {
                    let start_tick = u64::try_from(start_tick)
                        .map_err(|_| "CUE track start is invalid".to_string())?;
                    let end_tick = end_tick
                        .map(u64::try_from)
                        .transpose()
                        .map_err(|_| "CUE track end is invalid".to_string())?;
                    let sample_rate = sample_rate
                        .and_then(|rate| u32::try_from(rate).ok())
                        .filter(|rate| *rate > 0)
                        .ok_or_else(|| "CUE audio sample rate is unknown".to_string())?;
                    let duration_secs = duration_secs
                        .filter(|duration| duration.is_finite() && *duration > 0.0)
                        .ok_or_else(|| "CUE audio duration is unknown".to_string())?;
                    let frame_range = crate::cue_sheet::frame_range_for_audio(
                        start_tick,
                        end_tick,
                        sample_rate,
                        None,
                        Some(duration_secs),
                    )?;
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

        let seen = db.store_cue_sheet(&sheet).unwrap();
        assert_eq!(seen.len(), 3);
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
            db.store_cue_sheet(&CueSheet {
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
            })
            .unwrap();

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
            db.list_queue_entries("active").unwrap()[0].source_path,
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
    fn library_root_cue_encoding_survives_database_reads() {
        let db = AppDatabase::in_memory().unwrap();
        let root_id = db
            .upsert_library_root(None, "D:/music", "local", "Music", "completed")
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
