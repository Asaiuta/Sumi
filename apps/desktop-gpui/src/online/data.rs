use anyhow::{Context, Result, ensure};
use sumi_app::{
    TrackId,
    application::{
        AppServices,
        catalog::{
            CatalogCollection, CatalogEntry, CollectionContinuation, CollectionId,
            CollectionKind as CatalogCollectionKind, CollectionQuery, CollectionSection, Provider,
        },
        jobs::Cancellation,
        ncm::{browse, collection},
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

    #[cfg(all(windows, feature = "native-probe"))]
    pub fn catalog_collection(&self) -> Option<&CatalogCollection> {
        match self {
            Self::Ncm(_) => None,
            Self::Catalog { collection, .. } => Some(collection),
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
    pub tracks: Vec<browse::Entry>,
    pub discs: std::collections::HashMap<TrackId, u32>,
    pub creator_id: Option<u64>,
    pub favorite: bool,
    pub account: Option<(u64, u64)>,
    pub albums: Vec<CatalogCollection>,
    pub missing: Vec<TrackId>,
    pub next_offset: usize,
    pub more: bool,
    pub albums_offset: usize,
    pub more_albums: bool,
    pub subscribed: Option<bool>,
    pub track_query: Option<CollectionQuery>,
    pub track_continuation: Option<CollectionContinuation>,
    pub albums_query: Option<CollectionQuery>,
    pub albums_continuation: Option<CollectionContinuation>,
}

#[derive(Clone, Debug)]
pub enum PageRequest {
    Ncm(collection::PageRequest),
    Catalog {
        query: CollectionQuery,
        continuation: CollectionContinuation,
    },
}

#[derive(Clone, Debug)]
pub enum PageItems {
    Tracks(Vec<browse::Entry>),
    Albums(Vec<CatalogCollection>),
}

#[derive(Clone, Debug)]
pub struct Page {
    pub items: PageItems,
    pub next_offset: usize,
    pub more: bool,
    pub total_count: Option<u64>,
    pub continuation: Option<CollectionContinuation>,
}

pub async fn load(app: &AppServices, route: CollectionRoute, generation: u64) -> Result<Detail> {
    match route {
        CollectionRoute::Ncm(route) => {
            let detail = app.ncm().collection(route)?.result().await?;
            ncm_detail(detail, route.kind)
        }
        CollectionRoute::Catalog { collection, albums } => {
            let section = if albums {
                CollectionSection::Albums
            } else {
                CollectionSection::Tracks
            };
            let query = CollectionQuery::new(collection.id.clone(), section, 50, generation)?;
            let page = app
                .catalog()
                .collection_page(query.clone(), None, Cancellation::default())?
                .result()
                .await?;
            catalog_detail(collection, query, page, albums)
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
        .ncm()
        .toggle_collection_subscription(user as u64, route)?
        .result()
        .await?)
}

pub async fn page(
    app: &AppServices,
    route: CollectionRoute,
    request: &PageRequest,
) -> Result<Page> {
    match (route, request) {
        (CollectionRoute::Ncm(route), PageRequest::Ncm(request)) => {
            let page = app
                .ncm()
                .collection_page(route, request.clone())?
                .result()
                .await?;
            let items = if route.albums {
                PageItems::Albums(
                    page.items
                        .iter()
                        .map(|entry| ncm_collection(entry, CollectionKind::Album))
                        .collect::<Result<Vec<_>>>()?,
                )
            } else {
                PageItems::Tracks(page.items)
            };
            Ok(Page {
                items,
                next_offset: page.next_offset,
                more: page.more,
                total_count: None,
                continuation: None,
            })
        }
        (
            CollectionRoute::Catalog { collection, albums },
            PageRequest::Catalog {
                query,
                continuation,
            },
        ) => {
            ensure!(
                query.collection() == &collection.id
                    && (query.section() == CollectionSection::Albums) == albums,
                "Collection page request no longer matches the visible route"
            );
            let page = app
                .catalog()
                .collection_page(
                    query.clone(),
                    Some(continuation.clone()),
                    Cancellation::default(),
                )?
                .result()
                .await?;
            let items = match query.section() {
                CollectionSection::Tracks => PageItems::Tracks(
                    page.entries
                        .into_iter()
                        .map(|entry| match entry {
                            CatalogEntry::Track(track) => Ok(catalog_track_entry(&track)),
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
            let next_offset = next_collection_offset(&page.continuation, query.page_size());
            Ok(Page {
                items,
                next_offset,
                more: page.continuation.is_some(),
                total_count: page.total_count,
                continuation: page.continuation,
            })
        }
        _ => anyhow::bail!("Collection page request does not match the visible route"),
    }
}

fn ncm_detail(detail: collection::Detail, kind: CollectionKind) -> Result<Detail> {
    let collection = ncm_collection(&detail.entry, kind)?;
    let albums = detail
        .albums
        .iter()
        .map(|entry| ncm_collection(entry, CollectionKind::Album))
        .collect::<Result<Vec<_>>>()?;
    Ok(Detail {
        collection,
        description: detail.description,
        tracks: detail.tracks,
        discs: detail.discs,
        creator_id: detail.creator_id,
        favorite: detail.favorite,
        account: detail.account,
        albums,
        missing: detail.missing,
        next_offset: detail.next_offset,
        more: detail.more,
        albums_offset: detail.albums_offset,
        more_albums: detail.more_albums,
        subscribed: detail.subscribed,
        track_query: None,
        track_continuation: None,
        albums_query: None,
        albums_continuation: None,
    })
}

fn catalog_detail(
    selected: CatalogCollection,
    query: CollectionQuery,
    page: sumi_app::application::catalog::CatalogCollectionPage,
    albums: bool,
) -> Result<Detail> {
    let total_count = page.total_count;
    let collection = match page.collection {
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
    let items = match query.section() {
        CollectionSection::Tracks => PageItems::Tracks(
            page.entries
                .into_iter()
                .map(|entry| match entry {
                    CatalogEntry::Track(track) => Ok(catalog_track_entry(&track)),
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
    let (tracks, catalog_albums) = match items {
        PageItems::Tracks(tracks) => (tracks, Vec::new()),
        PageItems::Albums(albums) => (Vec::new(), albums),
    };
    let continuation = page.continuation;
    let mut collection = collection;
    if albums {
        collection.album_count = total_count
            .or_else(|| {
                continuation
                    .is_none()
                    .then_some(catalog_albums.len() as u64)
            })
            .or(collection.album_count);
    }
    Ok(Detail {
        collection,
        description: page.description.unwrap_or_default(),
        tracks,
        discs: Default::default(),
        creator_id: None,
        favorite: false,
        account: None,
        albums: catalog_albums,
        missing: Vec::new(),
        next_offset: next_collection_offset(&continuation, query.page_size()),
        more: !albums && continuation.is_some(),
        albums_offset: next_collection_offset(&continuation, query.page_size()),
        more_albums: albums && continuation.is_some(),
        subscribed: None,
        track_query: (query.section() == CollectionSection::Tracks).then_some(query.clone()),
        track_continuation: (!albums).then_some(continuation.clone()).flatten(),
        albums_query: (query.section() == CollectionSection::Albums).then_some(query),
        albums_continuation: albums.then_some(continuation).flatten(),
    })
}

fn ncm_collection(entry: &browse::Entry, kind: CollectionKind) -> Result<CatalogCollection> {
    let id = entry
        .id
        .collection()
        .context("NCM collection response has no collection identity")?;
    let catalog_kind = match kind {
        CollectionKind::Album => CatalogCollectionKind::Album,
        CollectionKind::Artist => CatalogCollectionKind::Artist,
        CollectionKind::Playlist => CatalogCollectionKind::Playlist,
    };
    let id = CollectionId::new(Provider::Ncm, catalog_kind, id.to_string())?;
    let related_artists = if entry.artists.is_empty() {
        (!entry.artist.trim().is_empty())
            .then(|| sumi_app::application::catalog::CollectionReference {
                id: None,
                name: entry.artist.clone(),
            })
            .into_iter()
            .collect()
    } else {
        entry
            .artists
            .iter()
            .map(|(artist_id, name)| {
                Ok(sumi_app::application::catalog::CollectionReference {
                    id: Some(CollectionId::new(
                        Provider::Ncm,
                        CatalogCollectionKind::Artist,
                        artist_id.to_string(),
                    )?),
                    name: name.clone(),
                })
            })
            .collect::<Result<Vec<_>>>()?
    };
    Ok(CatalogCollection {
        id,
        title: entry.name.clone(),
        related_artists,
        artwork_url: entry.cover.clone(),
        track_count: entry.track_count,
        album_count: None,
    })
}

pub fn catalog_track_entry(track: &sumi_app::application::catalog::CatalogTrack) -> browse::Entry {
    let mut entry = browse::Entry::unresolved(track.id);
    entry.name.clone_from(&track.title);
    entry.artist = track
        .artists
        .iter()
        .map(|artist| artist.name.as_str())
        .collect::<Vec<_>>()
        .join(" / ");
    entry.artists = track
        .artists
        .iter()
        .filter_map(|artist| ncm_collection_id(artist, CatalogCollectionKind::Artist))
        .collect();
    entry.album = track
        .album
        .as_ref()
        .map_or_else(String::new, |album| album.name.clone());
    entry.album_id = track
        .album
        .as_ref()
        .and_then(|album| ncm_collection_id(album, CatalogCollectionKind::Album).map(|(id, _)| id));
    entry.cover.clone_from(&track.artwork_url);
    entry.duration = track.duration_secs.unwrap_or_default();
    entry.quality.clone_from(&track.quality_label);
    entry.provider_metadata.clone_from(&track.provider_metadata);
    entry
}

fn ncm_collection_id(
    reference: &sumi_app::application::catalog::CollectionReference,
    kind: CatalogCollectionKind,
) -> Option<(u64, String)> {
    let id = reference.id.as_ref()?;
    if id.provider() == Provider::Ncm && id.kind() == kind {
        id.native_id()
            .parse()
            .ok()
            .map(|id| (id, reference.name.clone()))
    } else {
        None
    }
}

fn continuation_page(continuation: &Option<CollectionContinuation>) -> u32 {
    continuation
        .as_ref()
        .map_or(0, |continuation| continuation.next_page())
}

fn next_collection_offset(
    continuation: &Option<CollectionContinuation>,
    page_size: usize,
) -> usize {
    continuation_page(continuation).saturating_sub(1) as usize * page_size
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
    match route {
        CollectionRoute::Ncm(route) => crate::navigation::Route::Online(route),
        CollectionRoute::Catalog { collection, albums } => {
            crate::navigation::Route::CatalogCollection(collection, albums)
        }
    }
}

#[cfg(test)]
mod collection_route_tests {
    use super::*;
    use sumi_app::application::catalog::CatalogCollectionPage;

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
            crate::navigation::Route::CatalogCollection(qq, false)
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
            related_artists: vec![sumi_app::application::catalog::CollectionReference {
                id: None,
                name: "Artist from search".into(),
            }],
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

        let detail = catalog_detail(selected, query, page, false).unwrap();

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

        let detail = catalog_detail(selected, query, page, true).unwrap();

        assert_eq!(detail.collection.album_count, Some(1));
        assert_eq!(detail.albums.len(), 1);
    }
}
