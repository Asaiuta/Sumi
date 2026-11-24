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
use data::{CollectionKind, Detail, DetailRoute, PageRequest};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};
use std::sync::Arc;

enum Request {
    Initial(DetailRoute),
    Page(DetailRoute, PageRequest),
}
enum Response {
    Initial(Box<Detail>),
    Page(data::Page),
}

pub struct OnlineView {
    row_actions: Entity<crate::list_actions::ListActions>,
    pub active: bool,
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
    route: Option<DetailRoute>,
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
        let updates_task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        let cover_revision = this.client.covers.revision();
                        let likes_revision = this.client.online_likes.snapshot().revision;
                        let current_song =
                            this.client.playback.lock().ok().and_then(|p| p.track_id);
                        if this.cover_revision != cover_revision
                            || this.likes_revision != likes_revision
                            || this.current_song != current_song
                        {
                            this.cover_revision = cover_revision;
                            this.likes_revision = likes_revision;
                            this.current_song = current_song;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let providers = client
            .updates
            .subscribe(crate::updates::PROVIDERS | crate::updates::ACCOUNTS);
        let _ = providers.try_recv();
        let providers_task = cx.spawn(async move |this, cx| {
            while providers.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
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
                    })
                    .is_err()
                {
                    break;
                }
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
        self.selection.exit();
        self.edit_open = false;
        let same = self.route.is_some_and(|old| old.same_collection(route));
        self.route = Some(route);
        self.collapsed = route.albums;
        self.description_open = false;
        self.scroll.reset();
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.query.clear();
        if !same || self.detail.is_none() {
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
        if let Some(route) = self.route {
            self.request(Request::Initial(route), cx);
        }
    }
    fn sort_scope(&self) -> &'static str {
        match self.route.map(|r| r.kind) {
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
        let subscription_revision = self.subscription_state.revision();
        let work = cx.background_executor().spawn(async move {
            let result = match &request {
                Request::Initial(route) => data::load(&app, *route)
                    .await
                    .map(|d| Response::Initial(Box::new(d))),
                Request::Page(route, page) => {
                    data::page(&app, *route, page).await.map(Response::Page)
                }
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
                            if let Request::Initial(route) = request {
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
                                let albums =
                                    matches!(request, Request::Page(_, PageRequest::Albums { .. }));
                                let items = if albums {
                                    &mut detail.albums
                                } else {
                                    &mut detail.tracks
                                };
                                let mut have: std::collections::HashSet<_> =
                                    items.iter().map(|e| e.id).collect();
                                for item in page.items.into_iter().filter(|e| have.insert(e.id)) {
                                    if !albums {
                                        detail.duration += item.duration;
                                    }
                                    items.push(item);
                                }
                                if albums {
                                    detail.albums_offset = page.next_offset;
                                    detail.more_albums = page.more;
                                } else {
                                    if let Request::Page(route, PageRequest::Tracks { ids, .. }) =
                                        &request
                                        && route.kind == CollectionKind::Playlist
                                    {
                                        detail.missing.drain(..ids.len());
                                    }
                                    detail.next_offset = page.next_offset;
                                    detail.more = page.more || !detail.missing.is_empty();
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
                        if this.route.is_some_and(|r| r.kind == CollectionKind::Album) {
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
            if self.route.is_some_and(|r| r.albums) {
                d.more_albums
            } else {
                d.more
            }
        })
    }
    fn resume_playlist(&mut self, cx: &mut Context<Self>) {
        if self.active
            && self.error.is_none()
            && self
                .route
                .is_some_and(|r| r.kind == CollectionKind::Playlist && !r.albums)
        {
            self.load_more(cx);
        }
    }
    fn load_more(&mut self, cx: &mut Context<Self>) {
        if !self.active || self.loading || !self.more() {
            return;
        }
        let (Some(route), Some(detail)) = (self.route, self.detail.as_ref()) else {
            return;
        };
        let page = if route.albums {
            PageRequest::Albums {
                offset: detail.albums_offset,
            }
        } else {
            PageRequest::Tracks {
                offset: detail.next_offset,
                ids: detail.missing.iter().take(200).copied().collect(),
            }
        };
        self.request(Request::Page(route, page), cx);
    }
    fn play_all(&mut self, append: bool, cx: &mut Context<Self>) {
        if self.prepare.is_some() {
            return;
        }
        let (Some(route), Some(detail)) = (self.route, self.detail.as_ref()) else {
            return;
        };
        let account = detail.account;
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
                    .is_some_and(|current| current.same_collection(route))
                    && this
                        .detail
                        .as_ref()
                        .is_some_and(|detail| detail.account == account);
                if still_showing_collection {
                    if let Err(error) = result {
                        crate::feedback::show(crate::i18n::error(&error), true, cx);
                    }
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
        let Some(route) = self.route else {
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
                        if this.route.is_some_and(|r| r.same_collection(route))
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
