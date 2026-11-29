use rusqlite::types::ValueRef;
use rusqlite::{params, params_from_iter, OptionalExtension};
use std::collections::{HashMap, HashSet};

use super::library_memberships::{
    cleanup_media_targets_tx, resolve_cleanup_targets_for_media_ids_tx,
};
use super::{
    media_item_from_row, media_item_from_row_with_offset, normalize_media_path_for_id, AppDatabase,
    LibraryFolderSummaryRecord, LibrarySummaryStatsRecord, LibraryTrackDetailRecord,
    LibraryTrackGroupKind, LibraryTrackGroupSummaryRecord, LibraryTrackGroupsQuery,
    LibraryTrackGroupsRecord, LibraryTrackSummaryRecord, LibraryTrackViewQuery,
    LibraryTrackViewRange, LibraryTrackViewRecord, LibraryTrackViewSortField,
    LibraryTrackViewSortOrder, MediaItemRecord,
};

pub(super) const LIBRARY_SUMMARY_STATS_SQL: &str = r#"
    WITH visible AS (
        SELECT media_items.media_id,
               COALESCE(cue_tracks.physical_media_id, media_items.media_id) AS asset_id,
               CASE WHEN cue_tracks.media_id IS NULL
                    THEN media_items.size_bytes ELSE physical_media.size_bytes END AS asset_size
        FROM media_items
        LEFT JOIN cue_tracks ON cue_tracks.media_id = media_items.media_id
        LEFT JOIN media_items physical_media ON physical_media.media_id = cue_tracks.physical_media_id
        WHERE EXISTS (
            SELECT 1 FROM library_root_memberships membership
            WHERE membership.media_id = media_items.media_id
              AND NOT EXISTS (
                  SELECT 1
                  FROM cue_tracks
                  JOIN library_root_memberships cue_membership
                    ON cue_membership.media_id = cue_tracks.media_id
                  WHERE cue_tracks.physical_media_id = media_items.media_id
                    AND cue_membership.root_id = membership.root_id
              )
        )
    ),
    per_asset AS (
        SELECT asset_id,
               COUNT(*) AS visible_count,
               MAX(COALESCE(asset_size, 0)) AS asset_size
        FROM visible
        GROUP BY asset_id
    )
    SELECT COALESCE(SUM(visible_count), 0),
           COALESCE(SUM(asset_size), 0),
           (SELECT revision FROM catalog_revision WHERE id = 1)
    FROM per_asset
"#;

const LIBRARY_VISIBLE_TRACKS_CTE: &str = r#"
    WITH visible_library_tracks AS (
        SELECT media_items.rowid AS track_key, media_items.*
        FROM media_items
        WHERE EXISTS (
            SELECT 1
            FROM library_root_memberships
            WHERE library_root_memberships.media_id = media_items.media_id
              AND NOT EXISTS (
                  SELECT 1
                  FROM cue_tracks
                  JOIN library_root_memberships cue_membership
                    ON cue_membership.media_id = cue_tracks.media_id
                  WHERE cue_tracks.physical_media_id = media_items.media_id
                    AND cue_membership.root_id = library_root_memberships.root_id
              )
        )
    )
"#;

fn library_track_summary_from_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<LibraryTrackSummaryRecord> {
    let source_path: String = row.get(1)?;
    let (folder_path, folder_label, file_name) = split_source_path_for_library(&source_path);
    let stored_size: Option<i64> = row.get(15)?;
    let bitrate_bps = match row.get_ref(8)? {
        ValueRef::Null => None,
        _ => Some(row.get(8)?),
    };
    Ok(LibraryTrackSummaryRecord {
        track_key: row.get(0)?,
        media_id: row.get(10)?,
        source_path,
        modified_at: row.get(17)?,
        created_at: row.get(19)?,
        title: row.get(2)?,
        artist: row.get(3)?,
        album: row.get(4)?,
        track_number: row.get::<_, Option<i64>>(5)?.map(|value| value as u32),
        disc_number: row
            .get::<_, Option<i64>>(18)?
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0),
        file_name,
        codec: row.get(16)?,
        folder_key: stable_key_for_text(&folder_path),
        folder_path,
        folder_label,
        duration_secs: row.get(6)?,
        sample_rate: row.get::<_, Option<i64>>(7)?.map(|value| value as u32),
        bitrate_bps,
        bits_per_sample: row.get::<_, Option<i64>>(9)?.map(|value| value as u32),
        has_cover_art: row.get::<_, i64>(13)? != 0,
        external_artwork_url: row.get(14)?,
        size_bytes: stored_size.map(|value| value as u64),
        added_at_epoch_secs: row.get::<_, i64>(11)? as u64,
        updated_at_epoch_secs: row.get::<_, i64>(12)? as u64,
    })
}

fn split_source_path_for_library(source_path: &str) -> (String, String, String) {
    let physical_path = source_path
        .split_once(crate::cue_sheet::VIRTUAL_SOURCE_MARKER)
        .map_or(source_path, |(physical, _)| physical);
    let normalized = normalize_media_path_for_id(physical_path)
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    let Some(index) = normalized.rfind('/') else {
        return (String::new(), String::new(), normalized.trim().to_string());
    };
    let folder_path = normalized[..index].to_string();
    let file_name = normalized[index + 1..].to_string();
    let folder_label = folder_path
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(folder_path.as_str())
        .to_string();
    (folder_path, folder_label, file_name)
}

fn stable_key_for_text(value: &str) -> String {
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;
    let hash = value.as_bytes().iter().fold(FNV_OFFSET, |acc, byte| {
        (acc ^ u64::from(*byte)).wrapping_mul(FNV_PRIME)
    });
    format!("{:016x}", hash)
}

fn normalize_query(value: &str) -> String {
    value.trim().to_lowercase()
}

fn track_matches_queries(track: &LibraryTrackSummaryRecord, queries: &[String]) -> bool {
    if queries.is_empty() {
        return true;
    }
    let haystack = [
        track.title.as_deref(),
        track.artist.as_deref(),
        track.album.as_deref(),
        Some(track.file_name.as_str()),
        Some(track.folder_label.as_str()),
    ]
    .into_iter()
    .flatten()
    .filter(|value| !value.is_empty())
    .collect::<Vec<_>>()
    .join("\n")
    .to_lowercase();
    queries.iter().all(|query| haystack.contains(query))
}

fn normalized_folder_path(value: &str) -> String {
    normalize_media_path_for_id(value)
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

fn track_is_in_folder(track: &LibraryTrackSummaryRecord, folder_path: &str) -> bool {
    let parent = normalized_folder_path(folder_path);
    let child = normalized_folder_path(&track.folder_path);
    child == parent || child.starts_with(&format!("{}/", parent))
}

fn compare_text(left: Option<&str>, right: Option<&str>) -> std::cmp::Ordering {
    left.unwrap_or("")
        .trim()
        .to_lowercase()
        .cmp(&right.unwrap_or("").trim().to_lowercase())
}

fn fallback_group_key(kind: LibraryTrackGroupKind) -> &'static str {
    match kind {
        LibraryTrackGroupKind::Artists => "__unknown_artist",
        LibraryTrackGroupKind::Albums => "__unknown_album",
    }
}

fn split_artist_groups(artist: Option<&str>, fallback_key: &str) -> Vec<(String, Option<String>)> {
    let Some(artist) = artist.map(str::trim).filter(|value| !value.is_empty()) else {
        return vec![(fallback_key.to_string(), None)];
    };
    let groups = artist
        .split(['/', '、', '，', ',', ';', '&'])
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| (value.to_string(), Some(value.to_string())))
        .collect::<Vec<_>>();
    if groups.is_empty() {
        vec![(fallback_key.to_string(), None)]
    } else {
        groups
    }
}

fn track_group_keys(
    track: &LibraryTrackSummaryRecord,
    kind: LibraryTrackGroupKind,
) -> Vec<(String, Option<String>)> {
    let fallback_key = fallback_group_key(kind);
    match kind {
        LibraryTrackGroupKind::Artists => {
            split_artist_groups(track.artist.as_deref(), fallback_key)
        }
        LibraryTrackGroupKind::Albums => {
            let label = track
                .album
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty());
            match label {
                Some(value) => vec![(value.to_string(), Some(value.to_string()))],
                None => vec![(fallback_key.to_string(), None)],
            }
        }
    }
}

fn group_summaries_for_tracks(
    tracks: &[LibraryTrackSummaryRecord],
    kind: LibraryTrackGroupKind,
) -> Vec<LibraryTrackGroupSummaryRecord> {
    #[derive(Default)]
    struct GroupAccumulator {
        label: Option<String>,
        count: u64,
        artwork_track_key: Option<i64>,
        has_cover_art: bool,
        external_artwork_url: Option<String>,
    }

    let mut groups = HashMap::<String, GroupAccumulator>::new();
    for track in tracks {
        for (key, label) in track_group_keys(track, kind) {
            let entry = groups.entry(key).or_insert_with(|| GroupAccumulator {
                label: label.clone(),
                ..Default::default()
            });
            if entry.label.is_none() {
                entry.label = label;
            }
            entry.count += 1;
            if entry.artwork_track_key.is_none()
                && (track.has_cover_art || track.external_artwork_url.is_some())
            {
                entry.artwork_track_key = Some(track.track_key);
                entry.has_cover_art = track.has_cover_art;
                entry.external_artwork_url = track.external_artwork_url.clone();
            }
        }
    }

    let mut summaries = groups
        .into_iter()
        .map(|(key, group)| LibraryTrackGroupSummaryRecord {
            key,
            label: group.label,
            count: group.count,
            artwork_track_key: group.artwork_track_key,
            has_cover_art: group.has_cover_art,
            external_artwork_url: group.external_artwork_url,
        })
        .collect::<Vec<_>>();
    summaries.sort_by(|left, right| {
        left.label
            .as_deref()
            .unwrap_or(&left.key)
            .to_lowercase()
            .cmp(&right.label.as_deref().unwrap_or(&right.key).to_lowercase())
    });
    summaries
}

fn track_is_in_group(
    track: &LibraryTrackSummaryRecord,
    kind: LibraryTrackGroupKind,
    group_key: &str,
) -> bool {
    track_group_keys(track, kind)
        .iter()
        .any(|(key, _)| key == group_key)
}

fn sort_tracks_for_view(
    tracks: &mut [LibraryTrackSummaryRecord],
    field: LibraryTrackViewSortField,
    order: LibraryTrackViewSortOrder,
) {
    if field == LibraryTrackViewSortField::Default || order == LibraryTrackViewSortOrder::Default {
        return;
    }
    tracks.sort_by(|left, right| {
        let result = match field {
            LibraryTrackViewSortField::Default => std::cmp::Ordering::Equal,
            LibraryTrackViewSortField::Title => compare_text(
                left.title.as_deref().or(Some(left.file_name.as_str())),
                right.title.as_deref().or(Some(right.file_name.as_str())),
            ),
            LibraryTrackViewSortField::Artist => {
                compare_text(left.artist.as_deref(), right.artist.as_deref())
            }
            LibraryTrackViewSortField::Album => {
                compare_text(left.album.as_deref(), right.album.as_deref())
            }
            LibraryTrackViewSortField::TrackNumber => left
                .track_number
                .unwrap_or(0)
                .cmp(&right.track_number.unwrap_or(0)),
            LibraryTrackViewSortField::Filename => compare_text(
                Some(left.file_name.as_str()),
                Some(right.file_name.as_str()),
            ),
            LibraryTrackViewSortField::Duration => left
                .duration_secs
                .unwrap_or(0.0)
                .total_cmp(&right.duration_secs.unwrap_or(0.0)),
            LibraryTrackViewSortField::Size => left
                .size_bytes
                .unwrap_or(0)
                .cmp(&right.size_bytes.unwrap_or(0)),
            LibraryTrackViewSortField::CreateTime => {
                left.added_at_epoch_secs.cmp(&right.added_at_epoch_secs)
            }
            LibraryTrackViewSortField::UpdatedTime => {
                left.updated_at_epoch_secs.cmp(&right.updated_at_epoch_secs)
            }
        };
        if order == LibraryTrackViewSortOrder::Desc {
            result.reverse()
        } else {
            result
        }
    });
}

fn filter_and_sort_library_tracks(
    tracks: Vec<LibraryTrackSummaryRecord>,
    query_terms: &[String],
    folder_path: Option<&str>,
    sort_field: LibraryTrackViewSortField,
    sort_order: LibraryTrackViewSortOrder,
) -> (
    Vec<LibraryTrackSummaryRecord>,
    Vec<LibraryFolderSummaryRecord>,
) {
    let queries = query_terms
        .iter()
        .map(|value| normalize_query(value))
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>();
    let query_filtered = tracks
        .into_iter()
        .filter(|track| track_matches_queries(track, &queries))
        .collect::<Vec<_>>();
    let folders = build_library_folder_summaries(&query_filtered);
    let mut filtered = match folder_path {
        Some(path) if !path.trim().is_empty() => query_filtered
            .into_iter()
            .filter(|track| track_is_in_folder(track, path))
            .collect::<Vec<_>>(),
        _ => query_filtered,
    };
    sort_tracks_for_view(&mut filtered, sort_field, sort_order);
    (filtered, folders)
}

fn add_library_folder_summary(
    folders: &mut HashMap<String, LibraryFolderSummaryRecord>,
    key: &str,
    path: &str,
    label: &str,
) {
    let folder = folders
        .entry(key.to_owned())
        .or_insert_with(|| LibraryFolderSummaryRecord {
            key: key.to_owned(),
            label: if label.is_empty() {
                path.to_owned()
            } else {
                label.to_owned()
            },
            path: path.to_owned(),
            count: 0,
        });
    folder.count += 1;
}

fn finish_library_folder_summaries(
    folders: HashMap<String, LibraryFolderSummaryRecord>,
) -> Vec<LibraryFolderSummaryRecord> {
    let mut folders = folders.into_values().collect::<Vec<_>>();
    folders.sort_by(|left, right| {
        left.label
            .to_lowercase()
            .cmp(&right.label.to_lowercase())
            .then_with(|| left.path.to_lowercase().cmp(&right.path.to_lowercase()))
    });
    folders
}

fn build_library_folder_summaries(
    tracks: &[LibraryTrackSummaryRecord],
) -> Vec<LibraryFolderSummaryRecord> {
    let mut folders = HashMap::new();
    for track in tracks {
        add_library_folder_summary(
            &mut folders,
            &track.folder_key,
            &track.folder_path,
            &track.folder_label,
        );
    }
    finish_library_folder_summaries(folders)
}

fn unique_media_size_bytes(tracks: &[LibraryTrackSummaryRecord]) -> u64 {
    let mut assets = HashSet::with_capacity(tracks.len());
    tracks
        .iter()
        .filter_map(|track| {
            let asset_path = track
                .source_path
                .split_once(crate::cue_sheet::VIRTUAL_SOURCE_MARKER)
                .map_or(track.source_path.as_str(), |(physical, _)| physical);
            assets
                .insert(asset_path)
                .then_some(track.size_bytes.unwrap_or(0))
        })
        .sum()
}

impl AppDatabase {
    pub fn recent_media_items(&self, limit: usize) -> Result<Vec<MediaItemRecord>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT media_id, source_path, source_kind, title, artist, album, track_number, disc_number,
                       genre, year, duration_secs, sample_rate, channels, bitrate_bps, bits_per_sample,
                       updated_at,
                       EXISTS (
                           SELECT 1
                           FROM cover_art_cache
                           WHERE cover_art_cache.media_id = media_items.media_id
                           LIMIT 1
                       ) AS has_cover_art,
                       external_artwork_url,
                       size_bytes
                FROM media_items
                ORDER BY updated_at DESC, media_id DESC
                LIMIT ?1
                "#,
            )
            .map_err(|e| format!("Failed to prepare media items query: {}", e))?;

        let rows = stmt
            .query_map(params![limit as i64], media_item_from_row)
            .map_err(|e| format!("Failed to query media items: {}", e))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to decode media items: {}", e))
    }

    pub fn list_media_items(&self) -> Result<Vec<MediaItemRecord>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT media_id, source_path, source_kind, title, artist, album, track_number, disc_number,
                       genre, year, duration_secs, sample_rate, channels, bitrate_bps, bits_per_sample,
                       updated_at,
                       EXISTS (
                           SELECT 1
                           FROM cover_art_cache
                           WHERE cover_art_cache.media_id = media_items.media_id
                           LIMIT 1
                       ) AS has_cover_art,
                       external_artwork_url,
                       size_bytes
                FROM media_items
                ORDER BY lower(COALESCE(title, source_path)), media_id
                "#,
            )
            .map_err(|e| format!("Failed to prepare media items list query: {}", e))?;

        let rows = stmt
            .query_map([], media_item_from_row)
            .map_err(|e| format!("Failed to query media items list: {}", e))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to decode media items list: {}", e))
    }

    /// Derive counts and revision from the same materialized catalog read.
    pub(crate) fn library_stats_for_tracks(
        tracks: &[LibraryTrackSummaryRecord],
        revision: String,
    ) -> LibrarySummaryStatsRecord {
        let total_count = tracks.len() as u64;
        let total_size_bytes = unique_media_size_bytes(tracks);
        LibrarySummaryStatsRecord {
            total_count,
            total_size_bytes,
            revision,
        }
    }

    pub fn library_summary_stats(&self) -> Result<LibrarySummaryStatsRecord, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(LIBRARY_SUMMARY_STATS_SQL, [], |row| {
            let total_count = row.get::<_, i64>(0)? as u64;
            let total_size_bytes = row.get::<_, i64>(1)? as u64;
            let revision = row.get::<_, i64>(2)?;
            Ok(LibrarySummaryStatsRecord {
                total_count,
                total_size_bytes,
                revision: revision.to_string(),
            })
        })
        .map_err(|e| format!("Failed to read library summary stats: {}", e))
    }

    fn library_track_snapshot_on(
        conn: &rusqlite::Connection,
        known: Option<&str>,
    ) -> Result<Option<(LibrarySummaryStatsRecord, Vec<LibraryTrackSummaryRecord>)>, String> {
        let revision: i64 = conn
            .query_row(
                "SELECT revision FROM catalog_revision WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        let revision = revision.to_string();
        if known == Some(revision.as_str()) {
            return Ok(None);
        }
        let tracks = Self::library_tracks_on(conn, None)?;
        let stats = Self::library_stats_for_tracks(&tracks, revision);
        Ok(Some((stats, tracks)))
    }

    fn library_tracks_snapshot(
        &self,
    ) -> Result<(LibrarySummaryStatsRecord, Vec<LibraryTrackSummaryRecord>), String> {
        let snapshot = {
            let conn = self.conn.lock().map_err(|error| error.to_string())?;
            let tx = conn
                .unchecked_transaction()
                .map_err(|error| error.to_string())?;
            Self::library_track_snapshot_on(&tx, None)?
        };
        snapshot.ok_or_else(|| "Missing catalog snapshot".to_string())
    }

    pub fn library_catalog_if_changed(
        &self,
        known: Option<&str>,
    ) -> Result<Option<super::LibraryCatalogRecord>, String> {
        let conn = self.conn.lock().map_err(|error| error.to_string())?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|error| error.to_string())?;
        let Some((stats, tracks)) = Self::library_track_snapshot_on(&tx, known)? else {
            return Ok(None);
        };
        let folders = build_library_folder_summaries(&tracks);
        let roots = Self::library_roots_on(&tx)?;
        Ok(Some(super::LibraryCatalogRecord {
            stats,
            tracks,
            folders,
            roots,
        }))
    }

    pub fn list_library_track_summaries(&self) -> Result<Vec<LibraryTrackSummaryRecord>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        Self::library_tracks_on(&conn, None)
    }

    fn library_tracks_on(
        conn: &rusqlite::Connection,
        page: Option<(i64, i64)>,
    ) -> Result<Vec<LibraryTrackSummaryRecord>, String> {
        let (limit, offset) = page.unwrap_or((-1, 0));
        let sql = format!(
            r#"{LIBRARY_VISIBLE_TRACKS_CTE}
                SELECT track_key, source_path, title, artist, album, track_number, duration_secs,
                       sample_rate, bitrate_bps, bits_per_sample,
                       media_id, added_at, updated_at,
                       EXISTS (
                           SELECT 1
                           FROM cover_art_cache
                           WHERE cover_art_cache.media_id = media_items.media_id
                           LIMIT 1
                       ) AS has_cover_art,
                       external_artwork_url,
                       size_bytes, codec, mtime, disc_number, file_created_at
                FROM visible_library_tracks AS media_items
                ORDER BY lower(COALESCE(NULLIF(title, ''), source_path)), media_id
                LIMIT ?1 OFFSET ?2"#
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("Failed to prepare library summaries query: {}", e))?;

        let rows = stmt
            .query_map(params![limit, offset], library_track_summary_from_row)
            .map_err(|e| format!("Failed to query library summaries: {}", e))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to decode library summaries: {}", e))
    }

    fn plain_library_page_on(
        conn: &rusqlite::Connection,
        range: LibraryTrackViewRange,
    ) -> Result<
        (
            LibrarySummaryStatsRecord,
            Vec<LibraryFolderSummaryRecord>,
            Vec<LibraryTrackSummaryRecord>,
        ),
        String,
    > {
        let revision: i64 = conn
            .query_row(
                "SELECT revision FROM catalog_revision WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;

        let mut folder_counts = HashMap::new();
        let mut assets = HashSet::new();
        let mut total_count = 0u64;
        let mut total_size_bytes = 0u64;
        let mut statement = conn
        .prepare(&format!(
            "{LIBRARY_VISIBLE_TRACKS_CTE} SELECT source_path, size_bytes FROM visible_library_tracks"
        ))
        .map_err(|error| format!("Failed to prepare library page statistics: {error}"))?;
        let mut rows = statement
            .query([])
            .map_err(|error| format!("Failed to query library page statistics: {error}"))?;
        while let Some(row) = rows
            .next()
            .map_err(|error| format!("Failed to read library page statistics: {error}"))?
        {
            let source_path: String = row
                .get(0)
                .map_err(|error| format!("Failed to decode library page path: {error}"))?;
            let size_bytes: Option<i64> = row
                .get(1)
                .map_err(|error| format!("Failed to decode library page size: {error}"))?;
            total_count += 1;
            let asset_path = source_path
                .split_once(crate::cue_sheet::VIRTUAL_SOURCE_MARKER)
                .map_or(source_path.as_str(), |(physical, _)| physical);
            if assets.insert(asset_path.to_owned()) {
                total_size_bytes += size_bytes.unwrap_or(0) as u64;
            }
            let (folder_path, folder_label, _) = split_source_path_for_library(&source_path);
            add_library_folder_summary(
                &mut folder_counts,
                &stable_key_for_text(&folder_path),
                &folder_path,
                &folder_label,
            );
        }

        let start = range.start;
        let length = range.end.saturating_sub(start);
        let limit = i64::try_from(length).unwrap_or(i64::MAX);
        let offset = i64::try_from(start).unwrap_or(i64::MAX);
        let page = Self::library_tracks_on(conn, Some((limit, offset)))?;
        let stats = LibrarySummaryStatsRecord {
            total_count,
            total_size_bytes,
            revision: revision.to_string(),
        };
        Ok((stats, finish_library_folder_summaries(folder_counts), page))
    }

    pub fn library_track_view(
        &self,
        query: LibraryTrackViewQuery,
    ) -> Result<LibraryTrackViewRecord, String> {
        let plain_page = query
            .queries
            .iter()
            .all(|term| normalize_query(term).is_empty())
            && query
                .folder_path
                .as_deref()
                .is_none_or(|path| path.trim().is_empty())
            && (query.sort.field == LibraryTrackViewSortField::Default
                || query.sort.order == LibraryTrackViewSortOrder::Default)
            && !query.include_media_ids;
        if plain_page {
            if let Some(range) = query.range {
                let conn = self.conn.lock().map_err(|error| error.to_string())?;
                let tx = conn
                    .unchecked_transaction()
                    .map_err(|error| error.to_string())?;
                let (stats, folders, rows) = Self::plain_library_page_on(&tx, range)?;
                return Ok(LibraryTrackViewRecord {
                    revision: stats.revision,
                    library_total_count: stats.total_count,
                    library_total_size_bytes: stats.total_size_bytes,
                    total_count: stats.total_count,
                    total_size_bytes: stats.total_size_bytes,
                    folders,
                    rows,
                    media_ids: None,
                });
            }
        }

        let (stats, tracks) = self.library_tracks_snapshot()?;
        let (folder_filtered, folders) = filter_and_sort_library_tracks(
            tracks,
            &query.queries,
            query.folder_path.as_deref(),
            query.sort.field,
            query.sort.order,
        );

        let total_count = folder_filtered.len() as u64;
        let total_size_bytes = unique_media_size_bytes(&folder_filtered);
        let media_ids = query.include_media_ids.then(|| {
            folder_filtered
                .iter()
                .map(|track| track.media_id.clone())
                .collect()
        });
        let rows = match query.range {
            Some(range) => {
                let start = range.start.min(folder_filtered.len());
                let end = range.end.max(start).min(folder_filtered.len());
                folder_filtered[start..end].to_vec()
            }
            None => folder_filtered,
        };

        Ok(LibraryTrackViewRecord {
            revision: stats.revision,
            library_total_count: stats.total_count,
            library_total_size_bytes: stats.total_size_bytes,
            total_count,
            total_size_bytes,
            folders,
            rows,
            media_ids,
        })
    }

    pub fn library_track_groups(
        &self,
        query: LibraryTrackGroupsQuery,
    ) -> Result<LibraryTrackGroupsRecord, String> {
        let (stats, tracks) = self.library_tracks_snapshot()?;
        let (folder_filtered, folders) = filter_and_sort_library_tracks(
            tracks,
            &query.queries,
            query.folder_path.as_deref(),
            query.sort.field,
            query.sort.order,
        );

        let groups = group_summaries_for_tracks(&folder_filtered, query.kind);
        let selected_group_key = query
            .selected_group_key
            .filter(|key| groups.iter().any(|group| group.key == *key))
            .or_else(|| groups.first().map(|group| group.key.clone()));
        let rows = selected_group_key
            .as_deref()
            .map(|group_key| {
                folder_filtered
                    .iter()
                    .filter(|track| track_is_in_group(track, query.kind, group_key))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let total_count = folder_filtered.len() as u64;
        let total_size_bytes = unique_media_size_bytes(&folder_filtered);

        Ok(LibraryTrackGroupsRecord {
            revision: stats.revision,
            library_total_count: stats.total_count,
            library_total_size_bytes: stats.total_size_bytes,
            total_count,
            total_size_bytes,
            folders,
            groups,
            selected_group_key,
            rows,
        })
    }

    pub fn library_folder_summaries_for_tracks(
        &self,
        tracks: &[LibraryTrackSummaryRecord],
    ) -> Vec<LibraryFolderSummaryRecord> {
        build_library_folder_summaries(tracks)
    }

    pub fn library_track_detail(
        &self,
        track_key: i64,
    ) -> Result<Option<LibraryTrackDetailRecord>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            r#"
            SELECT rowid, media_id, source_path, source_kind, title, artist, album, track_number, disc_number,
                   genre, year, duration_secs, sample_rate, channels, bitrate_bps, bits_per_sample,
                   updated_at,
                   EXISTS (
                       SELECT 1
                       FROM cover_art_cache
                       WHERE cover_art_cache.media_id = media_items.media_id
                       LIMIT 1
                   ) AS has_cover_art,
                   external_artwork_url,
                   size_bytes
             FROM media_items
             WHERE rowid = ?1
               AND EXISTS (
                   SELECT 1
                   FROM library_root_memberships
                   WHERE library_root_memberships.media_id = media_items.media_id
               )
            LIMIT 1
            "#,
            params![track_key],
            |row| {
                Ok(LibraryTrackDetailRecord {
                    track_key: row.get(0)?,
                    item: media_item_from_row_with_offset(row, 1)?,
                })
            },
        )
        .optional()
        .map_err(|e| format!("Failed to read library track detail '{}': {}", track_key, e))
    }

    pub fn media_id_for_track_key(&self, track_key: i64) -> Result<Option<String>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            r#"
            SELECT media_id
            FROM media_items
            WHERE rowid = ?1
              AND EXISTS (
                  SELECT 1
                  FROM library_root_memberships
                  WHERE library_root_memberships.media_id = media_items.media_id
              )
            LIMIT 1
            "#,
            params![track_key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("Failed to read media id for track '{}': {}", track_key, e))
    }

    pub fn source_paths_for_media_ids(
        &self,
        media_ids: &[String],
    ) -> Result<Vec<(String, String)>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut path_by_media_id = HashMap::with_capacity(media_ids.len());
        for chunk in media_ids.chunks(500) {
            if chunk.is_empty() {
                continue;
            }
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT media_id, source_path FROM media_items WHERE media_id IN ({}) AND EXISTS (SELECT 1 FROM library_root_memberships WHERE library_root_memberships.media_id = media_items.media_id)",
                placeholders
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| format!("Failed to prepare library media id lookup: {}", e))?;
            let rows = stmt
                .query_map(params_from_iter(chunk.iter()), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|e| format!("Failed to query library media id lookup: {}", e))?;
            for row in rows {
                let (media_id, source_path) =
                    row.map_err(|e| format!("Failed to decode library media id lookup: {}", e))?;
                path_by_media_id.insert(media_id, source_path);
            }
        }
        Ok(media_ids
            .iter()
            .filter_map(|media_id| {
                path_by_media_id
                    .get(media_id)
                    .map(|source_path| (media_id.clone(), source_path.clone()))
            })
            .collect())
    }

    pub fn delete_media_items(&self, media_ids: &[String]) -> Result<u64, String> {
        Ok(self
            .delete_media_items_with_cleanup_report(media_ids)?
            .removed_media_count)
    }

    pub fn delete_media_items_with_cleanup_report(
        &self,
        media_ids: &[String],
    ) -> Result<super::LibraryCleanupReport, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Failed to start complete media delete transaction: {}", e))?;
        let targets = resolve_cleanup_targets_for_media_ids_tx(&tx, media_ids)?;
        let report = cleanup_media_targets_tx(&tx, &targets)?;

        tx.commit()
            .map_err(|e| format!("Failed to commit complete media delete transaction: {}", e))?;
        Ok(report)
    }
}

#[cfg(test)]
mod revision_tests {
    use super::*;
    #[test]
    fn catalog_revision_tracks_content_without_second_resolution_collisions() {
        let db = AppDatabase::in_memory().unwrap();
        let first = db.library_catalog_if_changed(None).unwrap().unwrap();
        assert!(db
            .library_catalog_if_changed(Some(&first.stats.revision))
            .unwrap()
            .is_none());
        {
            let conn = db.conn.lock().unwrap();
            conn.execute_batch("INSERT INTO media_items(media_id, source_path, source_kind, title, added_at, updated_at) VALUES ('a','a.wav','local','before',1,1);
                INSERT INTO library_roots(source_path,source_kind,display_name,updated_at) VALUES ('music','local','Music',1);
                INSERT INTO library_root_memberships(root_id,media_id,created_at,updated_at) VALUES (1,'a',1,1);").unwrap();
        }
        let before = db
            .library_catalog_if_changed(Some(&first.stats.revision))
            .unwrap()
            .unwrap();
        assert_eq!(before.tracks.len(), 1);
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE media_items SET title='after' WHERE media_id='a'",
                [],
            )
            .unwrap();
        let after = db
            .library_catalog_if_changed(Some(&before.stats.revision))
            .unwrap()
            .unwrap();
        assert_eq!(after.tracks[0].title.as_deref(), Some("after"));
        assert_ne!(before.stats.revision, after.stats.revision);
        db.conn
            .lock()
            .unwrap()
            .execute("UPDATE media_items SET updated_at=2 WHERE media_id='a'", [])
            .unwrap();
        assert!(db
            .library_catalog_if_changed(Some(&after.stats.revision))
            .unwrap()
            .is_none());
        db.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM library_root_memberships", [])
            .unwrap();
        let deleted = db
            .library_catalog_if_changed(Some(&after.stats.revision))
            .unwrap()
            .unwrap();
        assert!(deleted.tracks.is_empty());
        assert_ne!(deleted.stats.revision, after.stats.revision);
        assert_eq!(
            db.library_summary_stats().unwrap().revision,
            deleted.stats.revision
        );
    }
}
