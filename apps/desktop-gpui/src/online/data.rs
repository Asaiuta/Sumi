use crate::ncm::{Entry, Kind};
use anyhow::Result;
use sumi_app::{
    TrackId,
    application::{AppServices, ncm::collection},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectionKind {
    Album,
    Artist,
    Playlist,
}
impl CollectionKind {
    pub fn kind(self) -> Kind {
        match self {
            Self::Album => Kind::Album,
            Self::Artist => Kind::Artist,
            Self::Playlist => Kind::Playlist,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DetailRoute {
    pub kind: CollectionKind,
    pub id: u64,
    pub albums: bool,
}
impl DetailRoute {
    pub fn new(kind: CollectionKind, id: u64) -> Self {
        Self {
            kind,
            id,
            albums: false,
        }
    }
    pub fn from_entry(entry: &Entry) -> Option<Self> {
        let kind = match entry.kind {
            Kind::Album => CollectionKind::Album,
            Kind::Artist => CollectionKind::Artist,
            Kind::Playlist => CollectionKind::Playlist,
            Kind::Song => return None,
        };
        Some(Self::new(kind, entry.id.collection()?))
    }
    pub fn same_collection(self, other: Self) -> bool {
        self.kind == other.kind && self.id == other.id
    }
}

pub struct Detail {
    pub discs: std::collections::HashMap<sumi_app::TrackId, u32>,
    pub creator_id: Option<u64>,
    pub favorite: bool,
    pub account: Option<(u64, u64)>,
    pub entry: Entry,
    pub description: String,
    pub tracks: Vec<Entry>,
    pub duration: f64,
    pub albums: Vec<Entry>,
    pub missing: Vec<TrackId>,
    pub next_offset: usize,
    pub more: bool,
    pub albums_offset: usize,
    pub more_albums: bool,
    pub subscribed: Option<bool>,
}

impl From<DetailRoute> for collection::DetailRoute {
    fn from(value: DetailRoute) -> Self {
        Self {
            id: value.id,
            albums: value.albums,
            kind: match value.kind {
                CollectionKind::Album => collection::CollectionKind::Album,
                CollectionKind::Artist => collection::CollectionKind::Artist,
                CollectionKind::Playlist => collection::CollectionKind::Playlist,
            },
        }
    }
}
pub enum PageRequest {
    Tracks { offset: usize, ids: Vec<TrackId> },
    Albums { offset: usize },
}
pub struct Page {
    pub items: Vec<Entry>,
    pub next_offset: usize,
    pub more: bool,
}
pub async fn load(app: &AppServices, route: DetailRoute) -> Result<Detail> {
    let value = app.ncm().collection(route.into())?.result().await?;
    Ok(value.into())
}

impl From<collection::Detail> for Detail {
    fn from(value: collection::Detail) -> Self {
        Self {
            discs: value.discs,
            creator_id: value.creator_id,
            favorite: value.favorite,
            account: value.account,
            entry: value.entry.into(),
            description: value.description,
            tracks: value.tracks.into_iter().map(Into::into).collect(),
            duration: value.duration,
            albums: value.albums.into_iter().map(Into::into).collect(),
            missing: value.missing,
            next_offset: value.next_offset,
            more: value.more,
            albums_offset: value.albums_offset,
            more_albums: value.more_albums,
            subscribed: value.subscribed,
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
        .ok_or_else(|| {
            anyhow::anyhow!(crate::tm!("actions.sign_in_to_your_music_service_first"))
        })?;
    Ok(app
        .ncm()
        .toggle_collection_subscription(user as u64, route.into())?
        .result()
        .await?)
}
pub async fn page(app: &AppServices, route: DetailRoute, request: &PageRequest) -> Result<Page> {
    let request = match request {
        PageRequest::Tracks { offset, ids } => collection::PageRequest::Tracks {
            offset: *offset,
            ids: ids.clone(),
        },
        PageRequest::Albums { offset } => collection::PageRequest::Albums { offset: *offset },
    };
    let value = app
        .ncm()
        .collection_page(route.into(), request)?
        .result()
        .await?;
    Ok(Page {
        items: value.items.into_iter().map(Into::into).collect(),
        next_offset: value.next_offset,
        more: value.more,
    })
}
