//! Online collections have their own bounded I/O lane and virtualized views.
mod batch;
pub mod data;
mod editor;
mod subscription;
mod view;
use crate::{
    latest_request::LatestRequest,
    modal::FocusRestore,
    navigation::{Navigate, Route},
    service_adapter::Client,
};
use data::{CollectionKind, CollectionRoute, Detail, DetailRoute, PageRequest};
use gpui_kit::{component::input::InputState, *};
use std::sync::Arc;

enum Request {
    Initial(CollectionRoute),
    Page(PageRequest),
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
    selection: crate::selection::Selection<sumi_application::TrackId>,
    editor: Entity<editor::Editor>,
    _editor: Subscription,
    client: Arc<Client>,
    route: Option<CollectionRoute>,
    collection_generation: u64,
    detail: Option<Detail>,
    input: Entity<InputState>,
    visible: Arc<Vec<usize>>,
    filter: Entity<crate::track_filter::TrackFilter>,
    album_layout: Arc<crate::track_filter::album::Layout>,
    search: Arc<crate::track_filter::SearchIndex>,
    _filter: Subscription,
    scroll: crate::paged_list::PagedList,
    loading: bool,
    error: Option<crate::i18n::Message>,
    collapsed: bool,
    shared_anchors: crate::shared_cover::AnchorSet,
    shared_cover_anchor: crate::shared_cover::Anchor,
    requests: LatestRequest<Request>,
    fetch: Option<Task<()>>,
    description_open: bool,
    description_focus: FocusHandle,
    description_restore: FocusRestore,
    play_all_after_load: Option<PendingCatalogPlayback>,
    prepare: Option<Task<()>>,
    subscription: Option<Task<()>>,
    subscription_state: subscription::Projection,
    current_song: Option<sumi_application::TrackId>,
    cover_revision: u64,
    likes_revision: u64,
    _input: Subscription,
    _updates: Task<()>,
    _downloads: Subscription,
    _providers: Task<()>,
    _accounts: Task<()>,
}
impl EventEmitter<Navigate> for OnlineView {}

impl OnlineView {
    pub(crate) fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            if !active {
                self.shared_anchors.advance_frame();
                self.shared_cover_anchor.invalidate();
                self.editor.update(cx, |editor, cx| editor.invalidate(cx));
            }
            cx.notify();
        }
    }

    pub(crate) fn page_filter(&self) -> Option<&Entity<InputState>> {
        self.detail.as_ref()?;
        self.route
            .as_ref()
            .filter(|route| !route.albums())
            .map(|_| &self.input)
    }

    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| crate::track_filter::TrackFilter::new(window, cx));
        let input = filter.read(cx).input.clone();
        let filter_subscription = cx.subscribe(
            &filter,
            |this, filter, _: &crate::track_filter::Changed, cx| {
                this.visible = filter.read(cx).visible.clone();
                this.album_layout = filter.read(cx).album.clone();
                this.summarize_selection();
                cx.notify();
            },
        );
        let sub = cx.subscribe(
            &filter,
            |this, _, _: &crate::track_filter::QueryChanged, cx| {
                this.scroll.reset();
                cx.notify();
            },
        );
        let updates = client
            .updates
            .subscribe(crate::updates::TRACK | crate::updates::COVERS | crate::updates::LIKES);
        let updates_task = crate::updates::observe(updates, cx, |this, cx| {
            let covers = this.client.covers.revision();
            let likes = this.client.online_likes.snapshot().revision;
            let song = this.client.state.snapshot().playback.track_id;
            let covers_changed = covers != this.cover_revision;
            let rows_changed = this.route.as_ref().is_some_and(|route| !route.albums())
                && (likes != this.likes_revision
                    || this.current_track_changed(song));
            this.cover_revision = covers;
            this.likes_revision = likes;
            this.current_song = song;
            if this.active && (covers_changed || rows_changed) {
                cx.notify();
            }
        });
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
        let shared_anchors = crate::shared_cover::AnchorSet::default();
        let shared_cover_anchor =
            crate::shared_cover::Anchor::with_frame_epoch(shared_anchors.frame_epoch());
        Self {
            current_song: client.state.snapshot().playback.track_id,
            cover_revision: client.covers.revision(),
            likes_revision: client.online_likes.snapshot().revision,
            _downloads: cx.observe(&crate::downloads::owner(cx), |this, _, cx| {
                if this.active {
                    cx.notify();
                }
            }),
            row_actions: cx.new(|cx| crate::list_actions::ListActions::new(client.clone(), cx)),
            selection: Default::default(),
            editor,
            _editor: editor_subscription,
            active: false,
            client,
            route: None,
            collection_generation: 0,
            detail: None,
            input,
            visible: Arc::default(),
            filter,
            album_layout: Arc::default(),
            search: Arc::default(),
            _filter: filter_subscription,
            scroll: crate::paged_list::PagedList::default(),
            loading: false,
            error: None,
            collapsed: false,
            shared_anchors,
            shared_cover_anchor,
            requests: LatestRequest::default(),
            fetch: None,
            description_open: false,
            description_focus: cx.focus_handle(),
            description_restore: FocusRestore::default(),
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

    fn current_track_changed(&self, current: Option<sumi_application::TrackId>) -> bool {
        self.detail.as_ref().is_some_and(|detail| {
            crate::track_row::current_changed(
                self.current_song,
                current,
                self.visible.iter().map(|&index| detail.tracks[index].id),
            )
        })
    }
    pub fn shared_anchor(&self, key: &str) -> crate::shared_cover::Anchor {
        self.shared_anchors.shared_anchor(key)
    }

    pub fn shared_cover_anchor(&self) -> crate::shared_cover::Anchor {
        self.shared_cover_anchor.clone()
    }
    pub fn configure(&mut self, route: DetailRoute, window: &mut Window, cx: &mut Context<Self>) {
        self.configure_route(CollectionRoute::Ncm(route), window, cx);
    }

    pub fn configure_catalog(
        &mut self,
        collection: sumi_application::application::catalog::CatalogCollection,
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
        let section_loaded = self
            .detail
            .as_ref()
            .is_some_and(|detail| detail.section_loaded(route.section()));
        if !same {
            self.shared_anchors.advance_frame();
            self.shared_cover_anchor.invalidate();
            self.collection_generation = self.collection_generation.wrapping_add(1);
        }
        self.route = Some(route.clone());
        self.collapsed = route.albums();
        self.description_open = false;
        self.scroll.reset();
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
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
        self.shared_anchors.advance_frame();
        self.shared_cover_anchor.invalidate();
        self.requests.invalidate();
        // Ownership is hidden until refreshed account-bound detail arrives.
        if let Some(detail) = &mut self.detail
            && let Some(ncm) = &mut detail.ncm
        {
            ncm.account = None;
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
            filter.configure_sorted(self.search.clone(), sort, cx)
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
                Request::Page(page) => page.clone().load(&app).await.map(Response::Page),
            }
            .map_err(|e| crate::i18n::error(&e));
            (request, result)
        });
        self.fetch = Some(cx.spawn(async move |this, cx| {
            let (request, result) = work.await;
            let _ =
                this.update(cx, |this, cx| {
                    this.fetch = None;
                    if this.requests.finish(generation) {
                        let mut first_new = if matches!(request, Request::Initial(_)) {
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
                                this.detail = Some(*detail);
                            }
                            Ok(Response::Page(page)) => {
                                if let Some(detail) = &mut this.detail {
                                    first_new = detail.accept_page(page);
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
                            if let Some(CollectionRoute::Catalog { collection, .. }) =
                                this.route.as_mut()
                                && collection.id == detail.collection.id
                            {
                                collection.album_count =
                                    detail.collection.album_count.or(collection.album_count);
                            }
                            this.selection
                                .retain_available(detail.tracks.iter().map(|t| t.id));
                            let added =
                                crate::track_filter::SearchIndex::build(
                                    detail.tracks.iter().enumerate().skip(first_new).map(
                                        |(i, t)| {
                                            (
                                                i,
                                                [
                                                    t.title.clone(),
                                                    t.artist_names(),
                                                    t.album_name().to_owned(),
                                                ],
                                            )
                                        },
                                    ),
                                )
                                .with_values(|i| (&detail.tracks[i]).into());
                            let mut index = if first_new == 0 {
                                crate::track_filter::SearchIndex::default()
                            } else {
                                this.search.as_ref().clone()
                            };
                            index.append(added);
                            if this
                                .route
                                .as_ref()
                                .is_some_and(|r| r.kind() == CollectionKind::Album)
                                && let Some(ncm) = &detail.ncm
                            {
                                index = index.with_album_discs(
                                    detail
                                        .tracks
                                        .iter()
                                        .enumerate()
                                        .filter_map(|(i, t)| Some((i, *ncm.discs.get(&t.id)?)))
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
        self.detail
            .as_ref()
            .zip(self.route.as_ref())
            .is_some_and(|(detail, route)| detail.has_more(route.section()))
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
        let (Some(route), Some(detail)) = (self.route.as_ref(), self.detail.as_ref()) else {
            return;
        };
        if let Some(page) = detail.next_request(route.section()) {
            self.request(Request::Page(page), cx);
        }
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
        let account = detail.ncm.as_ref().and_then(|ncm| ncm.account);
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
        let identity = account.map(|account| (Some(account.user_id), account.revision));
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
                    && this.detail.as_ref().is_some_and(|detail| {
                        detail.ncm.as_ref().and_then(|ncm| ncm.account) == account
                    });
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
                            && let Some(ncm) = &mut detail.ncm
                        {
                            ncm.subscribed = Some(selected);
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
pub(crate) mod probe;
