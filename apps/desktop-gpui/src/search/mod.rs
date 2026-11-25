//! Global search owns its asynchronous work independently of audio transport.
use crate::ncm as data;
mod dialog;
pub(crate) mod history;
mod results;
use crate::{
    client::Client,
    latest_request::LatestRequest,
    navigation::{Navigate, Route},
};
use data::{Entry, HotWord, Kind};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    prelude::FluentBuilder,
    *,
};
use std::{collections::HashSet, sync::Arc, time::Duration};

pub struct SearchView {
    active: bool,
    client: Arc<Client>,
    input: Entity<InputState>,
    dialog_focus: FocusHandle,
    restore_focus: Option<FocusHandle>,
    open: bool,
    hot: Option<Vec<HotWord>>,
    suggestions: Vec<Entry>,
    selected: Option<usize>,
    keyword: String,
    kind: Kind,
    items: Vec<Entry>,
    identities: HashSet<data::Id>,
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
    suggestion_requests: LatestRequest<String>,
    result_requests: LatestRequest<usize>,
    suggestion_fetch: Option<Task<()>>,
    result_fetch: Option<Task<()>>,
    hot_fetch: Option<Task<()>>,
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
    pub(crate) fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            cx.notify();
        }
    }

    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        let updates_task = crate::updates::observe(updates, cx, |this, cx| {
            let revision = this.client.covers.revision();
            let likes_revision = this.client.online_likes.snapshot().revision;
            let current_song = this.client.playback.lock().ok().and_then(|p| p.track_id);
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
                        this.suggestion_requests.invalidate();
                        let query = input.read(cx).value().trim().to_owned();
                        this.debounce = None;
                        if this.open && !query.is_empty() {
                            this.debounce = Some(cx.spawn(async move |this, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_millis(300))
                                    .await;
                                let _ = this.update(cx, |this, cx| {
                                    this.suggestion_requests.replace(query);
                                    this.pump_suggestions(cx);
                                });
                            }));
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.submit_search(window, cx),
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
            hot: None,
            suggestions: vec![],
            selected: None,
            keyword: String::new(),
            kind: Kind::Song,
            items: vec![],
            identities: HashSet::new(),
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
            suggestion_requests: LatestRequest::default(),
            result_requests: LatestRequest::default(),
            suggestion_fetch: None,
            result_fetch: None,
            hot_fetch: None,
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
        self.load_hot(cx);
        cx.notify();
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.debounce = None;
        self.selected = None;
        self.suggestion_requests.invalidate();
        if let Some(focus) = self.restore_focus.take() {
            window.focus(&focus, cx);
        }
        cx.notify();
    }
    pub fn configure(&mut self, query: String, kind: Kind, cx: &mut Context<Self>) {
        if self.keyword == query && self.kind == kind && !self.items.is_empty() {
            return;
        }
        self.keyword = query;
        self.kind = kind;
        self.items.clear();
        self.identities.clear();
        self.more = false;
        self.scroll.reset();
        self.request_results(0, cx);
    }
    fn load_hot(&mut self, cx: &mut Context<Self>) {
        if self.hot.is_some() || self.hot_fetch.is_some() {
            return;
        }
        let ncm = self.client.services.ncm();
        let work = cx
            .background_executor()
            .spawn(async move { ncm.hot_search()?.result().await });
        self.hot_fetch = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.hot_fetch = None;
                if let Ok(hot) = result {
                    this.hot = Some(hot);
                    if this.open {
                        cx.notify();
                    }
                }
            });
        }));
    }
    fn hot_words(&self) -> &[HotWord] {
        self.hot.as_deref().unwrap_or_default()
    }
    fn pump_suggestions(&mut self, cx: &mut Context<Self>) {
        let Some((generation, query)) = self.suggestion_requests.start() else {
            return;
        };
        let ncm = self.client.services.ncm();
        let work = cx
            .background_executor()
            .spawn(async move { ncm.search_suggestions(query)?.result().await });
        self.suggestion_fetch = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.suggestion_fetch = None;
                if this.suggestion_requests.finish(generation) {
                    match result {
                        Ok(suggestions) => this.suggestions = suggestions,
                        Err(error) => this.dialog_error = Some(crate::i18n::error(&error)),
                    }
                    this.selected = None;
                    cx.notify();
                }
                this.pump_suggestions(cx);
            });
        }));
    }
    fn request_results(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        self.result_requests.replace(offset);
        self.pump_results(cx);
        cx.notify();
    }
    fn pump_results(&mut self, cx: &mut Context<Self>) {
        let Some((generation, offset)) = self.result_requests.start() else {
            return;
        };
        let ncm = self.client.services.ncm();
        let query = self.keyword.clone();
        let kind = self.kind;
        let work = cx
            .background_executor()
            .spawn(async move { ncm.search_catalog(query, kind, offset)?.result().await });
        self.result_fetch = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.result_fetch = None;
                if this.result_requests.finish(generation) {
                    this.loading = false;
                    match result {
                        Ok(page) => {
                            let ids = &mut this.identities;
                            this.items.extend(
                                page.items.into_iter().filter(|entry| ids.insert(entry.id)),
                            );
                            this.more = page.more;
                            this.next_offset = page.next_offset;
                        }
                        Err(error) => this.error = Some(crate::i18n::error(&error)),
                    }
                    cx.notify();
                }
                this.pump_results(cx);
            });
        }));
    }
    fn submit(&mut self, keyword: String, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let keyword = keyword.trim().to_owned();
        if keyword.is_empty() {
            return;
        }
        cx.global_mut::<history::HistoryStore>().record(&keyword);
        self.close(window, cx);
        cx.emit(Navigate(Route::Search(keyword, kind)));
        cx.notify();
    }
    fn pick(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = entry.id.track() {
            self.client.play_online(id);
            self.close(window, cx);
        } else {
            self.close(window, cx);
            if let Some(route) = crate::online::data::DetailRoute::from_entry(&entry) {
                cx.emit(Navigate(Route::Online(route)));
            }
        }
    }
    fn submit_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            if let Some(index) = self.selected {
                let keyword = cx
                    .global::<history::HistoryStore>()
                    .values()
                    .iter()
                    .cloned()
                    .chain(self.hot_words().iter().map(|word| word.text.clone()))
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
        self.request_results(self.next_offset, cx);
    }
}
