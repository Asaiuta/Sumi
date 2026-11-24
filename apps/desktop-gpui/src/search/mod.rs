//! Global search owns its asynchronous work independently of audio transport.
use crate::ncm as data;
mod dialog;
pub(crate) mod history;
mod results;
use crate::{
    client::{Client, Command},
    navigation::{Navigate, Route},
};
use data::{Entry, HotWord, Kind};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    prelude::FluentBuilder,
    *,
};
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
enum Request {
    Hot,
    Suggest(String),
    Results {
        query: String,
        kind: Kind,
        offset: usize,
    },
}
enum Response {
    Hot(Vec<HotWord>),
    Suggestions(Vec<Entry>),
    Results(data::Page),
}
#[derive(Clone, Copy)]
enum Channel {
    Hot,
    Suggestions,
    Results,
}
#[derive(Default)]
struct RequestLane {
    requests: crate::latest_request::LatestRequest<Request>,
    fetch: Option<Task<()>>,
}

pub struct SearchView {
    pub active: bool,
    client: Arc<Client>,
    input: Entity<InputState>,
    dialog_focus: FocusHandle,
    restore_focus: Option<FocusHandle>,
    open: bool,
    hot: Vec<HotWord>,
    suggestions: Vec<Entry>,
    history: Vec<String>,
    selected: Option<usize>,
    keyword: String,
    kind: Kind,
    items: Vec<Entry>,
    more: bool,
    next_offset: usize,
    loading: bool,
    error: Option<crate::i18n::Message>,
    dialog_error: Option<crate::i18n::Message>,
    scroll: crate::paged_list::PagedList,
    body_scroll: ScrollHandle,
    body_height: Pixels,
    option_bounds: std::collections::HashMap<usize, Bounds<Pixels>>,
    scroll_selection: bool,
    suggestions_lane: RequestLane,
    results_lane: RequestLane,
    hot_lane: RequestLane,
    debounce: Option<Task<()>>,
    _input: Subscription,
    cover_revision: u64,
    likes_revision: u64,
    current_song: Option<sumi_app::TrackId>,
    _updates: Task<()>,
    _history_errors: Task<()>,
}
impl EventEmitter<Navigate> for SearchView {}

probe_content!(SearchView, |view| (
    view.loading,
    view.error.is_some(),
    !view.items.is_empty()
));
impl SearchView {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let history = cx.global::<history::HistoryStore>().values.clone();
        let errors = cx.global::<history::HistoryStore>().errors.clone();
        let history_errors = cx.spawn(async move |this, cx| {
            while let Ok(message) = errors.recv().await {
                if this
                    .update(cx, |_, cx| crate::feedback::show(message, true, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let updates = client
            .updates
            .subscribe(crate::updates::TRACK | crate::updates::COVERS | crate::updates::LIKES);
        let updates_task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        let revision = this.client.covers.revision();
                        let likes_revision = this.client.online_likes.snapshot().revision;
                        let current_song =
                            this.client.playback.lock().ok().and_then(|p| p.track_id);
                        if revision != this.cover_revision
                            || likes_revision != this.likes_revision
                            || current_song != this.current_song
                        {
                            this.cover_revision = revision;
                            this.likes_revision = likes_revision;
                            this.current_song = current_song;
                            if this.active || this.open {
                                cx.notify();
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let input = cx.new(|cx| {
            crate::text_input::localized_state("search.search_songs_artists_or_albums", window, cx)
        });
        let subscription =
            cx.subscribe_in(
                &input,
                window,
                |this, input, event, window, cx| match event {
                    InputEvent::Change => {
                        this.suggestions.clear();
                        this.selected = None;
                        this.dialog_error = None;
                        this.suggestions_lane.requests.invalidate();
                        let query = input.read(cx).value().trim().to_owned();
                        this.debounce = None;
                        if this.open && !query.is_empty() {
                            this.debounce = Some(cx.spawn(async move |this, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_millis(300))
                                    .await;
                                let _ = this.update(cx, |this, cx| {
                                    this.request(Request::Suggest(query), cx)
                                });
                            }));
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.activate(window, cx),
                    _ => {}
                },
            );
        Self {
            active: false,
            client,
            input,
            dialog_focus: cx.focus_handle(),
            restore_focus: None,
            open: false,
            hot: vec![],
            suggestions: vec![],
            history,
            selected: None,
            keyword: String::new(),
            kind: Kind::Song,
            items: vec![],
            more: false,
            next_offset: 0,
            loading: false,
            error: None,
            dialog_error: None,
            scroll: crate::paged_list::PagedList::default(),
            body_scroll: ScrollHandle::new(),
            body_height: px(0.),
            option_bounds: Default::default(),
            scroll_selection: false,
            suggestions_lane: RequestLane::default(),
            results_lane: RequestLane::default(),
            hot_lane: RequestLane::default(),
            debounce: None,
            _input: subscription,
            cover_revision: 0,
            likes_revision: 0,
            current_song: None,
            _updates: updates_task,
            _history_errors: history_errors,
        }
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_focus = window.focused(cx);
        self.open = true;
        self.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.dialog_error = None;
        self.selected = None;
        self.body_scroll.set_offset(point(px(0.), px(0.)));
        if self.hot.is_empty() {
            self.request(Request::Hot, cx);
        }
        cx.notify();
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.debounce = None;
        self.selected = None;
        self.suggestions_lane.requests.invalidate();
        self.hot_lane.requests.invalidate();
        if let Some(focus) = self.restore_focus.take() {
            window.focus(&focus, cx);
        }
        cx.notify();
    }
    pub fn configure(&mut self, query: String, kind: Kind, cx: &mut Context<Self>) {
        if self.keyword == query && self.kind == kind && !self.items.is_empty() {
            return;
        }
        self.keyword = query.clone();
        self.kind = kind;
        self.items.clear();
        self.more = false;
        self.next_offset = 0;
        self.loading = true;
        self.error = None;
        self.scroll.reset();
        self.request(
            Request::Results {
                query,
                kind,
                offset: 0,
            },
            cx,
        );
    }
    fn lane(&mut self, channel: Channel) -> &mut RequestLane {
        match channel {
            Channel::Hot => &mut self.hot_lane,
            Channel::Suggestions => &mut self.suggestions_lane,
            Channel::Results => &mut self.results_lane,
        }
    }
    fn request(&mut self, request: Request, cx: &mut Context<Self>) {
        let channel = match request {
            Request::Hot => Channel::Hot,
            Request::Suggest(_) => Channel::Suggestions,
            Request::Results { .. } => Channel::Results,
        };
        self.lane(channel).requests.replace(request);
        self.pump(channel, cx);
        cx.notify();
    }
    fn pump(&mut self, channel: Channel, cx: &mut Context<Self>) {
        let Some((generation, request)) = self.lane(channel).requests.start() else {
            return;
        };
        let app = self.client.services.clone();
        let query = request.clone();
        let work = cx.background_executor().spawn(async move {
            let result: anyhow::Result<Response> = async {
                Ok(match query {
                    Request::Hot => Response::Hot(app.ncm().hot_search()?.result().await?),
                    Request::Suggest(query) => Response::Suggestions(
                        app.ncm()
                            .search_suggestions(query)?
                            .result()
                            .await?
                            .into_iter()
                            .map(Into::into)
                            .collect(),
                    ),
                    Request::Results {
                        query,
                        kind,
                        offset,
                    } => Response::Results(
                        app.ncm()
                            .search_catalog(query, kind.into(), offset)?
                            .result()
                            .await?
                            .into(),
                    ),
                })
            }
            .await;
            result.map_err(|error| crate::i18n::error(&error))
        });
        self.lane(channel).fetch = Some(cx.spawn(async move |this, cx| {
            let response = work.await;
            let _ = this.update(cx, |this, cx| {
                this.lane(channel).fetch = None;
                if this.lane(channel).requests.finish(generation) {
                    this.receive(request, response);
                }
                this.pump(channel, cx);
                cx.notify();
            });
        }));
    }
    fn receive(&mut self, request: Request, response: Result<Response, crate::i18n::Message>) {
        let is_result = matches!(request, Request::Results { .. });
        let is_hot = matches!(request, Request::Hot);
        let parsed = response.map(|response| match response {
            Response::Hot(value) => self.hot = value,
            Response::Suggestions(value) => self.suggestions = value,
            Response::Results(page) => {
                let mut ids: std::collections::HashSet<_> =
                    self.items.iter().map(|e| e.id).collect();
                self.items
                    .extend(page.items.into_iter().filter(|entry| ids.insert(entry.id)));
                self.more = page.more;
                self.next_offset = page.next_offset;
            }
        });
        if is_result {
            self.loading = false;
            self.error = parsed.err();
        } else if !is_hot {
            self.dialog_error = parsed.err();
            self.selected = None;
        }
    }
    fn submit(&mut self, keyword: String, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let keyword = keyword.trim().to_owned();
        if keyword.is_empty() {
            return;
        }
        self.history.retain(|s| s != &keyword);
        self.history.insert(0, keyword.clone());
        self.history.truncate(history::LIMIT);
        self.save_history(cx);
        self.close(window, cx);
        cx.emit(Navigate(Route::Search(keyword, kind)));
        cx.notify();
    }
    fn pick(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = entry.id.track() {
            self.client.send(Command::PlayOnline(id));
            self.close(window, cx);
        } else {
            self.close(window, cx);
            if let Some(route) = crate::online::data::DetailRoute::from_entry(&entry) {
                cx.emit(Navigate(Route::Online(route)));
            }
        }
    }
    fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            if let Some(index) = self.selected {
                let keyword = self
                    .history
                    .iter()
                    .cloned()
                    .chain(self.hot.iter().map(|v| v.text.clone()))
                    .nth(index);
                if let Some(keyword) = keyword {
                    self.submit(keyword, Kind::Song, window, cx);
                }
            }
        } else if let Some(index) = self.selected.filter(|i| *i > 0) {
            if let Some(entry) = self.suggestions.get(index - 1) {
                self.pick(entry.clone(), window, cx);
            }
        } else {
            self.submit(query, Kind::Song, window, cx);
        }
    }
    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading || !self.more {
            return;
        }
        self.loading = true;
        self.error = None;
        self.request(
            Request::Results {
                query: self.keyword.clone(),
                kind: self.kind,
                offset: self.next_offset,
            },
            cx,
        );
    }
    fn save_history(&self, cx: &mut App) {
        cx.global_mut::<history::HistoryStore>().save(&self.history);
    }
}
