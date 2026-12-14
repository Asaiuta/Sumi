//! Unicode search, folder selection, sorting and artist/album grouping.
use super::path::normalized_folder_path;
use super::summary::{folders_for_tracks, unique_media_size_bytes};
use super::*;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LibraryTrackSearchFields<'a> {
    pub title: Option<&'a str>,
    pub artist: Option<&'a str>,
    pub album: Option<&'a str>,
    pub file_name: &'a str,
    pub folder_label: &'a str,
}

pub fn track_search_fields(track: &LibraryTrackSummaryRecord) -> LibraryTrackSearchFields<'_> {
    LibraryTrackSearchFields {
        title: track.title.as_deref(),
        artist: track.artist.as_deref(),
        album: track.album.as_deref(),
        file_name: &track.file_name,
        folder_label: &track.folder_label,
    }
}

pub fn split_artist_names(artist: Option<&str>) -> impl Iterator<Item = &str> {
    artist
        .into_iter()
        .flat_map(|value| value.split(['/', '、', '，', ',', ';', '&']))
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

impl LibraryTrackViewQuery {
    pub(crate) fn plain_page(&self) -> Option<LibraryTrackViewRange> {
        let plain_page = self
            .queries
            .iter()
            .all(|term| normalize_query(term).is_empty())
            && self
                .folder_path
                .as_deref()
                .is_none_or(|path| path.trim().is_empty())
            && (self.sort.field == LibraryTrackViewSortField::Default
                || self.sort.order == LibraryTrackViewSortOrder::Default)
            && !self.include_media_ids;
        plain_page.then_some(self.range).flatten()
    }
}

pub(crate) fn project_view(
    stats: LibrarySummaryStatsRecord,
    tracks: &[LibraryTrackSummaryRecord],
    query: LibraryTrackViewQuery,
) -> LibraryTrackViewRecord {
    let (folder_filtered, folders) = filter_and_sort_library_tracks(
        tracks,
        &query.queries,
        query.folder_path.as_deref(),
        query.sort.field,
        query.sort.order,
    );

    let total_count = folder_filtered.len() as u64;
    let total_size_bytes = unique_media_size_bytes(folder_filtered.iter().copied());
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
            folder_filtered
                .into_iter()
                .skip(start)
                .take(end - start)
                .cloned()
                .collect()
        }
        None => folder_filtered.into_iter().cloned().collect(),
    };

    LibraryTrackViewRecord {
        revision: stats.revision,
        library_total_count: stats.total_count,
        library_total_size_bytes: stats.total_size_bytes,
        total_count,
        total_size_bytes,
        folders,
        rows,
        media_ids,
    }
}

pub(crate) fn project_groups(
    stats: LibrarySummaryStatsRecord,
    tracks: &[LibraryTrackSummaryRecord],
    query: LibraryTrackGroupsQuery,
) -> LibraryTrackGroupsRecord {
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
    let total_count = folder_filtered.len() as u64;
    let total_size_bytes = unique_media_size_bytes(folder_filtered.iter().copied());
    let rows = match selected_group_key.as_deref() {
        Some(group_key) => folder_filtered
            .into_iter()
            .filter(|track| track_is_in_group(track, query.kind, group_key))
            .cloned()
            .collect(),
        None => Vec::new(),
    };

    LibraryTrackGroupsRecord {
        revision: stats.revision,
        library_total_count: stats.total_count,
        library_total_size_bytes: stats.total_size_bytes,
        total_count,
        total_size_bytes,
        folders,
        groups,
        selected_group_key,
        rows,
    }
}

fn normalize_query(value: &str) -> String {
    value.trim().to_lowercase()
}

fn track_matches_queries(
    track: &LibraryTrackSummaryRecord,
    queries: &[String],
    haystack: &mut String,
    lowercase_haystack: &mut String,
) -> bool {
    if queries.is_empty() {
        return true;
    }
    let fields = track_search_fields(track);
    query_matches_fields_with_buffers(
        [
            fields.title,
            fields.artist,
            fields.album,
            Some(fields.file_name),
            Some(fields.folder_label),
        ],
        queries,
        haystack,
        lowercase_haystack,
    )
}

#[cfg(test)]
fn query_matches_fields<'a>(
    fields: impl IntoIterator<Item = Option<&'a str>>,
    queries: &[String],
    haystack: &mut String,
) -> bool {
    query_matches_fields_with_buffers(fields, queries, haystack, &mut String::new())
}

fn query_matches_fields_with_buffers<'a>(
    fields: impl IntoIterator<Item = Option<&'a str>>,
    queries: &[String],
    haystack: &mut String,
    lowercase_haystack: &mut String,
) -> bool {
    haystack.clear();
    let mut first = true;
    for value in fields
        .into_iter()
        .flatten()
        .filter(|value| !value.is_empty())
    {
        if !first {
            haystack.push('\n');
        }
        first = false;
        haystack.push_str(value);
    }
    if haystack.is_ascii() {
        lowercase_haystack.clear();
        lowercase_haystack.push_str(haystack);
        lowercase_haystack.make_ascii_lowercase();
    } else if haystack.chars().any(|character| {
        let mut lowercase = character.to_lowercase();
        lowercase.next() != Some(character) || lowercase.next().is_some()
    }) {
        // str lowercase preserves context-sensitive Unicode mappings such as final sigma.
        *lowercase_haystack = haystack.to_lowercase();
    } else {
        lowercase_haystack.clear();
        lowercase_haystack.push_str(haystack);
    }
    queries
        .iter()
        .all(|query| lowercase_haystack.contains(query))
}

fn fallback_group_key(kind: LibraryTrackGroupKind) -> &'static str {
    match kind {
        LibraryTrackGroupKind::Artists => "__unknown_artist",
        LibraryTrackGroupKind::Albums => "__unknown_album",
    }
}

fn split_artist_groups(artist: Option<&str>, fallback_key: &str) -> Vec<(String, Option<String>)> {
    let groups = split_artist_names(artist)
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
    tracks: &[&LibraryTrackSummaryRecord],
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
    summaries
        .sort_by_cached_key(|group| group.label.as_deref().unwrap_or(&group.key).to_lowercase());
    summaries
}

fn track_is_in_group(
    track: &LibraryTrackSummaryRecord,
    kind: LibraryTrackGroupKind,
    group_key: &str,
) -> bool {
    match kind {
        LibraryTrackGroupKind::Artists => {
            let mut artists = split_artist_names(track.artist.as_deref());
            match artists.next() {
                Some(first) => first == group_key || artists.any(|artist| artist == group_key),
                None => group_key == fallback_group_key(kind),
            }
        }
        LibraryTrackGroupKind::Albums => {
            let album = track
                .album
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty());
            album.map_or_else(
                || group_key == fallback_group_key(kind),
                |album| album == group_key,
            )
        }
    }
}

fn sort_tracks_for_view(
    tracks: &mut [&LibraryTrackSummaryRecord],
    field: LibraryTrackViewSortField,
    order: LibraryTrackViewSortOrder,
) {
    if field == LibraryTrackViewSortField::Default || order == LibraryTrackViewSortOrder::Default {
        return;
    }
    if matches!(
        field,
        LibraryTrackViewSortField::Title
            | LibraryTrackViewSortField::Artist
            | LibraryTrackViewSortField::Album
            | LibraryTrackViewSortField::Filename
    ) {
        // Cached-key sort is stable in both directions. Equal normalized keys
        // retain the exact SQLite default order, including its media-id tie break.
        let key = |track: &&LibraryTrackSummaryRecord| {
            match field {
                LibraryTrackViewSortField::Title => {
                    track.title.as_deref().unwrap_or(&track.file_name)
                }
                LibraryTrackViewSortField::Artist => track.artist.as_deref().unwrap_or(""),
                LibraryTrackViewSortField::Album => track.album.as_deref().unwrap_or(""),
                LibraryTrackViewSortField::Filename => &track.file_name,
                _ => unreachable!(),
            }
            .trim()
            .to_lowercase()
        };
        if order == LibraryTrackViewSortOrder::Desc {
            tracks.sort_by_cached_key(|track| std::cmp::Reverse(key(track)));
        } else {
            tracks.sort_by_cached_key(key);
        }
        return;
    }
    tracks.sort_by(|left, right| {
        let result = match field {
            LibraryTrackViewSortField::Default
            | LibraryTrackViewSortField::Title
            | LibraryTrackViewSortField::Artist
            | LibraryTrackViewSortField::Album
            | LibraryTrackViewSortField::Filename => std::cmp::Ordering::Equal,
            LibraryTrackViewSortField::TrackNumber => left
                .track_number
                .unwrap_or(0)
                .cmp(&right.track_number.unwrap_or(0)),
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

fn filter_and_sort_library_tracks<'a>(
    tracks: &'a [LibraryTrackSummaryRecord],
    query_terms: &[String],
    folder_path: Option<&str>,
    sort_field: LibraryTrackViewSortField,
    sort_order: LibraryTrackViewSortOrder,
) -> (
    Vec<&'a LibraryTrackSummaryRecord>,
    Vec<LibraryFolderSummaryRecord>,
) {
    let queries = query_terms
        .iter()
        .map(|value| normalize_query(value))
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>();
    let mut selected = Vec::new();
    if queries.is_empty() {
        selected.extend(tracks.iter());
    } else {
        let mut haystack = String::new();
        let mut lowercase_haystack = String::new();
        for track in tracks {
            if track_matches_queries(track, &queries, &mut haystack, &mut lowercase_haystack) {
                selected.push(track);
            }
        }
    }
    let mut tracks = selected;
    let folders = folders_for_tracks(tracks.iter().copied());
    if let Some(path) = folder_path.filter(|path| !path.trim().is_empty()) {
        let parent = normalized_folder_path(path);
        let prefix = format!("{parent}/");
        tracks.retain(|track| {
            let child = normalized_folder_path(&track.folder_path);
            child == parent || child.starts_with(&prefix)
        });
    }
    sort_tracks_for_view(&mut tracks, sort_field, sort_order);
    (tracks, folders)
}

#[cfg(test)]
mod query_matching_tests {
    use super::*;

    fn track(key: i64, source_path: &str, title: &str, size: u64) -> LibraryTrackSummaryRecord {
        TrackFacts {
            track_key: key,
            media_id: source_path.to_owned(),
            source_path: source_path.to_owned(),
            title: Some(title.into()),
            artist: Some("One / Two".into()),
            album: None,
            modified_at: None,
            created_at: None,
            track_number: None,
            disc_number: None,
            codec: None,
            duration_secs: None,
            sample_rate: None,
            bitrate_bps: None,
            bits_per_sample: None,
            has_cover_art: key == 2,
            external_artwork_url: None,
            size_bytes: Some(size),
            added_at_epoch_secs: 0,
            updated_at_epoch_secs: 0,
        }
        .into_summary()
    }

    #[test]
    fn cached_text_keys_match_stable_unicode_reference_in_both_directions() {
        let mut tracks = vec![
            track(1, "/a/ Z.flac", " Ä ", 1),
            track(2, "/b/ z.flac ", "ä", 1),
            track(3, "/c/a.flac", "", 1),
            track(4, "/d/b.flac", "ΟΣ", 1),
            track(5, "/e/c.flac", "ος", 1),
            track(6, "/f/å.flac", "unused", 1),
        ];
        tracks[0].artist = Some(" Artist ".into());
        tracks[1].artist = Some("artist".into());
        tracks[2].artist = None;
        tracks[3].artist = Some("ΟΣ".into());
        tracks[4].artist = Some("ος".into());
        tracks[5].title = None;
        for track in &mut tracks {
            track.album = track.artist.clone();
        }
        for field in [
            LibraryTrackViewSortField::Title,
            LibraryTrackViewSortField::Artist,
            LibraryTrackViewSortField::Album,
            LibraryTrackViewSortField::Filename,
        ] {
            for order in [
                LibraryTrackViewSortOrder::Asc,
                LibraryTrackViewSortOrder::Desc,
            ] {
                let value = |track: &LibraryTrackSummaryRecord| {
                    match field {
                        LibraryTrackViewSortField::Title => {
                            track.title.as_deref().unwrap_or(&track.file_name)
                        }
                        LibraryTrackViewSortField::Artist => track.artist.as_deref().unwrap_or(""),
                        LibraryTrackViewSortField::Album => track.album.as_deref().unwrap_or(""),
                        LibraryTrackViewSortField::Filename => &track.file_name,
                        _ => unreachable!(),
                    }
                    .trim()
                    .to_lowercase()
                };
                let mut expected = tracks.iter().collect::<Vec<_>>();
                expected.sort_by(|left, right| {
                    let compared = value(left).cmp(&value(right));
                    if order == LibraryTrackViewSortOrder::Desc {
                        compared.reverse()
                    } else {
                        compared
                    }
                });
                let mut actual = tracks.iter().collect::<Vec<_>>();
                sort_tracks_for_view(&mut actual, field, order);
                assert_eq!(
                    actual
                        .iter()
                        .map(|track| track.track_key)
                        .collect::<Vec<_>>(),
                    expected
                        .iter()
                        .map(|track| track.track_key)
                        .collect::<Vec<_>>(),
                    "{field:?} {order:?}"
                );
                // Normalized ties must retain input (SQL default) order even descending.
                let first = actual
                    .iter()
                    .position(|track| track.track_key == 1)
                    .unwrap();
                let second = actual
                    .iter()
                    .position(|track| track.track_key == 2)
                    .unwrap();
                assert!(first < second, "{field:?} {order:?}");
            }
        }
        for (field, order) in [
            (
                LibraryTrackViewSortField::Default,
                LibraryTrackViewSortOrder::Desc,
            ),
            (
                LibraryTrackViewSortField::Title,
                LibraryTrackViewSortOrder::Default,
            ),
        ] {
            let mut actual = tracks.iter().collect::<Vec<_>>();
            sort_tracks_for_view(&mut actual, field, order);
            assert_eq!(
                actual
                    .iter()
                    .map(|track| track.track_key)
                    .collect::<Vec<_>>(),
                [1, 2, 3, 4, 5, 6]
            );
        }
    }

    #[test]
    fn artist_splitter_owns_separator_and_empty_segment_rules() {
        assert_eq!(
            split_artist_names(Some(" A /、 B，, C; & D ")).collect::<Vec<_>>(),
            ["A", "B", "C", "D"]
        );
        assert!(split_artist_names(None).next().is_none());
        assert!(split_artist_names(Some(" /、，,; & ")).next().is_none());
    }

    #[test]
    fn search_fields_include_optional_metadata_and_local_path_labels() {
        let mut track = track(1, "/music/record.flac", "", 1000);
        track.title = None;
        track.artist = Some("Artist".into());
        track.album = None;

        let fields = track_search_fields(&track);

        assert_eq!(fields.title, None);
        assert_eq!(fields.artist, Some("Artist"));
        assert_eq!(fields.album, None);
        assert_eq!(fields.file_name, "record.flac");
        assert_eq!(fields.folder_label, "music");
    }

    #[test]
    fn snapshot_projection_preserves_unicode_cue_assets_ranges_and_group_artwork() {
        let tracks = vec![
            track(1, "/music/disc.wav::cue::sheet:1", "ΟΣ", 1000),
            track(2, "/music/disc.wav::cue::sheet:2", "ος encore", 1000),
            track(3, "/other/song.flac", "Other", 2000),
        ];
        let stats = super::super::summary::stats_for_tracks(&tracks, "revision-7".into());
        let sort = LibraryTrackViewSort {
            field: LibraryTrackViewSortField::Default,
            order: LibraryTrackViewSortOrder::Default,
        };
        let view = project_view(
            stats.clone(),
            &tracks,
            LibraryTrackViewQuery {
                queries: vec!["ΟΣ".into()],
                folder_path: Some("/music".into()),
                sort,
                range: Some(LibraryTrackViewRange { start: 1, end: 2 }),
                include_media_ids: true,
            },
        );
        assert_eq!(view.revision, "revision-7");
        assert_eq!(
            (view.library_total_count, view.library_total_size_bytes),
            (3, 3000)
        );
        assert_eq!((view.total_count, view.total_size_bytes), (2, 1000));
        assert_eq!(
            view.rows
                .iter()
                .map(|row| row.track_key)
                .collect::<Vec<_>>(),
            [2]
        );
        assert_eq!(view.media_ids.unwrap().len(), 2);
        assert_eq!(view.folders.len(), 1);
        assert_eq!(
            (view.folders[0].label.as_str(), view.folders[0].count),
            ("music", 2)
        );

        let groups = project_groups(
            stats,
            &tracks,
            LibraryTrackGroupsQuery {
                kind: LibraryTrackGroupKind::Artists,
                queries: vec!["ΟΣ".into()],
                folder_path: None,
                sort,
                selected_group_key: Some("Two".into()),
            },
        );
        assert_eq!(groups.selected_group_key.as_deref(), Some("Two"));
        assert_eq!(groups.rows.len(), 2);
        assert_eq!(groups.total_size_bytes, 1000);
        assert_eq!(groups.groups.len(), 2);
        assert!(
            groups
                .groups
                .iter()
                .all(|group| group.count == 2 && group.artwork_track_key == Some(2))
        );
    }

    #[test]
    fn uncased_unicode_search_reuses_the_lowercase_buffer() {
        let fields = [Some("中文歌名")];
        let queries = ["中文".to_owned()];
        let mut haystack = String::new();
        let mut lowercase = String::with_capacity(32);
        let allocation = lowercase.as_ptr();

        assert!(query_matches_fields_with_buffers(
            fields,
            &queries,
            &mut haystack,
            &mut lowercase,
        ));
        assert_eq!(lowercase, "中文歌名");
        assert_eq!(lowercase.as_ptr(), allocation);

        assert!(query_matches_fields_with_buffers(
            [Some("ΟΣ")],
            &["ος".to_owned()],
            &mut haystack,
            &mut lowercase,
        ));
        assert_eq!(lowercase, "ος");

        assert!(query_matches_fields_with_buffers(
            [Some("ǅ")],
            &["ǆ".to_owned()],
            &mut haystack,
            &mut lowercase,
        ));
        assert_eq!(lowercase, "ǆ");
    }

    #[test]
    fn search_preserves_unicode_lowercase_and_cross_field_matches() {
        let mut haystack = String::new();
        assert!(query_matches_fields(
            [Some("STRAẞE"), Some("BAR")],
            &["straße".into()],
            &mut haystack,
        ));
        assert!(query_matches_fields(
            [Some("foo"), Some("bar")],
            &["foo
bar"
            .into()],
            &mut haystack,
        ));
        assert!(query_matches_fields(
            [Some("ΟΣ")],
            &["ος".into()],
            &mut haystack
        ));
        assert!(!query_matches_fields(
            [Some("foo"), Some("bar")],
            &["FOO".into(), "missing".into()],
            &mut haystack,
        ));
    }
}
