//! Online collections have their own bounded I/O lane and virtualized views.
mod batch;
pub mod data;
mod subscription;
mod view;
use crate::{
    client::Client,
    latest_request::LatestRequest,
    navigation::{Navigate, Route},
};
use data::{CollectionKind, CollectionRoute, Detail, DetailRoute, PageRequest};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};
use std::sync::Arc;

enum Request {
    Initial(CollectionRoute),
    Page(CollectionRoute, PageRequest),
}
enum Response {
    Initial(Box<Detail>),
    Page(data::Page),
}

pub struct OnlineView {
    row_actions: Entity<crate::list_actions::ListActions>,
    active: bool,
    selection: crate::selection::Selection<sumi_app::TrackId>,
    picker: Entity<crate::playlist_picker::PlaylistPicker>,
    edit_open: bool,
    edit_delete: bool,
    edit_remove: Vec<sumi_app::TrackId>,
    edit_name: Entity<InputState>,
    edit_focus: FocusHandle,
    edit_work: Option<Task<()>>,
    _edit_input: Subscription,
    client: Arc<Client>,
    route: Option<CollectionRoute>,
    collection_generation: u64,
    detail: Option<Detail>,
    input: Entity<InputState>,
    query: String,
    visible: Vec<usize>,
    filter: Entity<crate::track_filter::TrackFilter>,
    album_layout: Arc<crate::track_filter::album::Layout>,
    search: Arc<crate::track_filter::SearchIndex>,
    _filter: Subscription,
    scroll: crate::paged_list::PagedList,
    loading: bool,
    error: Option<crate::i18n::Message>,
    collapsed: bool,
    requests: LatestRequest<Request>,
    fetch: Option<Task<()>>,
    cover_revision: u64,
    likes_revision: u64,
    current_song: Option<sumi_app::TrackId>,
    description_open: bool,
    description_focus: FocusHandle,
    restore_focus: Option<FocusHandle>,
    prepare: Option<Task<()>>,
    subscription: Option<Task<()>>,
    subscription_state: subscription::Projection,
    _input: Subscription,
    _updates: Task<()>,
    _downloads: Subscription,
    _providers: Task<()>,
}
impl EventEmitter<Navigate> for OnlineView {}
probe_content!(OnlineView, |view| (
    view.loading,
    view.error.is_some(),
    view.detail.is_some()
));
impl OnlineView {
    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_load_more(&mut self, cx: &mut Context<Self>) {
        self.load_more(cx);
    }

    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_detail(&self) -> serde_json::Value {
        let route = self.route.as_ref().map(|route| {
            let (provider, native_id) = route
                .catalog_collection()
                .map(|collection| {
                    (
                        match collection.id.provider() {
                            sumi_app::application::catalog::Provider::Ncm => "ncm",
                            sumi_app::application::catalog::Provider::Qq => "qq",
                            sumi_app::application::catalog::Provider::Kugou => "kugou",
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
        let detail = self.detail.as_ref().map(|detail| {
            serde_json::json!({
                "title": detail.collection.title,
                "artwork_url": detail.collection.artwork_url,
                "track_count": detail.tracks.len(),
                "album_count": detail.albums.len(),
                "album_total": detail.collection.album_count,
                "track_ids": detail.tracks.iter().take(8)
                    .filter_map(|track| track.id.track().map(|id| id.to_string()))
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
                "tracks_more": detail.more,
                "albums_more": detail.more_albums,
            })
        });
        serde_json::json!({
            "route": route,
            "loading": self.loading,
            "error": self.error.as_ref().map(ToString::to_string),
            "detail": detail,
        })
    }

    pub(crate) fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            cx.notify();
        }
    }

    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|_| crate::track_filter::TrackFilter::default());
        let filter_subscription = cx.subscribe(
            &filter,
            |this, filter, _: &crate::track_filter::Changed, cx| {
                this.visible = filter.read(cx).visible.as_ref().clone();
                this.album_layout = filter.read(cx).album.clone();
                this.summarize_selection();
                cx.notify();
            },
        );
        let input = cx.new(|cx| crate::text_input::localized_state("assets.search", window, cx));
        let sub = cx.subscribe(&input, |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = input.read(cx).value().trim().to_lowercase();
                this.filter(cx);
                this.scroll.reset();
                cx.notify();
            }
        });
        let updates = client
            .updates
            .subscribe(crate::updates::TRACK | crate::updates::COVERS | crate::updates::LIKES);
        let updates_task = crate::updates::observe(updates, cx, |this, cx| {
            let cover_revision = this.client.covers.revision();
            let likes_revision = this.client.online_likes.snapshot().revision;
            let current_song = this.client.playback.lock().ok().and_then(|p| p.track_id);
            if this.cover_revision != cover_revision
                || this.likes_revision != likes_revision
                || this.current_song != current_song
            {
                this.cover_revision = cover_revision;
                this.likes_revision = likes_revision;
                this.current_song = current_song;
                cx.notify();
            }
        });
        let providers = client
            .updates
            .subscribe(crate::updates::PROVIDERS | crate::updates::ACCOUNTS);
        let _ = providers.try_recv();
        let providers_task = crate::updates::observe(providers, cx, |this, cx| {
            this.requests.invalidate();
            // Ownership is hidden until the refreshed account-bound detail arrives.
            if let Some(detail) = &mut this.detail {
                detail.account = None;
            }
            this.edit_open = false;
            this.selection.exit();
            if this.edit_work.is_some() {
                // The edit completion owns reload/navigation. A delete
                // must not start a detail read for the removed playlist.
                this.loading = false;
            } else if this.active {
                this.reload(cx);
            } else {
                this.detail = None;
                this.loading = false;
            }
        });
        let edit_name = cx.new(|cx| InputState::new(window, cx));
        let edit_input = cx.subscribe(&edit_name, |_, _, _: &InputEvent, cx| cx.notify());
        Self {
            _downloads: cx.observe(&crate::downloads::owner(cx), |_, _, cx| cx.notify()),
            row_actions: cx
                .new(|cx| crate::list_actions::ListActions::new(client.clone(), window, cx)),
            selection: Default::default(),
            picker: cx
                .new(|cx| crate::playlist_picker::PlaylistPicker::new(client.clone(), window, cx)),
            edit_open: false,
            edit_delete: false,
            edit_remove: vec![],
            edit_name,
            edit_focus: cx.focus_handle(),
            edit_work: None,
            _edit_input: edit_input,
            active: false,
            client,
            route: None,
            collection_generation: 0,
            detail: None,
            input,
            query: String::new(),
            visible: vec![],
            filter,
            album_layout: Arc::default(),
            search: Arc::default(),
            _filter: filter_subscription,
            scroll: crate::paged_list::PagedList::default(),
            loading: false,
            error: None,
            collapsed: false,
            requests: LatestRequest::default(),
            fetch: None,
            cover_revision: 0,
            likes_revision: 0,
            current_song: None,
            description_open: false,
            description_focus: cx.focus_handle(),
            restore_focus: None,
            prepare: None,
            subscription: None,
            subscription_state: Default::default(),
            _input: sub,
            _updates: updates_task,
            _providers: providers_task,
        }
    }
    pub fn configure(&mut self, route: DetailRoute, window: &mut Window, cx: &mut Context<Self>) {
        self.configure_route(CollectionRoute::Ncm(route), window, cx);
    }

    pub fn configure_catalog(
        &mut self,
        collection: sumi_app::application::catalog::CatalogCollection,
        albums: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.configure_route(
            CollectionRoute::from_catalog(collection, albums),
            window,
            cx,
        );
    }

    fn configure_route(
        &mut self,
        route: CollectionRoute,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selection.exit();
        self.edit_open = false;
        let same = self
            .route
            .as_ref()
            .is_some_and(|old| old.same_collection(&route));
        let section_loaded = self.detail.as_ref().is_some_and(|detail| {
            if route.albums() {
                detail.albums_query.is_some() || !route.is_catalog()
            } else {
                detail.track_query.is_some() || !route.is_catalog()
            }
        });
        if !same {
            self.collection_generation = self.collection_generation.wrapping_add(1);
        }
        self.route = Some(route.clone());
        self.collapsed = route.albums();
        self.description_open = false;
        self.scroll.reset();
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.query.clear();
        if !same || self.detail.is_none() || !section_loaded {
            self.detail = None;
            self.search = Arc::default();
            self.filter(cx);
            self.visible.clear();
            self.reload(cx);
        } else {
            self.filter(cx);
            self.resume_playlist(cx);
            cx.notify();
        }
    }
    fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(route) = self.route.clone() {
            self.request(Request::Initial(route), cx);
        }
    }
    fn sort_scope(&self) -> &'static str {
        match self.route.as_ref().map(CollectionRoute::kind) {
            Some(CollectionKind::Album) => "album",
            Some(CollectionKind::Artist) => "artist",
            _ => "playlist",
        }
    }
    fn filter(&mut self, cx: &mut Context<Self>) {
        let sort = crate::track_sort::preference(self.sort_scope(), true, cx);
        self.filter.update(cx, |filter, cx| {
            filter.configure_sorted(self.search.clone(), &self.query, sort, cx)
        });
    }
    fn request(&mut self, request: Request, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        self.requests.replace(request);
        self.pump(cx);
        cx.notify();
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        let Some((generation, request)) = self.requests.start() else {
            return;
        };
        let app = self.client.services.clone();
        let collection_generation = self.collection_generation;
        let subscription_revision = self.subscription_state.revision();
        let work = cx.background_executor().spawn(async move {
            let result = match &request {
                Request::Initial(route) => data::load(&app, route.clone(), collection_generation)
                    .await
                    .map(|d| Response::Initial(Box::new(d))),
                Request::Page(route, page) => data::page(&app, route.clone(), page)
                    .await
                    .map(Response::Page),
            }
            .map_err(|e| crate::i18n::error(&e));
            (request, result)
        });
        self.fetch = Some(cx.spawn(async move |this, cx| {
            let (request, result) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.fetch = None;
                if this.requests.finish(generation) {
                    let first_new = if matches!(request, Request::Initial(_)) {
                        0
                    } else {
                        this.detail.as_ref().map_or(0, |d| d.tracks.len())
                    };
                    this.loading = false;
                    match result {
                        Ok(Response::Initial(mut detail)) => {
                            if let Request::Initial(CollectionRoute::Ncm(route)) = request {
                                this.subscription_state.merge(
                                    subscription_revision,
                                    route,
                                    &mut detail,
                                );
                            }
                            if let Some(CollectionRoute::Catalog { collection, .. }) =
                                this.route.as_mut()
                                && collection.id == detail.collection.id
                            {
                                collection.album_count = detail
                                    .collection
                                    .album_count
                                    .or(collection.album_count);
                            }
                            this.detail = Some(*detail);
                        }
                        Ok(Response::Page(page)) => {
                            let total_count = page.total_count;
                            let page_has_more = page.more;
                            if let Some(detail) = &mut this.detail {
                                match page.items {
                                    data::PageItems::Tracks(items) => {
                                        let mut have = detail
                                            .tracks
                                            .iter()
                                            .map(|entry| entry.id)
                                            .collect::<std::collections::HashSet<_>>();
                                        detail
                                            .tracks
                                            .extend(items.into_iter().filter(|entry| have.insert(entry.id)));
                                        if let Request::Page(
                                            CollectionRoute::Ncm(route),
                                            PageRequest::Ncm(
                                                sumi_app::application::ncm::collection::PageRequest::Tracks { ids, .. },
                                            ),
                                        ) = &request
                                            && route.kind == CollectionKind::Playlist
                                        {
                                            detail.missing.drain(..ids.len());
                                        }
                                        detail.next_offset = page.next_offset;
                                        detail.more = page.more || !detail.missing.is_empty();
                                        if matches!(&request, Request::Page(CollectionRoute::Catalog { .. }, _)) {
                                            detail.track_continuation = page.continuation;
                                        }
                                    }
                                    data::PageItems::Albums(items) => {
                                        let mut have = detail
                                            .albums
                                            .iter()
                                            .map(|album| album.id.clone())
                                            .collect::<std::collections::HashSet<_>>();
                                        detail
                                            .albums
                                            .extend(items.into_iter().filter(|album| have.insert(album.id.clone())));
                                        detail.albums_offset = page.next_offset;
                                        detail.more_albums = page_has_more;
                                        detail.collection.album_count = total_count
                                            .or_else(|| {
                                                (!page_has_more)
                                                    .then_some(detail.albums.len() as u64)
                                            })
                                            .or(detail.collection.album_count);
                                        if let Some(CollectionRoute::Catalog { collection, .. }) =
                                            this.route.as_mut()
                                            && collection.id == detail.collection.id
                                        {
                                            collection.album_count = detail
                                                .collection
                                                .album_count
                                                .or(collection.album_count);
                                        }
                                        if matches!(&request, Request::Page(CollectionRoute::Catalog { .. }, _)) {
                                            detail.albums_continuation = page.continuation;
                                        }
                                    }
                                }
                            }
                        }
                        Err(error) => {
                            if this.detail.is_some() {
                                crate::feedback::show(error.clone(), true, cx);
                            }
                            this.error = Some(error);
                        }
                    }
                    if let Some(detail) = &this.detail {
                        this.selection
                            .retain_available(detail.tracks.iter().filter_map(|t| t.id.track()));
                        let added = crate::track_filter::SearchIndex::build(
                            detail
                                .tracks
                                .iter()
                                .enumerate()
                                .skip(first_new)
                                .map(|(i, t)| {
                                    (i, [t.name.as_str(), t.artist.as_str(), t.album.as_str()])
                                }),
                        )
                        .with_values(|i| (&detail.tracks[i]).into());
                        let mut index = if first_new == 0 {
                            crate::track_filter::SearchIndex::default()
                        } else {
                            this.search.as_ref().clone()
                        };
                        index.append(added);
                        if this.route.as_ref().is_some_and(|r| r.kind() == CollectionKind::Album) {
                            index = index.with_album_discs(
                                detail
                                    .tracks
                                    .iter()
                                    .enumerate()
                                    .filter_map(|(i, t)| {
                                        Some((i, *detail.discs.get(&t.id.track()?)?))
                                    })
                                    .collect(),
                            );
                        }
                        this.search = Arc::new(index);
                    }
                    this.filter(cx);
                    // Next publishes playlist metadata first, then fills its ID list
                    // in bounded batches. Play-all only becomes available when complete.
                    this.resume_playlist(cx);
                }
                this.pump(cx);
                cx.notify();
            });
        }));
    }
    fn more(&self) -> bool {
        self.detail.as_ref().is_some_and(|d| {
            if self.route.as_ref().is_some_and(CollectionRoute::albums) {
                d.more_albums
            } else {
                d.more
            }
        })
    }
    fn resume_playlist(&mut self, cx: &mut Context<Self>) {
        if self.active
            && self.error.is_none()
            && self.route.as_ref().is_some_and(|route| {
                matches!(route, CollectionRoute::Ncm(ncm) if ncm.kind == CollectionKind::Playlist && !ncm.albums)
            })
        {
            self.load_more(cx);
        }
    }
    fn load_more(&mut self, cx: &mut Context<Self>) {
        if !self.active || self.loading || !self.more() {
            return;
        }
        let (Some(route), Some(detail)) = (self.route.clone(), self.detail.as_ref()) else {
            return;
        };
        let page = match &route {
            CollectionRoute::Ncm(ncm) if ncm.albums => PageRequest::Ncm(
                sumi_app::application::ncm::collection::PageRequest::Albums {
                    offset: detail.albums_offset,
                },
            ),
            CollectionRoute::Ncm(_) => PageRequest::Ncm(
                sumi_app::application::ncm::collection::PageRequest::Tracks {
                    offset: detail.next_offset,
                    ids: detail.missing.iter().take(200).copied().collect(),
                },
            ),
            CollectionRoute::Catalog { albums: true, .. } => {
                let (Some(query), Some(continuation)) = (
                    detail.albums_query.clone(),
                    detail.albums_continuation.clone(),
                ) else {
                    return;
                };
                PageRequest::Catalog {
                    query,
                    continuation,
                }
            }
            CollectionRoute::Catalog { albums: false, .. } => {
                let (Some(query), Some(continuation)) = (
                    detail.track_query.clone(),
                    detail.track_continuation.clone(),
                ) else {
                    return;
                };
                PageRequest::Catalog {
                    query,
                    continuation,
                }
            }
        };
        self.request(Request::Page(route, page), cx);
    }
    fn play_all(&mut self, append: bool, cx: &mut Context<Self>) {
        if self.prepare.is_some() {
            return;
        }
        let (Some(route), Some(detail)) = (self.route.clone(), self.detail.as_ref()) else {
            return;
        };
        let account = detail.account;
        if route.is_catalog() {
            crate::feedback::show(crate::tr!("search.provider_playback_unavailable"), true, cx);
            return;
        }
        let tracks: Vec<_> = self
            .visible
            .iter()
            .map(|i| detail.tracks[*i].clone())
            .collect();
        if tracks.is_empty() {
            return;
        }
        let client = self.client.clone();
        let identity = account.map(|(user, revision)| (Some(user), revision));
        let action = if append {
            crate::online_playback::QueueAction::Append
        } else {
            crate::online_playback::QueueAction::Play(0)
        };
        self.prepare = crate::online_playback::queue_task(
            client,
            tracks,
            identity,
            action,
            cx,
            move |this, result, cx| {
                this.prepare = None;
                let still_showing_collection = this
                    .route
                    .as_ref()
                    .is_some_and(|current| current.same_collection(&route))
                    && this
                        .detail
                        .as_ref()
                        .is_some_and(|detail| detail.account == account);
                if still_showing_collection && let Err(error) = result {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
                cx.notify();
            },
        );
        cx.notify();
    }
    fn toggle_subscription(&mut self, cx: &mut Context<Self>) {
        if self.subscription.is_some() {
            return;
        }
        let Some(route) = self.route.as_ref().and_then(CollectionRoute::ncm_route) else {
            return;
        };
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            data::toggle_subscription(&app, route)
                .await
                .map_err(|e| crate::i18n::error(&e))
        });
        self.subscription = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.subscription = None;
                match result {
                    Ok(selected) => {
                        this.subscription_state.confirm(route, selected);
                        if this.route.as_ref().is_some_and(|r| {
                            matches!(r, CollectionRoute::Ncm(current) if current.same_collection(route))
                        })
                            && let Some(detail) = &mut this.detail
                        {
                            detail.subscribed = Some(selected);
                        }
                        crate::feedback::show(
                            if selected {
                                crate::tm!("online.added_to_favorites")
                            } else {
                                crate::tm!("online.removed_from_favorites")
                            },
                            false,
                            cx,
                        );
                    }
                    Err(error) => crate::feedback::show(error, true, cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
