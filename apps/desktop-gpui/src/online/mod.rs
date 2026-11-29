//! Online collections have their own bounded I/O lane and virtualized views.
mod batch;
pub mod data;
mod editor;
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

#[derive(Clone)]
struct PendingCatalogPlayback {
    route: CollectionRoute,
    generation: u64,
    append: bool,
}

pub struct OnlineView {
    row_actions: Entity<crate::list_actions::ListActions>,
    active: bool,
    selection: crate::selection::Selection<sumi_app::TrackId>,
    picker: Entity<crate::playlist_picker::PlaylistPicker>,
    editor: Entity<editor::Editor>,
    _editor: Subscription,
    client: Arc<Client>,
    route: Option<CollectionRoute>,
    collection_generation: u64,
    detail: Option<Detail>,
    input: Entity<InputState>,
    query: String,
    visible: Arc<Vec<usize>>,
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
    description_open: bool,
    description_focus: FocusHandle,
    description_restore: Option<FocusHandle>,
    play_all_after_load: Option<PendingCatalogPlayback>,
    prepare: Option<Task<()>>,
    subscription: Option<Task<()>>,
    subscription_state: subscription::Projection,
    _input: Subscription,
    _updates: Task<()>,
    _downloads: Subscription,
    _providers: Task<()>,
    _accounts: Task<()>,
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
            if !active {
                self.editor.update(cx, |editor, cx| editor.invalidate(cx));
            }
            cx.notify();
        }
    }

    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|_| crate::track_filter::TrackFilter::default());
        let filter_subscription = cx.subscribe(
            &filter,
            |this, filter, _: &crate::track_filter::Changed, cx| {
                this.visible = filter.read(cx).visible.clone();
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
        let updates_task = crate::updates::observe(updates, cx, |_, cx| cx.notify());
        let accounts = client.updates.subscribe(crate::updates::ACCOUNTS);
        let _ = accounts.try_recv();
        let accounts_task = crate::updates::observe(accounts, cx, |this, cx| {
            this.collection_generation = this.collection_generation.wrapping_add(1);
            this.invalidate_collection(cx);
            if this.active {
                this.reload(cx);
            }
        });
        let providers = client.updates.subscribe(crate::updates::PROVIDERS);
        let _ = providers.try_recv();
        let providers_task = crate::updates::observe(providers, cx, |this, cx| {
            this.invalidate_collection(cx);
            if this
                .editor
                .read(cx)
                .owns_completion(this.collection_generation)
            {
                // The edit completion owns reload/navigation. A delete
                // must not start a detail read for the removed playlist.
                this.loading = false;
            } else if this.active {
                this.reload(cx);
            }
        });
        let editor = cx.new(|cx| editor::Editor::new(client.clone(), window, cx));
        let editor_subscription = cx.subscribe(&editor, |this, _, event: &editor::Finished, cx| {
            this.editor_finished(event, cx);
        });
        Self {
            _downloads: cx.observe(&crate::downloads::owner(cx), |_, _, cx| cx.notify()),
            row_actions: cx
                .new(|cx| crate::list_actions::ListActions::new(client.clone(), window, cx)),
            selection: Default::default(),
            picker: cx
                .new(|cx| crate::playlist_picker::PlaylistPicker::new(client.clone(), window, cx)),
            editor,
            _editor: editor_subscription,
            active: false,
            client,
            route: None,
            collection_generation: 0,
            detail: None,
            input,
            query: String::new(),
            visible: Arc::default(),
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
            description_open: false,
            description_focus: cx.focus_handle(),
            description_restore: None,
            play_all_after_load: None,
            prepare: None,
            subscription: None,
            subscription_state: Default::default(),
            _input: sub,
            _updates: updates_task,
            _providers: providers_task,
            _accounts: accounts_task,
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
        self.play_all_after_load = None;
        self.selection.exit();
        self.editor.update(cx, |editor, cx| editor.invalidate(cx));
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
            self.visible = Arc::default();
            self.reload(cx);
        } else {
            self.filter(cx);
            self.resume_playlist(cx);
            cx.notify();
        }
    }
    fn invalidate_collection(&mut self, cx: &mut Context<Self>) {
        self.requests.invalidate();
        // Ownership is hidden until refreshed account-bound detail arrives.
        if let Some(detail) = &mut self.detail {
            detail.account = None;
        }
        self.editor.update(cx, |editor, cx| editor.invalidate(cx));
        self.selection.exit();
        self.loading = false;
        if !self.active {
            self.detail = None;
        }
        cx.notify();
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
                    this.continue_catalog_playback(cx);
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
    fn continue_catalog_playback(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.play_all_after_load.clone() else {
            return;
        };
        let still_showing_collection = self.collection_generation == pending.generation
            && self.route.as_ref() == Some(&pending.route);
        if !still_showing_collection || !self.active || self.error.is_some() {
            self.play_all_after_load = None;
            return;
        }
        if self.more() {
            self.load_more(cx);
            return;
        }
        self.play_all_after_load = None;
        self.play_all(pending.append, cx);
    }
    fn play_all(&mut self, append: bool, cx: &mut Context<Self>) {
        if self.prepare.is_some() {
            return;
        }
        let (Some(route), Some(detail)) = (self.route.clone(), self.detail.as_ref()) else {
            return;
        };
        let account = detail.account;
        if route.is_catalog() && self.more() {
            self.play_all_after_load = Some(PendingCatalogPlayback {
                route,
                generation: self.collection_generation,
                append,
            });
            if !self.loading {
                self.load_more(cx);
            }
            cx.notify();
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

#[cfg(all(windows, feature = "native-probe"))]
impl OnlineView {
    pub(crate) fn probe_row_menu(
        &mut self,
        artwork_key: String,
        owned: bool,
        cx: &mut Context<Self>,
    ) {
        use sumi_app::application::catalog::{
            CatalogCollection, CollectionId, CollectionKind as Kind, Provider,
        };
        self.requests.invalidate();
        self.loading = false;
        self.error = None;
        let tracks = vec![crate::list_actions::probe::track(artwork_key.clone())];
        self.search = crate::list_actions::probe::index(&tracks);
        self.route = Some(CollectionRoute::Ncm(DetailRoute::new(
            CollectionKind::Playlist,
            78,
        )));
        self.detail = Some(Detail {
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
            discs: Default::default(),
            creator_id: Some(if owned { 7 } else { 8 }),
            favorite: false,
            account: Some((7, 0)),
            albums: vec![],
            missing: vec![],
            next_offset: 1,
            more: false,
            albums_offset: 0,
            more_albums: false,
            subscribed: None,
            track_query: None,
            track_continuation: None,
            albums_query: None,
            albums_continuation: None,
        });
        self.query.clear();
        self.scroll.reset();
        self.filter(cx);
        cx.notify();
    }
}
