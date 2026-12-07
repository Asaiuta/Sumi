use super::browse::{self, Kind};
use crate::TrackId;
use crate::application::AppError;
use crate::application::catalog::{
    CatalogCollection, CatalogTrack, CollectionKind as CatalogCollectionKind, Provider,
};
use serde_json::Value;
use std::collections::HashSet;
type Result<T> = std::result::Result<T, AppError>;
#[cfg(test)]
use serde_json::json;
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
    pub fn from_collection(collection: &CatalogCollection) -> Option<Self> {
        if collection.id.provider() != Provider::Ncm {
            return None;
        }
        let kind = match collection.id.kind() {
            CatalogCollectionKind::Album => CollectionKind::Album,
            CatalogCollectionKind::Artist => CollectionKind::Artist,
            CatalogCollectionKind::Playlist => CollectionKind::Playlist,
        };
        Some(Self::new(kind, collection.id.native_id().parse().ok()?))
    }
    pub fn same_collection(self, other: Self) -> bool {
        self.kind == other.kind && self.id == other.id
    }
}

#[derive(Clone, Debug)]
pub struct Detail {
    pub discs: std::collections::HashMap<TrackId, u32>,
    pub creator_id: Option<u64>,
    pub favorite: bool,
    pub account: Option<(u64, u64)>,
    pub entry: CatalogCollection,
    pub description: String,
    pub tracks: Vec<CatalogTrack>,
    pub duration: f64,
    pub albums: Vec<CatalogCollection>,
    pub missing: Vec<TrackId>,
    pub next_offset: usize,
    pub more: bool,
    pub albums_offset: usize,
    pub more_albums: bool,
    pub subscribed: Option<bool>,
}
pub fn tracks(value: &Value) -> Vec<CatalogTrack> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(browse::song)
        .collect()
}
pub fn albums(value: &Value) -> Vec<CatalogCollection> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| browse::collection(value, Kind::Album))
        .collect()
}
pub fn parse(route: DetailRoute, value: &Value) -> Result<Detail> {
    if !(value["code"] == 200) {
        return Err(AppError::Upstream(
            "Provider rejected collection request".into(),
        ));
    }
    let (field, songs) = match route.kind {
        CollectionKind::Album => ("album", &value["songs"]),
        CollectionKind::Artist => ("artist", &value["hotSongs"]),
        CollectionKind::Playlist => ("playlist", &value["playlist"]["tracks"]),
    };
    let raw = &value[field];
    if !(songs.is_array()) {
        return Err(AppError::Upstream(
            "Collection response missing tracks".into(),
        ));
    }
    let entry = browse::collection(raw, route.kind.kind())
        .ok_or_else(|| AppError::Upstream("Collection metadata missing".into()))?;
    if entry.id.native_id() != route.id.to_string() {
        return Err(AppError::Upstream(
            "Collection identity differs from request".into(),
        ));
    }
    let mut tracks = tracks(songs);
    let mut have = HashSet::new();
    tracks.retain(|t| have.insert(t.id));
    let missing = raw["trackIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["id"].as_u64().filter(|id| *id > 0))
        .map(TrackId::Ncm)
        .filter(|id| have.insert(*id))
        .collect::<Vec<_>>();
    let next_offset = songs.as_array().map_or(0, Vec::len);
    let more = if route.kind == CollectionKind::Artist {
        raw["musicSize"]
            .as_u64()
            .is_some_and(|n| n as usize > next_offset)
            && next_offset > 0
    } else {
        !missing.is_empty()
    };
    Ok(Detail {
        discs: songs
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|song| {
                let id = song["id"].as_u64().filter(|id| *id > 0)?;
                let raw = song["cd"].as_str()?.trim();
                let raw = raw
                    .strip_prefix("CD")
                    .or_else(|| raw.strip_prefix("cd"))
                    .or_else(|| raw.strip_prefix("Disc"))
                    .or_else(|| raw.strip_prefix("disc"))
                    .unwrap_or(raw)
                    .trim_start();
                let digits = raw.bytes().take_while(u8::is_ascii_digit).count();
                let disc = raw[..digits].parse::<u32>().ok().filter(|n| *n > 0)?;
                Some((TrackId::Ncm(id), disc))
            })
            .collect(),
        creator_id: raw["creator"]["userId"].as_u64().filter(|id| *id > 0),
        favorite: raw["specialType"].as_u64() == Some(5),
        account: None,
        entry,
        description: raw["description"].as_str().unwrap_or_default().to_owned(),
        duration: tracks.iter().filter_map(|t| t.duration_secs).sum(),
        tracks,
        albums: vec![],
        missing,
        next_offset,
        more,
        albums_offset: 0,
        more_albums: false,
        subscribed: raw
            .get("subscribed")
            .or_else(|| raw.get("followed"))
            .and_then(Value::as_bool),
    })
}

#[derive(Clone, Debug)]
pub enum PageRequest {
    Tracks { offset: usize, ids: Vec<TrackId> },
    Albums { offset: usize },
}
#[derive(Clone, Debug)]
pub enum PageItems {
    Tracks(Vec<CatalogTrack>),
    Albums(Vec<CatalogCollection>),
}
#[derive(Clone, Debug)]
pub struct Page {
    pub items: PageItems,
    pub next_offset: usize,
    pub more: bool,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn album_disc_metadata_accepts_numeric_prefixes_and_leaves_unknown_at_default() {
        let value = json!({"code":200,"album":{"id":3,"name":"Double"},"songs":[
            {"id":1,"name":"A","cd":"1"},{"id":2,"name":"B","cd":"CD2 Bonus"},
            {"id":3,"name":"C","cd":"Disc 3"},{"id":4,"name":"D","cd":"unknown"}
        ]});
        let detail = parse(DetailRoute::new(CollectionKind::Album, 3), &value).unwrap();
        assert_eq!(detail.discs.len(), 3);
        assert_eq!(detail.discs[&TrackId::Ncm(2)], 2);
        assert_eq!(detail.discs[&TrackId::Ncm(3)], 3);
        assert!(!detail.discs.contains_key(&TrackId::Ncm(4)));
    }
    #[test]
    fn playlists_preserve_missing_ids_without_duplicating_first_page() {
        let route = DetailRoute::new(CollectionKind::Playlist, 7);
        let value = json!({"code":200,"playlist":{"id":7,"name":"Night","tracks":[{"id":1,"name":"A"},{"id":1,"name":"A"}],"trackIds":[{"id":1},{"id":2},{"id":2},{"id":3},{"id":0}]}});
        let data = parse(route, &value).unwrap();
        assert_eq!(data.tracks.len(), 1);
        assert_eq!(data.missing, vec![TrackId::Ncm(2), TrackId::Ncm(3)]);
        assert!(data.more);
        assert!(parse(DetailRoute::new(CollectionKind::Playlist, 8), &value).is_err());
    }
    #[test]
    fn artist_offset_counts_invalid_provider_rows() {
        let value = json!({"code":200,"artist":{"id":3,"name":"A","musicSize":5},"hotSongs":[{"id":1,"name":"A"},{"id":0,"name":"bad"}]});
        let data = parse(DetailRoute::new(CollectionKind::Artist, 3), &value).unwrap();
        assert_eq!(data.next_offset, 2);
        assert_eq!(data.tracks.len(), 1);
        assert!(data.more);
        assert!(
            parse(
                DetailRoute::new(CollectionKind::Album, 3),
                &json!({"code":200})
            )
            .is_err()
        );
    }
}
