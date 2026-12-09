use anyhow::{Context, Result};
use std::sync::Arc;
use sumi_application::{
    TrackId,
    application::{
        AppServices,
        catalog::{
            CatalogCollection, CatalogEntry, CatalogTrack, CollectionContinuation,
            CollectionKind as CatalogCollectionKind, CollectionQuery, CollectionSection, Provider,
        },
        jobs::Cancellation,
        ncm::collection,
    },
};

pub use collection::{CollectionKind, DetailRoute};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CollectionRoute {
    Ncm(DetailRoute),
    Catalog {
        collection: CatalogCollection,
        albums: bool,
    },
}

impl CollectionRoute {
    pub fn from_catalog(collection: CatalogCollection, albums: bool) -> Self {
        if collection.id.provider() == Provider::Ncm {
            let id = collection
                .id
                .native_id()
                .parse::<u64>()
                .expect("validated NCM collection identity");
            let kind = match collection.id.kind() {
                CatalogCollectionKind::Album => CollectionKind::Album,
                CatalogCollectionKind::Artist => CollectionKind::Artist,
                CatalogCollectionKind::Playlist => CollectionKind::Playlist,
            };
            return Self::Ncm(DetailRoute { kind, id, albums });
        }
        Self::Catalog { collection, albums }
    }

    pub fn identity(&self) -> Option<sumi_application::application::catalog::CollectionId> {
        use sumi_application::application::catalog::CollectionId;
        match self {
            Self::Ncm(route) => {
                let kind = match route.kind {
                    CollectionKind::Album => CatalogCollectionKind::Album,
                    CollectionKind::Artist => CatalogCollectionKind::Artist,
                    CollectionKind::Playlist => CatalogCollectionKind::Playlist,
                };
                CollectionId::new(Provider::Ncm, kind, route.id.to_string()).ok()
            }
            Self::Catalog { collection, .. } => Some(collection.id.clone()),
        }
    }

    pub fn kind(&self) -> CollectionKind {
        match self {
            Self::Ncm(route) => route.kind,
            Self::Catalog { collection, .. } => match collection.id.kind() {
                CatalogCollectionKind::Album => CollectionKind::Album,
                CatalogCollectionKind::Artist => CollectionKind::Artist,
                CatalogCollectionKind::Playlist => CollectionKind::Playlist,
            },
        }
    }

    pub fn albums(&self) -> bool {
        match self {
            Self::Ncm(route) => route.albums,
            Self::Catalog { albums, .. } => *albums,
        }
    }

    pub fn section(&self) -> CollectionSection {
        if self.albums() {
            CollectionSection::Albums
        } else {
            CollectionSection::Tracks
        }
    }

    pub fn is_catalog(&self) -> bool {
        matches!(self, Self::Catalog { .. })
    }

    pub fn same_collection(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Ncm(left), Self::Ncm(right)) => left.same_collection(*right),
            (
                Self::Catalog {
                    collection: left, ..
                },
                Self::Catalog {
                    collection: right, ..
                },
            ) => left.id == right.id,
            _ => false,
        }
    }

    pub fn set_albums(&mut self, selected: bool) {
        match self {
            Self::Ncm(route) => route.albums = selected,
            Self::Catalog { albums, .. } => *albums = selected,
        }
    }

    pub fn ncm_route(&self) -> Option<DetailRoute> {
        match self {
            Self::Ncm(route) => Some(*route),
            Self::Catalog { .. } => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Detail {
    pub collection: CatalogCollection,
    pub description: String,
    pub tracks: Vec<CatalogTrack>,
    pub ncm: Option<NcmDetailState>,
    pub albums: Vec<CatalogCollection>,
    pub(super) track_pages: Pager,
    pub(super) album_pages: Pager,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NcmAccountIdentity {
    pub user_id: u64,
    pub revision: u64,
}

#[derive(Clone, Debug)]
pub struct NcmDetailState {
    pub discs: std::collections::HashMap<TrackId, u32>,
    pub creator_id: Option<u64>,
    pub favorite: bool,
    pub account: Option<NcmAccountIdentity>,
    pub subscribed: Option<bool>,
}

impl Detail {
    fn pager(&self, section: CollectionSection) -> &Pager {
        match section {
            CollectionSection::Tracks => &self.track_pages,
            CollectionSection::Albums => &self.album_pages,
        }
    }

    pub fn section_loaded(&self, section: CollectionSection) -> bool {
        !matches!(self.pager(section), Pager::Unloaded)
    }

    pub fn has_more(&self, section: CollectionSection) -> bool {
        matches!(self.pager(section), Pager::Next(_))
    }

    pub fn next_request(&self, section: CollectionSection) -> Option<PageRequest> {
        match self.pager(section) {
            Pager::Next(request) => Some(request.clone()),
            Pager::Unloaded | Pager::Complete => None,
        }
    }

    /// Accept only after the view's request generation passes its publication guard.
    /// The returned index bounds the new track rows that need search indexing.
    pub fn accept_page(&mut self, page: Page) -> usize {
        let first_new = self.tracks.len();
        match page.items {
            PageItems::Tracks(items) => {
                let mut have = self
                    .tracks
                    .iter()
                    .map(|entry| entry.id)
                    .collect::<std::collections::HashSet<_>>();
                self.tracks
                    .extend(items.into_iter().filter(|entry| have.insert(entry.id)));
                self.track_pages = page.next;
            }
            PageItems::Albums(items) => {
                let mut have = self
                    .albums
                    .iter()
                    .map(|album| album.id.clone())
                    .collect::<std::collections::HashSet<_>>();
                self.albums.extend(
                    items
                        .into_iter()
                        .filter(|album| have.insert(album.id.clone())),
                );
                self.collection.album_count = page
                    .total_count
                    .or_else(|| {
                        matches!(page.next, Pager::Complete).then_some(self.albums.len() as u64)
                    })
                    .or(self.collection.album_count);
                self.album_pages = page.next;
            }
        }
        first_new
    }
}

/// A loaded section is either complete or carries its one valid next request.
#[derive(Clone, Debug)]
pub(super) enum Pager {
    Unloaded,
    Complete,
    Next(PageRequest),
}

impl Pager {
    fn catalog(query: CollectionQuery, continuation: Option<CollectionContinuation>) -> Self {
        continuation.map_or(Self::Complete, |continuation| {
            Self::Next(PageRequest::Catalog {
                query,
                continuation,
            })
        })
    }
}

const NCM_TRACK_BATCH_SIZE: usize = 200;

#[derive(Clone, Debug)]
pub enum PageRequest {
    NcmIds {
        route: DetailRoute,
        ids: Arc<[TrackId]>,
        consumed: usize,
        offset: usize,
    },
    NcmOffset {
        route: DetailRoute,
        offset: usize,
    },
    Catalog {
        query: CollectionQuery,
        continuation: CollectionContinuation,
    },
}

impl PageRequest {
    pub async fn load(self, app: &AppServices) -> Result<Page> {
        let (route, request) = match &self {
            Self::NcmIds {
                route,
                ids,
                consumed,
                offset,
            } => (
                *route,
                collection::PageRequest::Tracks {
                    offset: *offset,
                    ids: ids
                        .iter()
                        .skip(*consumed)
                        .take(NCM_TRACK_BATCH_SIZE)
                        .copied()
                        .collect(),
                },
            ),
            Self::NcmOffset { route, offset } => (
                *route,
                if route.albums {
                    collection::PageRequest::Albums { offset: *offset }
                } else {
                    collection::PageRequest::Tracks {
                        offset: *offset,
                        ids: Vec::new(),
                    }
                },
            ),
            Self::Catalog {
                query,
                continuation,
            } => {
                let response = app
                    .public_catalog()
                    .collection_page(
                        query.clone(),
                        Some(continuation.clone()),
                        Cancellation::default(),
                    )?
                    .result()
                    .await?;
                return Page::catalog(query.clone(), response);
            }
        };
        let response = app
            .ncm_catalog()
            .collection_page(route, request)?
            .result()
            .await?;
        self.accept_ncm_page(response)
    }

    fn accept_ncm_page(self, response: collection::Page) -> Result<Page> {
        let (route, next) = match self {
            Self::NcmIds {
                route,
                ids,
                consumed,
                ..
            } => {
                // Advance by requested identities even when some provider rows were unavailable.
                let consumed = (consumed + NCM_TRACK_BATCH_SIZE).min(ids.len());
                let next = if consumed < ids.len() {
                    Pager::Next(Self::NcmIds {
                        route,
                        ids,
                        consumed,
                        offset: response.next_offset,
                    })
                } else {
                    Pager::Complete
                };
                (route, next)
            }
            Self::NcmOffset { route, .. } => {
                let next = if response.more {
                    Pager::Next(Self::NcmOffset {
                        route,
                        offset: response.next_offset,
                    })
                } else {
                    Pager::Complete
                };
                (route, next)
            }
            Self::Catalog { .. } => anyhow::bail!("NCM page cannot advance a catalog cursor"),
        };
        let items = match response.items {
            collection::PageItems::Albums(albums) if route.albums => PageItems::Albums(albums),
            collection::PageItems::Tracks(tracks) if !route.albums => PageItems::Tracks(tracks),
            _ => anyhow::bail!("Collection page section differs from its request"),
        };
        Ok(Page {
            items,
            next,
            total_count: None,
        })
    }
}

#[derive(Clone, Debug)]
enum PageItems {
    Tracks(Vec<CatalogTrack>),
    Albums(Vec<CatalogCollection>),
}

#[derive(Clone, Debug)]
pub struct Page {
    items: PageItems,
    next: Pager,
    total_count: Option<u64>,
}

impl Page {
    fn catalog(
        query: CollectionQuery,
        page: sumi_application::application::catalog::CatalogCollectionPage,
    ) -> Result<Self> {
        let items = match query.section() {
            CollectionSection::Tracks => PageItems::Tracks(
                page.entries
                    .into_iter()
                    .map(|entry| match entry {
                        CatalogEntry::Track(track) => Ok(track),
                        CatalogEntry::Collection(_) => {
                            anyhow::bail!("Collection response included a non-track item")
                        }
                    })
                    .collect::<Result<Vec<_>>>()?,
            ),
            CollectionSection::Albums => PageItems::Albums(
                page.entries
                    .into_iter()
                    .map(|entry| match entry {
                        CatalogEntry::Collection(collection) => Ok(collection),
                        CatalogEntry::Track(_) => {
                            anyhow::bail!("Collection response included a non-album item")
                        }
                    })
                    .collect::<Result<Vec<_>>>()?,
            ),
        };
        Ok(Self {
            items,
            next: Pager::catalog(query, page.continuation),
            total_count: page.total_count,
        })
    }
}

pub async fn load(app: &AppServices, route: CollectionRoute, generation: u64) -> Result<Detail> {
    match route {
        CollectionRoute::Ncm(route) => {
            let detail = app.ncm_catalog().collection(route)?.result().await?;
            ncm_detail(detail, route)
        }
        CollectionRoute::Catalog { collection, albums } => {
            let section = if albums {
                CollectionSection::Albums
            } else {
                CollectionSection::Tracks
            };
            let query = CollectionQuery::new(collection.id.clone(), section, 50, generation)?;
            let page = app
                .public_catalog()
                .collection_page(query.clone(), None, Cancellation::default())?
                .result()
                .await?;
            catalog_detail(collection, query, page)
        }
    }
}

pub async fn toggle_subscription(app: &AppServices, route: DetailRoute) -> Result<bool> {
    let user = app
        .accounts()
        .snapshot()?
        .result()
        .await?
        .active_user_id
        .context("No active NCM account")?;
    Ok(app
        .ncm_catalog()
        .toggle_collection_subscription(user as u64, route)?
        .result()
        .await?)
}

fn ncm_detail(detail: collection::Detail, route: DetailRoute) -> Result<Detail> {
    let collection = detail.entry;
    let tracks_route = DetailRoute {
        albums: false,
        ..route
    };
    let track_pages = if route.kind == CollectionKind::Playlist && !detail.missing.is_empty() {
        Pager::Next(PageRequest::NcmIds {
            route: tracks_route,
            ids: detail.missing.into(),
            consumed: 0,
            offset: detail.next_offset,
        })
    } else if detail.more {
        Pager::Next(PageRequest::NcmOffset {
            route: tracks_route,
            offset: detail.next_offset,
        })
    } else {
        Pager::Complete
    };
    let album_pages = if detail.more_albums {
        Pager::Next(PageRequest::NcmOffset {
            route: DetailRoute {
                albums: true,
                ..route
            },
            offset: detail.albums_offset,
        })
    } else {
        Pager::Complete
    };
    let albums = detail.albums;
    Ok(Detail {
        collection,
        description: detail.description,
        tracks: detail.tracks,
        ncm: Some(NcmDetailState {
            discs: detail.discs,
            creator_id: detail.creator_id,
            favorite: detail.favorite,
            account: detail
                .account
                .map(|(user_id, revision)| NcmAccountIdentity { user_id, revision }),
            subscribed: detail.subscribed,
        }),
        albums,
        track_pages,
        album_pages,
    })
}

fn catalog_detail(
    selected: CatalogCollection,
    query: CollectionQuery,
    page: sumi_application::application::catalog::CatalogCollectionPage,
) -> Result<Detail> {
    let mut page = page;
    let collection = match page.collection.take() {
        Some(mut collection) => {
            if collection.artwork_url.is_none() {
                collection.artwork_url = selected.artwork_url;
            }
            if collection.track_count.is_none() {
                collection.track_count = selected.track_count;
            }
            if collection.album_count.is_none() {
                collection.album_count = selected.album_count;
            }
            if collection.related_artists.is_empty() {
                collection.related_artists = selected.related_artists;
            }
            collection
        }
        None => selected,
    };
    let description = page.description.take().unwrap_or_default();
    let page = Page::catalog(query, page)?;
    let mut detail = Detail {
        collection,
        description,
        tracks: Vec::new(),
        ncm: None,
        albums: Vec::new(),
        track_pages: Pager::Unloaded,
        album_pages: Pager::Unloaded,
    };
    detail.accept_page(page);
    Ok(detail)
}

pub fn collection_url(route: &CollectionRoute) -> Option<String> {
    let (provider, kind, id) = match route {
        CollectionRoute::Ncm(route) => {
            let kind = match route.kind {
                CollectionKind::Album => "album",
                CollectionKind::Artist => "artist",
                CollectionKind::Playlist => "playlist",
            };
            return Some(format!("https://music.163.com/#{kind}?id={}", route.id));
        }
        CollectionRoute::Catalog { collection, .. } => (
            collection.id.provider(),
            collection.id.kind(),
            collection.id.native_id(),
        ),
    };
    match (provider, kind) {
        (Provider::Qq, CatalogCollectionKind::Album) => {
            Some(format!("https://y.qq.com/n/ryqq/album/{id}"))
        }
        (Provider::Qq, CatalogCollectionKind::Artist) => {
            Some(format!("https://y.qq.com/n/ryqq/singer/{id}"))
        }
        (Provider::Qq, CatalogCollectionKind::Playlist) => {
            Some(format!("https://y.qq.com/n/ryqq/playlist/{id}"))
        }
        (Provider::Ncm | Provider::Kugou, _) => None,
    }
}

pub fn collection_key(collection: &CatalogCollection) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    collection.id.hash(&mut hasher);
    hasher.finish()
}

pub fn navigation_route(route: CollectionRoute) -> crate::navigation::Route {
    crate::navigation::Route::Collection(route)
}

#[cfg(test)]
mod collection_route_tests {
    use super::*;
    use sumi_application::application::catalog::{CatalogCollectionPage, CollectionId};

    fn collection(provider: Provider, kind: CatalogCollectionKind, id: &str) -> CatalogCollection {
        CatalogCollection {
            id: CollectionId::new(provider, kind, id).unwrap(),
            title: "Collection".into(),
            related_artists: Vec::new(),
            artwork_url: None,
            track_count: None,
            album_count: None,
        }
    }

    #[test]
    fn provider_identity_survives_navigation_and_ncm_keeps_its_adapter() {
        let qq = collection(Provider::Qq, CatalogCollectionKind::Album, "001QqMid");
        let route = CollectionRoute::from_catalog(qq.clone(), false);
        assert!(matches!(
            &route,
            CollectionRoute::Catalog { collection, .. } if collection.id == qq.id
        ));
        assert_eq!(
            navigation_route(route),
            crate::navigation::Route::catalog_collection(qq, false)
        );

        let ncm = collection(Provider::Ncm, CatalogCollectionKind::Album, "42");
        assert!(matches!(
            CollectionRoute::from_catalog(ncm, true),
            CollectionRoute::Ncm(DetailRoute {
                kind: CollectionKind::Album,
                id: 42,
                albums: true
            })
        ));
    }

    #[test]
    fn public_links_are_created_only_for_known_provider_routes() {
        let qq = CollectionRoute::from_catalog(
            collection(Provider::Qq, CatalogCollectionKind::Artist, "001QqMid"),
            false,
        );
        assert_eq!(
            collection_url(&qq).as_deref(),
            Some("https://y.qq.com/n/ryqq/singer/001QqMid")
        );
        let kugou = CollectionRoute::from_catalog(
            collection(
                Provider::Kugou,
                CatalogCollectionKind::Playlist,
                "kg-native-id",
            ),
            false,
        );
        assert_eq!(collection_url(&kugou), None);
    }

    #[test]
    fn detail_keeps_selected_artwork_when_provider_header_omits_it() {
        let selected = CatalogCollection {
            id: CollectionId::new(Provider::Qq, CatalogCollectionKind::Album, "001QqMid").unwrap(),
            title: "Search title".into(),
            related_artists: vec![
                sumi_application::application::catalog::CollectionReference {
                    id: None,
                    name: "Artist from search".into(),
                },
            ],
            artwork_url: Some("https://img.example.test/album.jpg".into()),
            track_count: Some(12),
            album_count: Some(4),
        };
        let detail_header = CatalogCollection {
            id: selected.id.clone(),
            title: "Provider detail title".into(),
            related_artists: Vec::new(),
            artwork_url: None,
            track_count: None,
            album_count: None,
        };
        let query =
            CollectionQuery::new(selected.id.clone(), CollectionSection::Tracks, 50, 1).unwrap();
        let page = CatalogCollectionPage {
            collection: Some(detail_header),
            description: None,
            entries: Vec::new(),
            raw_item_count: 0,
            rejected_count: 0,
            total_count: None,
            continuation: None,
        };

        let detail = catalog_detail(selected, query, page).unwrap();

        assert_eq!(detail.collection.title, "Provider detail title");
        assert_eq!(
            detail.collection.artwork_url.as_deref(),
            Some("https://img.example.test/album.jpg")
        );
        assert_eq!(detail.collection.track_count, Some(12));
        assert_eq!(detail.collection.album_count, Some(4));
        assert_eq!(
            detail.collection.related_artists[0].name,
            "Artist from search"
        );
    }

    #[test]
    fn catalog_artist_details_keep_the_total_album_count() {
        let selected = collection(Provider::Qq, CatalogCollectionKind::Artist, "001Artist");
        let query =
            CollectionQuery::new(selected.id.clone(), CollectionSection::Albums, 50, 1).unwrap();
        let album = collection(Provider::Qq, CatalogCollectionKind::Album, "001Album");
        let page = CatalogCollectionPage {
            collection: None,
            description: None,
            entries: vec![CatalogEntry::Collection(album)],
            raw_item_count: 1,
            rejected_count: 0,
            total_count: Some(1),
            continuation: None,
        };

        let detail = catalog_detail(selected, query, page).unwrap();

        assert!(detail.ncm.is_none());
        assert_eq!(detail.collection.album_count, Some(1));
        assert_eq!(detail.albums.len(), 1);
        assert!(detail.section_loaded(CollectionSection::Albums));
        assert!(!detail.has_more(CollectionSection::Albums));
        assert!(!detail.section_loaded(CollectionSection::Tracks));
        assert!(detail.next_request(CollectionSection::Albums).is_none());
    }
}

#[cfg(test)]
mod pagination_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn playlist_batches_consume_requested_ids_including_unavailable_rows() {
        let route = DetailRoute::new(CollectionKind::Playlist, 7);
        let ids: Vec<_> = (1..=205).map(|id| json!({"id": id})).collect();
        let raw = collection::parse(
            route,
            &json!({"code": 200, "playlist": {
                "id": 7, "name": "Playlist",
                "tracks": [{"id": 1, "name": "First"}], "trackIds": ids
            }}),
        )
        .unwrap();
        let mut detail = ncm_detail(raw, route).unwrap();
        assert!(detail.ncm.is_some());
        let request = detail.next_request(CollectionSection::Tracks).unwrap();
        let page = request
            .accept_ncm_page(collection::Page {
                items: collection::PageItems::Tracks(vec![
                    CatalogTrack::unresolved(TrackId::Ncm(2)),
                    CatalogTrack::unresolved(TrackId::Ncm(2)),
                    CatalogTrack::unresolved(TrackId::Ncm(201)),
                ]),
                next_offset: 201,
                more: false,
            })
            .unwrap();
        assert_eq!(detail.accept_page(page), 1);
        assert_eq!(detail.tracks.len(), 3);
        let request = detail.next_request(CollectionSection::Tracks).unwrap();
        let PageRequest::NcmIds {
            ids,
            consumed,
            offset,
            ..
        } = &request
        else {
            panic!("playlist must keep its pending identity cursor");
        };
        assert_eq!(*offset, 201);
        assert_eq!(
            &ids[*consumed..],
            &[
                TrackId::Ncm(202),
                TrackId::Ncm(203),
                TrackId::Ncm(204),
                TrackId::Ncm(205)
            ]
        );

        let page = request
            .accept_ncm_page(collection::Page {
                items: collection::PageItems::Tracks(Vec::new()),
                next_offset: 205,
                more: false,
            })
            .unwrap();
        detail.accept_page(page);
        assert_eq!(detail.tracks.len(), 3);
        assert!(!detail.has_more(CollectionSection::Tracks));
        assert!(detail.next_request(CollectionSection::Tracks).is_none());
    }

    #[test]
    fn artist_offsets_follow_consumed_provider_rows_after_deduplication() {
        let route = DetailRoute::new(CollectionKind::Artist, 9);
        let raw = collection::parse(
            route,
            &json!({"code": 200, "artist": {"id": 9, "name": "Artist", "musicSize": 8},
                "hotSongs": [{"id": 1, "name": "First"}, {"id": 0, "name": "Invalid"}]}),
        )
        .unwrap();
        let mut detail = ncm_detail(raw, route).unwrap();
        let request = detail.next_request(CollectionSection::Tracks).unwrap();
        assert!(matches!(&request, PageRequest::NcmOffset { offset: 2, .. }));
        let page = request
            .accept_ncm_page(collection::Page {
                items: collection::PageItems::Tracks(vec![
                    CatalogTrack::unresolved(TrackId::Ncm(1)),
                    CatalogTrack::unresolved(TrackId::Ncm(2)),
                ]),
                next_offset: 5,
                more: true,
            })
            .unwrap();
        detail.accept_page(page);
        assert_eq!(detail.tracks.len(), 2);
        let request = detail.next_request(CollectionSection::Tracks).unwrap();
        assert!(matches!(&request, PageRequest::NcmOffset { offset: 5, .. }));
        let page = request
            .accept_ncm_page(collection::Page {
                items: collection::PageItems::Tracks(Vec::new()),
                next_offset: 5,
                more: false,
            })
            .unwrap();
        detail.accept_page(page);
        assert!(detail.section_loaded(CollectionSection::Tracks));
        assert!(!detail.has_more(CollectionSection::Tracks));
    }
}
