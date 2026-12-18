//! Derived library indexes. Built on the service worker, shared with virtual views.
use crate::navigation::Route;
use std::collections::{BTreeMap, BTreeSet};
use sumi_application::{
    app_database::LibraryRootSourceKind,
    library_catalog::{split_artist_names, track_search_fields},
};

pub type Track = sumi_application::library_catalog::LibraryTrackSummaryRecord;
pub type Library = sumi_application::application::library::LibraryCatalogRecord;

pub trait TrackPresentation {
    fn quality(&self) -> Option<&'static str>;
    fn label(&self) -> &str;
}

impl TrackPresentation for Track {
    fn quality(&self) -> Option<&'static str> {
        let extension = self
            .file_name
            .rsplit_once('.')
            .map(|(_, ext)| ext)
            .unwrap_or_default();
        let is = |extensions: &[&str]| {
            extensions
                .iter()
                .any(|ext| extension.eq_ignore_ascii_case(ext))
        };
        if is(&["dsd", "dsf", "dff"])
            || (self.sample_rate.is_some_and(|r| r >= 96000)
                && self.bits_per_sample.is_some_and(|b| b >= 24))
        {
            return Some("Hi-Res");
        }
        if is(&[
            "flac", "wav", "wave", "aiff", "aif", "aifc", "alac", "ape", "wv", "tak", "tta",
        ]) {
            return Some("SQ");
        }
        self.bitrate_bps.map(|bps| {
            if bps >= 320000. {
                "HQ"
            } else if bps >= 160000. {
                "MQ"
            } else {
                "LQ"
            }
        })
    }

    fn label(&self) -> &str {
        self.title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.file_name)
    }
}

pub fn empty_library() -> Library {
    sumi_application::application::library::LibraryCatalogRecord {
        stats: sumi_application::library_catalog::LibrarySummaryStatsRecord {
            total_count: 0,
            total_size_bytes: 0,
            revision: String::new(),
        },
        tracks: Vec::new().into(),
        folders: Vec::new().into(),
        roots: Vec::new().into(),
    }
}

#[cfg(test)]
pub(crate) mod test_support;

#[derive(Clone, Debug)]
pub struct Collection {
    pub name: String,
    pub artist: String,
    pub cover_id: String,
    pub count: usize,
    pub duration: f64,
    pub albums: BTreeSet<String>,
}

#[derive(Default)]
pub struct MediaIndex(std::collections::HashMap<Box<str>, usize>);

impl MediaIndex {
    pub fn get(&self, id: &str) -> Option<&usize> {
        self.0.get(id)
    }

    pub fn contains_key(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }
}

#[derive(Default)]
pub struct Collections {
    pub search: crate::track_filter::SearchIndex,
    pub media_indices: MediaIndex,
    pub artists: Vec<Collection>,
    pub albums: Vec<Collection>,
    pub folders: crate::folders::Folders,
}

pub fn artist_credit(track: &Track) -> &str {
    track
        .artist
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(crate::tr!("desktop_lyrics.unknown_artist"))
}

fn artist_groups(track: &Track) -> Vec<String> {
    let names: Vec<_> = split_artist_names(track.artist.as_deref())
        .map(str::to_owned)
        .collect();
    if names.is_empty() {
        vec![artist_credit(track).to_owned()]
    } else {
        names
    }
}

fn belongs_to_artist(track: &Track, name: &str) -> bool {
    let mut names = split_artist_names(track.artist.as_deref());
    match names.next() {
        Some(first) => first == name || names.any(|artist| artist == name),
        None => artist_credit(track) == name,
    }
}

pub fn album(track: &Track) -> &str {
    track
        .album
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(crate::tr!("library.unknown_album"))
}

impl Collections {
    pub fn build(library: &Library) -> Self {
        fn collect(
            tracks: &[&Track],
            track_albums: bool,
            groups_for_track: impl Fn(&Track) -> Vec<(String, String)>,
        ) -> Vec<Collection> {
            let mut groups = BTreeMap::<String, Collection>::new();
            for &track in tracks {
                for (name, artist) in groups_for_track(track) {
                    let group = groups.entry(name.clone()).or_insert_with(|| Collection {
                        name,
                        artist,
                        cover_id: track.media_id.clone(),
                        count: 0,
                        duration: 0.,
                        albums: BTreeSet::new(),
                    });
                    group.count += 1;
                    group.duration += track
                        .duration_secs
                        .filter(|n| n.is_finite() && *n > 0.)
                        .unwrap_or(0.);
                    if track_albums {
                        group.albums.insert(album(track).into());
                    }
                }
            }
            groups.into_values().collect()
        }
        let mut tracks_by_key: Vec<_> = library.tracks.iter().collect();
        tracks_by_key.sort_by_key(|track| track.track_key);
        let mut media_indices = std::collections::HashMap::with_capacity(library.tracks.len());
        for (i, t) in library.tracks.iter().enumerate() {
            media_indices.insert(t.media_id.clone().into_boxed_str(), i);
        }
        Self {
            search: crate::track_filter::SearchIndex::build(library.tracks.iter().enumerate().map(
                |(i, track)| {
                    let fields = track_search_fields(track);
                    (
                        i,
                        [
                            track.label(),
                            artist_credit(track),
                            album(track),
                            fields.file_name,
                            fields.folder_label,
                        ],
                    )
                },
            ))
            .with_values(|i| (&library.tracks[i]).into()),
            media_indices: MediaIndex(media_indices),
            artists: collect(&tracks_by_key, true, |track| {
                artist_groups(track)
                    .into_iter()
                    .map(|name| (name.clone(), name))
                    .collect()
            }),
            albums: collect(&tracks_by_key, false, |track| {
                vec![(album(track).to_owned(), artist_credit(track).to_owned())]
            }),
            folders: crate::folders::Folders::build(library),
        }
    }
    pub fn detail(&self, route: &Route) -> Option<&Collection> {
        let (items, name) = match route {
            Route::Artist(name) | Route::ArtistAlbums(name) => (&self.artists, name),
            Route::Album(name) => (&self.albums, name),
            _ => return None,
        };
        items.iter().find(|item| &item.name == name)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackScope {
    pub route: Route,
    pub folder_path: Option<String>,
}
impl TrackScope {
    #[cfg(test)]
    pub fn indices(&self, library: &Library) -> Vec<usize> {
        self.indices_cancellable(library, &std::sync::atomic::AtomicBool::new(false))
            .unwrap_or_default()
    }

    pub fn indices_cancellable(
        &self,
        library: &Library,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Option<Vec<usize>> {
        self.restrict_cancellable(library, 0..library.tracks.len(), cancelled)
    }

    #[cfg(test)]
    pub fn search_indices(&self, library: &Library, query: &str) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        self.restrict_cancellable(
            library,
            Collections::build(library).search.matching(&query),
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap_or_default()
    }
    fn restrict_cancellable(
        &self,
        library: &Library,
        matching: impl IntoIterator<Item = usize>,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Option<Vec<usize>> {
        let mut roots = Vec::new();
        for root in library.roots.iter() {
            if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                return None;
            }
            if root.source_kind == LibraryRootSourceKind::Local {
                roots.push(crate::folders::normalize(&root.source_path));
            }
        }
        let mut folder_keys = BTreeSet::new();
        for folder in library.folders.iter() {
            if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                return None;
            }
            let Some(path) = self.folder_path.as_ref() else {
                continue;
            };
            let folder_path = crate::folders::normalize(&folder.path);
            let root = crate::folders::scan_root(path, &roots);
            let in_scope = if root == "/" && path != "/" {
                crate::folders::contains(
                    path.trim_start_matches('/'),
                    folder_path.trim_start_matches('/'),
                )
            } else {
                crate::folders::contains(path, &folder_path)
            };
            if in_scope && root == crate::folders::scan_root(&folder_path, &roots) {
                folder_keys.insert(folder.key.as_str());
            }
        }
        let matching = matching.into_iter();
        let mut rows = Vec::with_capacity(matching.size_hint().0);
        for index in matching {
            if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                return None;
            }
            let Some(track) = library.tracks.get(index) else {
                continue;
            };
            let matches = match &self.route {
                Route::Artist(name) | Route::ArtistAlbums(name) => belongs_to_artist(track, name),
                Route::Album(name) => album(track) == name,
                Route::Folders => folder_keys.contains(track.folder_key.as_str()),
                _ => true,
            };
            if matches {
                rows.push(index);
            }
        }
        if matches!(self.route, Route::Album(_)) {
            rows.sort_by_key(|&i| {
                let t = &library.tracks[i];
                (
                    t.disc_number.unwrap_or(1).max(1),
                    t.track_number.unwrap_or(u32::MAX),
                    t.track_key,
                )
            });
        } else {
            rows.sort_by_key(|&i| library.tracks[i].track_key);
        }
        (!cancelled.load(std::sync::atomic::Ordering::Acquire)).then_some(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collection_identity_and_filter_survive_title_order_and_missing_tags() {
        let mut third = crate::local_catalog::test_support::track(3, "c", "c.wav");
        third.artist = Some(" A ".into());
        third.album = Some("Night".into());
        third.duration_secs = Some(30.);
        let mut first = crate::local_catalog::test_support::track(1, "a", "a.wav");
        first.artist = Some("A".into());
        first.album = Some("Night".into());
        first.duration_secs = Some(40.);
        let second = crate::local_catalog::test_support::track(2, "b", "b.wav");
        let library =
            crate::local_catalog::test_support::library(vec![third, first, second], vec![], vec![]);
        let groups = Collections::build(&library);
        let detail = groups.detail(&Route::Artist("A".into())).expect("artist");
        assert_eq!(
            (detail.count, detail.duration, detail.cover_id.as_str()),
            (2, 70., "a")
        );
        assert_eq!(detail.albums.len(), 1);
        assert_eq!(
            TrackScope {
                route: Route::Artist("A".into()),
                ..Default::default()
            }
            .indices(&library),
            vec![1, 0]
        );
        assert_eq!(
            TrackScope {
                route: Route::Album("Night".into()),
                ..Default::default()
            }
            .search_indices(&library, " C.WAV "),
            vec![0]
        );
        assert_eq!(
            TrackScope {
                route: Route::Artist("未知艺术家".into()),
                ..Default::default()
            }
            .indices(&library),
            vec![2]
        );
    }

    #[test]
    fn local_search_and_artist_routes_use_catalog_semantics() {
        let mut credited = crate::local_catalog::test_support::track(1, "one", "night.flac");
        credited.title = Some("A quiet song".into());
        credited.artist = Some("A /、 B, C".into());
        credited.folder_label = "Live Sets".into();
        let mut unknown = crate::local_catalog::test_support::track(2, "two", "unknown.wav");
        unknown.artist = None;
        let unknown_name = artist_credit(&unknown).to_owned();
        let library =
            crate::local_catalog::test_support::library(vec![credited, unknown], vec![], vec![]);
        let collections = Collections::build(&library);

        assert_eq!(collections.search.matching("night.flac"), vec![0]);
        assert_eq!(collections.search.matching("live sets"), vec![0]);
        for name in ["A", "B", "C"] {
            assert_eq!(
                collections
                    .detail(&Route::Artist(name.into()))
                    .expect("artist group")
                    .count,
                1
            );
            assert_eq!(
                TrackScope {
                    route: Route::Artist(name.into()),
                    ..Default::default()
                }
                .indices(&library),
                vec![0]
            );
        }

        assert!(
            collections
                .detail(&Route::Artist(unknown_name.clone()))
                .is_some()
        );
        assert_eq!(
            TrackScope {
                route: Route::Artist(unknown_name),
                ..Default::default()
            }
            .indices(&library),
            vec![1]
        );
    }
}
