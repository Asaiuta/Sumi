//! Native measurement adapter. Excluded from ordinary builds.
use super::data::DetailRoute;
use super::*;

pub(crate) fn load_more(view: &mut OnlineView, cx: &mut Context<OnlineView>) {
    view.load_more(cx);
}

pub(crate) fn detail(view: &OnlineView) -> serde_json::Value {
    let route = view.route.as_ref().map(|route| {
        let (provider, native_id) = (match route {
            CollectionRoute::Catalog { collection, .. } => Some(collection),
            CollectionRoute::Ncm(_) => None,
        })
        .map(|collection| {
            (
                match collection.id.provider() {
                    sumi_application::application::catalog::Provider::Ncm => "ncm",
                    sumi_application::application::catalog::Provider::Qq => "qq",
                    sumi_application::application::catalog::Provider::Kugou => "kugou",
                },
                collection.id.native_id().to_owned(),
            )
        })
        .or_else(|| route.ncm_route().map(|route| ("ncm", route.id.to_string())))
        .unwrap_or(("unknown", String::new()));
        serde_json::json!({
            "provider": provider,
            "native_id": native_id,
            "kind": match route.kind() {
                CollectionKind::Album => "album",
                CollectionKind::Artist => "artist",
                CollectionKind::Playlist => "playlist",
            },
            "albums": route.albums(),
        })
    });
    let detail = view.detail.as_ref().map(|detail| {
        serde_json::json!({
            "title": detail.collection.title,
            "artwork_url": detail.collection.artwork_url,
            "track_count": detail.tracks.len(),
            "album_count": detail.albums.len(),
            "album_total": detail.collection.album_count,
            "track_ids": detail.tracks.iter().take(8)
                .map(|track| track.id.to_string())
                .collect::<Vec<_>>(),
            "album_ids": detail.albums.iter().take(8)
                .map(|album| album.id.native_id())
                .collect::<Vec<_>>(),
            "album_artworks": detail.albums.iter().map(|album| {
                serde_json::json!({
                    "id": album.id.native_id(),
                    "title": album.title,
                    "url": album.artwork_url,
                })
            }).collect::<Vec<_>>(),
            "tracks_more": detail.has_more(sumi_application::application::catalog::CollectionSection::Tracks),
            "albums_more": detail.has_more(sumi_application::application::catalog::CollectionSection::Albums),
        })
    });
    serde_json::json!({
        "route": route,
        "loading": view.loading,
        "error": view.error.as_ref().map(ToString::to_string),
        "detail": detail,
    })
}

pub(crate) fn row_menu(
    view: &mut OnlineView,
    artwork_key: String,
    owned: bool,
    window: &mut Window,
    cx: &mut Context<OnlineView>,
) {
    use sumi_application::application::catalog::{
        CatalogCollection, CollectionId, CollectionKind as Kind, Provider,
    };
    view.requests.invalidate();
    view.loading = false;
    view.error = None;
    let tracks = vec![crate::native_probe::fixtures::track(artwork_key.clone())];
    view.search = crate::native_probe::fixtures::index(&tracks);
    view.route = Some(CollectionRoute::Ncm(DetailRoute::new(
        CollectionKind::Playlist,
        78,
    )));
    view.detail = Some(Detail {
        collection: CatalogCollection {
            id: CollectionId::new(Provider::Ncm, Kind::Playlist, "78").expect("fixture id"),
            title: "Offline menu fixture".into(),
            related_artists: vec![],
            artwork_url: Some(artwork_key),
            track_count: Some(1),
            album_count: None,
        },
        description: String::new(),
        tracks,
        ncm: Some(data::NcmDetailState {
            discs: Default::default(),
            creator_id: Some(if owned { 7 } else { 8 }),
            favorite: false,
            account: Some(data::NcmAccountIdentity {
                user_id: 7,
                revision: 0,
            }),
            subscribed: None,
        }),
        albums: vec![],
        track_pages: data::Pager::Complete,
        album_pages: data::Pager::Complete,
    });
    view.input
        .update(cx, |input, cx| input.set_value("", window, cx));
    view.scroll.reset();
    view.filter(cx);
    cx.notify();
}

impl crate::native_probe::Content for OnlineView {
    fn content(&self, _: &gpui_kit::App) -> (bool, bool, bool) {
        let view = self;
        (view.loading, view.error.is_some(), view.detail.is_some())
    }
}
