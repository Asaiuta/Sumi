//! Online collections have their own bounded I/O lane and virtualized views.
pub mod data;
mod subscription;
mod view;
use crate::{
    client::{Client, Command},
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
    pub active: bool,
    client: Arc<Client>,
    route: Option<DetailRoute>,
    detail: Option<Detail>,
    input: Entity<InputState>,
    query: String,
    visible: Vec<usize>,
    filter: Entity<crate::track_filter::TrackFilter>,
    search: Arc<crate::track_filter::SearchIndex>,
    _filter: Subscription,
    scroll: crate::paged_list::PagedList,
    loading: bool,
    error: Option<String>,
    collapsed: bool,
    requests: LatestRequest<Request>,
    fetch: Option<Task<()>>,
    cover_revision: u64,
    likes_revision: u64,
    current_song: Option<lyne_app::TrackId>,
    description_open: bool,
    description_focus: FocusHandle,
    restore_focus: Option<FocusHandle>,
    preparing: bool,
    action_error: Option<String>,
    prepare: Option<Task<()>>,
    subscription: Option<Task<()>>,
    subscription_state: subscription::Projection,
    _input: Subscription,
    _updates: Task<()>,
    _providers: Task<()>,
}
impl EventEmitter<Navigate> for OnlineView {}
impl OnlineView {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|_| crate::track_filter::TrackFilter::default());
        let filter_subscription = cx.subscribe(
            &filter,
            |this, filter, _: &crate::track_filter::Changed, cx| {
                this.visible = filter.read(cx).visible.as_ref().clone();
                cx.notify();
            },
        );
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索"));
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
                        if this.active {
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
        Self {
            active: false,
            client,
            route: None,
            detail: None,
            input,
            query: String::new(),
            visible: vec![],
            filter,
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
            preparing: false,
            action_error: None,
            prepare: None,
            subscription: None,
            subscription_state: Default::default(),
            _input: sub,
            _updates: updates_task,
            _providers: providers_task,
        }
    }
    pub fn configure(&mut self, route: DetailRoute, window: &mut Window, cx: &mut Context<Self>) {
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
    fn filter(&mut self, cx: &mut Context<Self>) {
        self.filter.update(cx, |filter, cx| {
            filter.configure(self.search.clone(), &self.query, cx)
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
            .map_err(|e| e.to_string());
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
                        let added = crate::track_filter::SearchIndex::build(
                            detail
                                .tracks
                                .iter()
                                .enumerate()
                                .skip(first_new)
                                .map(|(i, t)| {
                                    (i, [t.name.as_str(), t.artist.as_str(), t.album.as_str()])
                                }),
                        );
                        let mut index = if first_new == 0 {
                            crate::track_filter::SearchIndex::default()
                        } else {
                            this.search.as_ref().clone()
                        };
                        index.append(added);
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
        if self.preparing {
            return;
        }
        let Some(detail) = &self.detail else {
            return;
        };
        let ids: Vec<_> = self
            .visible
            .iter()
            .filter_map(|i| detail.tracks[*i].id.track())
            .collect();
        if ids.is_empty() {
            return;
        }
        self.preparing = true;
        self.action_error = None;
        let client = self.client.clone();
        let generation = client.begin_online_preparation();
        let work = cx
            .background_executor()
            .spawn(async move { crate::online_playback::resolve(&client, &ids, generation).await });
        self.prepare = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.preparing = false;
                this.prepare = None;
                match result {
                    Ok(Some(paths)) => this.client.send(Command::PreparedOnline {
                        generation,
                        paths,
                        start: 0,
                        append,
                    }),
                    Ok(None) => {}
                    Err(error) => this.action_error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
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
                .map_err(|e| e.to_string())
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
                                "收藏成功"
                            } else {
                                "已取消收藏"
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
