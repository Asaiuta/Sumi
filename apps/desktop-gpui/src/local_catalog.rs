//! Derived library indexes. Built on the service worker, shared with virtual views.
use crate::{
    model::{Library, Track, TrackPresentation as _},
    navigation::Route,
};
use std::collections::{BTreeMap, BTreeSet};
use sumi_application::app_database::LibraryRootSourceKind;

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
pub struct Collections {
    pub search: crate::track_filter::SearchIndex,
    pub media_indices: std::collections::HashMap<String, usize>,
    pub artists: Vec<Collection>,
    pub albums: Vec<Collection>,
    pub folders: crate::folders::Folders,
}

pub fn artist(track: &Track) -> &str {
    track
        .artist
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(crate::tr!("desktop_lyrics.unknown_artist"))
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
        fn collect(library: &Library, key: fn(&Track) -> &str) -> Vec<Collection> {
            let mut groups = BTreeMap::<String, Collection>::new();
            let mut tracks: Vec<_> = library.tracks.iter().collect();
            tracks.sort_by_key(|t| t.track_key);
            for track in tracks {
                let name = key(track);
                let group = groups.entry(name.into()).or_insert_with(|| Collection {
                    name: name.into(),
                    artist: artist(track).into(),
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
                group.albums.insert(album(track).into());
            }
            groups.into_values().collect()
        }
        Self {
            search: crate::track_filter::SearchIndex::build(
                library
                    .tracks
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (i, [t.label(), artist(t), album(t)])),
            )
            .with_values(|i| (&library.tracks[i]).into()),
            media_indices: library
                .tracks
                .iter()
                .enumerate()
                .map(|(i, t)| (t.media_id.clone(), i))
                .collect(),
            artists: collect(library, artist),
            albums: collect(library, album),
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
pub struct TrackFilter {
    pub query: String,
    pub route: Route,
    pub folder_path: Option<String>,
}
impl TrackFilter {
    #[cfg(test)]
    pub fn indices(&self, library: &Library) -> Vec<usize> {
        self.indexed(library, &Collections::build(library).search)
    }
    #[cfg(test)]
    pub fn indexed(
        &self,
        library: &Library,
        index: &crate::track_filter::SearchIndex,
    ) -> Vec<usize> {
        let query = self.query.trim().to_lowercase();
        self.restrict(library, index.matching(&query))
    }
    pub fn restrict(&self, library: &Library, matching: Vec<usize>) -> Vec<usize> {
        let roots: Vec<_> = library
            .roots
            .iter()
            .filter(|root| root.source_kind == LibraryRootSourceKind::Local)
            .map(|root| crate::folders::normalize(&root.source_path))
            .collect();
        let folder_keys: BTreeSet<_> = library
            .folders
            .iter()
            .filter(|folder| {
                self.folder_path.as_ref().is_some_and(|path| {
                    let folder = crate::folders::normalize(&folder.path);
                    let root = crate::folders::scan_root(path, &roots);
                    let in_scope = if root == "/" && path != "/" {
                        crate::folders::contains(
                            path.trim_start_matches('/'),
                            folder.trim_start_matches('/'),
                        )
                    } else {
                        crate::folders::contains(path, &folder)
                    };
                    in_scope && root == crate::folders::scan_root(&folder, &roots)
                })
            })
            .map(|folder| folder.key.as_str())
            .collect();
        let mut rows: Vec<_> = matching
            .into_iter()
            .filter(|&index| {
                let track = &library.tracks[index];
                match &self.route {
                    Route::Artist(name) | Route::ArtistAlbums(name) => artist(track) == name,
                    Route::Album(name) => album(track) == name,
                    Route::Folders => folder_keys.contains(track.folder_key.as_str()),
                    _ => true,
                }
            })
            .collect();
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
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collection_identity_and_filter_survive_title_order_and_missing_tags() {
        let mut third = crate::model::test_support::track(3, "c", "c.wav");
        third.artist = Some(" A ".into());
        third.album = Some("Night".into());
        third.duration_secs = Some(30.);
        let mut first = crate::model::test_support::track(1, "a", "a.wav");
        first.artist = Some("A".into());
        first.album = Some("Night".into());
        first.duration_secs = Some(40.);
        let second = crate::model::test_support::track(2, "b", "b.wav");
        let library =
            crate::model::test_support::library(vec![third, first, second], vec![], vec![]);
        let groups = Collections::build(&library);
        let detail = groups.detail(&Route::Artist("A".into())).expect("artist");
        assert_eq!(
            (detail.count, detail.duration, detail.cover_id.as_str()),
            (2, 70., "a")
        );
        assert_eq!(detail.albums.len(), 1);
        assert_eq!(
            TrackFilter {
                route: Route::Artist("A".into()),
                query: String::new(),
                ..Default::default()
            }
            .indices(&library),
            vec![1, 0]
        );
        assert_eq!(
            TrackFilter {
                route: Route::Album("Night".into()),
                query: " C.WAV ".into(),
                ..Default::default()
            }
            .indices(&library),
            vec![0]
        );
        assert_eq!(
            TrackFilter {
                route: Route::Artist("未知艺术家".into()),
                query: String::new(),
                ..Default::default()
            }
            .indices(&library),
            vec![2]
        );
    }
}
