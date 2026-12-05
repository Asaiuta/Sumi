//! Global search owns its asynchronous work independently of audio transport.
use crate::ncm as data;
mod dialog;
pub(crate) mod history;
mod input_menu;
mod results;
use crate::{
    latest_request::LatestRequest,
    modal::FocusRestore,
    navigation::{Navigate, Route},
    service_adapter::Client,
};
use data::{HotWord, Kind};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    prelude::FluentBuilder,
    *,
};
use std::{collections::HashSet, sync::Arc, time::Duration};
use sumi_application::application::catalog::{
    CatalogEntry, CatalogId, CatalogKind, CatalogQuery, Continuation, Provider,
};

pub struct SearchView {
    active: bool,
    client: Arc<Client>,
    row_actions: Entity<crate::list_actions::ListActions>,
    input: Entity<InputState>,
    dialog_focus: FocusHandle,
    restore_focus: FocusRestore,
    open: bool,
    hot: Option<Vec<HotWord>>,
    suggestions: Vec<CatalogEntry>,
    selected: Option<usize>,
    keyword: String,
    kind: Kind,
    provider: Provider,
    query_generation: u64,
    items: Vec<CatalogEntry>,
    identities: HashSet<CatalogId>,
    continuation: Option<Continuation>,
    loading: bool,
    error: Option<crate::i18n::Message>,
    dialog_error: Option<crate::i18n::Message>,
    scroll: crate::paged_list::PagedList,
    shared_anchors: crate::shared_cover::AnchorSet,
    body_scroll: ScrollHandle,
    body_height: Pixels,
    option_bounds: std::collections::HashMap<usize, Bounds<Pixels>>,
    scroll_selection: bool,
    suggestion_requests: LatestRequest<String>,
    result_requests: LatestRequest<Option<Continuation>>,
    suggestion_fetch: Option<Task<()>>,
    result_fetch: Option<Task<()>>,
    hot_fetch: Option<Task<()>>,
    debounce: Option<Task<()>>,
    prepare: Option<Task<()>>,
    _input: Subscription,
    cover_revision: u64,
    likes_revision: u64,
    current_song: Option<sumi_application::TrackId>,
    _updates: Task<()>,
    _history_errors: Task<()>,
}
impl EventEmitter<Navigate> for SearchView {}

impl SearchView {
    pub(crate) fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            if !active {
                self.shared_anchors.advance_frame();
            }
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
            let current_song = this.client.state.snapshot().playback.track_id;
            let covers_changed = revision != this.cover_revision;
            let song_changed =
                likes_revision != this.likes_revision || current_song != this.current_song;
            this.cover_revision = revision;
            this.likes_revision = likes_revision;
            this.current_song = current_song;
            if (covers_changed && (this.active || this.open))
                || (song_changed && this.active && this.kind == Kind::Song)
            {
                cx.notify();
            }
        });
        let input = cx.new(|cx| {
            crate::text_input::localized_state("search.search_songs_artists_or_albums", window, cx)
                .context_menu(false)
        });
        let row_actions = cx.new(|cx| crate::list_actions::ListActions::new(client.clone(), cx));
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
                        if this.open && this.provider == Provider::Ncm && !query.is_empty() {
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
            row_actions,
            input,
            dialog_focus: cx.focus_handle(),
            restore_focus: FocusRestore::default(),
            open: false,
            hot: None,
            suggestions: vec![],
            selected: None,
            keyword: String::new(),
            kind: Kind::Song,
            provider: Provider::Ncm,
            query_generation: 0,
            items: vec![],
            identities: HashSet::new(),
            continuation: None,
            loading: false,
            error: None,
            dialog_error: None,
            scroll: crate::paged_list::PagedList::default(),
            shared_anchors: crate::shared_cover::AnchorSet::default(),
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
            prepare: None,
            _input: subscription,
            cover_revision: 0,
            likes_revision: 0,
            current_song: None,
            _updates: updates_task,
            _history_errors: history_errors,
        }
    }
    pub fn shared_anchor(&self, key: &str) -> crate::shared_cover::Anchor {
        self.shared_anchors.shared_anchor(key)
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_focus.capture(window, cx);
        self.open = true;
        self.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.dialog_error = None;
        self.selected = None;
        self.body_scroll.set_offset(point(px(0.), px(0.)));
        if self.provider == Provider::Ncm {
            self.load_hot(cx);
        }
        cx.notify();
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.debounce = None;
        self.selected = None;
        self.suggestion_requests.invalidate();
        self.restore_focus.restore_if(
            self.dialog_focus.contains_focused(window, cx)
                || self.input.focus_handle(cx).contains_focused(window, cx),
            window,
            cx,
        );
        cx.notify();
    }
    pub fn configure(
        &mut self,
        query: String,
        kind: Kind,
        provider: Provider,
        cx: &mut Context<Self>,
    ) {
        if self.keyword == query
            && self.kind == kind
            && self.provider == provider
            && (!self.items.is_empty() || self.loading)
        {
            return;
        }
        let provider_changed = self.provider != provider;
        self.keyword = query;
        self.kind = kind;
        self.provider = provider;
        if provider_changed {
            self.suggestion_requests.invalidate();
            self.suggestions.clear();
            self.selected = None;
            self.dialog_error = None;
        }
        self.shared_anchors.advance_frame();
        self.items.clear();
        self.identities.clear();
        self.continuation = None;
        self.query_generation = self.query_generation.wrapping_add(1);
        self.scroll.reset();
        self.request_results(None, cx);
    }
    pub(super) fn select_provider(&mut self, provider: Provider, cx: &mut Context<Self>) {
        if self.provider == provider {
            return;
        }
        cx.emit(Navigate(Route::Search(
            self.keyword.clone(),
            self.kind,
            provider,
        )));
    }
    fn load_hot(&mut self, cx: &mut Context<Self>) {
        if self.hot.is_some() || self.hot_fetch.is_some() {
            return;
        }
        let ncm = self.client.services.ncm_catalog();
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
        if self.provider == Provider::Ncm {
            self.hot.as_deref().unwrap_or_default()
        } else {
            &[]
        }
    }
    fn pump_suggestions(&mut self, cx: &mut Context<Self>) {
        if self.provider != Provider::Ncm {
            self.suggestions.clear();
            self.dialog_error = None;
            return;
        }
        let Some((generation, query)) = self.suggestion_requests.start() else {
            return;
        };
        let ncm = self.client.services.ncm_catalog();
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
    fn request_results(&mut self, continuation: Option<Continuation>, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        self.result_requests.replace(continuation);
        self.pump_results(cx);
        cx.notify();
    }
    fn pump_results(&mut self, cx: &mut Context<Self>) {
        let Some((generation, continuation)) = self.result_requests.start() else {
            return;
        };
        let catalog = self.client.services.catalog();
        let query = CatalogQuery::new(
            self.provider,
            catalog_kind(self.kind),
            self.keyword.clone(),
            50,
            self.query_generation,
            None,
        );
        let query_generation = self.query_generation;
        let work = cx.background_executor().spawn(async move {
            let query = query.map_err(|error| anyhow::anyhow!(error))?;
            catalog
                .search_page(query, continuation, Default::default())?
                .result()
                .await
                .map_err(anyhow::Error::from)
        });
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
                                page.entries
                                    .into_iter()
                                    .filter(|entry| ids.insert(entry.id())),
                            );
                            if query_generation == this.query_generation {
                                this.continuation = page.continuation;
                            }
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
        cx.emit(Navigate(Route::Search(keyword, kind, self.provider)));
        cx.notify();
    }
    fn play_result(
        &mut self,
        index: usize,
        id: sumi_application::TrackId,
        button: bool,
        cx: &mut Context<Self>,
    ) {
        use crate::preferences::{PlayScope, Preferences};
        let Some(CatalogEntry::Track(track)) = self.items.get(index) else {
            return;
        };
        if track.id != id {
            return;
        }
        let scope = if button {
            let Some(scope) = self
                .client
                .row_play_scope(self.current_song == Some(id), cx)
            else {
                return;
            };
            scope
        } else {
            cx.global::<Preferences>().search_play_scope
        };
        let (tracks, start) = match scope {
            PlayScope::Track => (vec![track.clone()], 0),
            PlayScope::List => {
                let start = self.items[..index]
                    .iter()
                    .filter(|item| matches!(item, CatalogEntry::Track(_)))
                    .count();
                let tracks = self
                    .items
                    .iter()
                    .filter_map(|entry| match entry {
                        CatalogEntry::Track(track) => Some(track.clone()),
                        CatalogEntry::Collection(_) => None,
                    })
                    .collect();
                (tracks, start)
            }
        };
        self.play_catalog(tracks, scope.action(start), cx);
    }

    fn play_catalog(
        &mut self,
        tracks: Vec<sumi_application::application::catalog::CatalogTrack>,
        action: crate::online_playback::QueueAction,
        cx: &mut Context<Self>,
    ) {
        if self.prepare.is_some() {
            return;
        }
        self.prepare = crate::online_playback::queue_task(
            self.client.clone(),
            tracks,
            None,
            action,
            cx,
            |this, result, cx| {
                this.prepare = None;
                if let Err(error) = result {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
                cx.notify();
            },
        );
    }

    fn pick_catalog(&mut self, entry: CatalogEntry, window: &mut Window, cx: &mut Context<Self>) {
        match entry {
            CatalogEntry::Track(track) => {
                self.close(window, cx);
                self.play_catalog(
                    vec![track],
                    crate::online_playback::QueueAction::PlayNow,
                    cx,
                );
            }
            CatalogEntry::Collection(collection) => {
                self.close(window, cx);
                cx.emit(Navigate(Route::CatalogCollection(collection, false)));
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
                self.pick_catalog(entry.clone(), window, cx);
            }
        } else {
            self.submit(query, Kind::Song, window, cx);
        }
    }
    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.continuation.is_none() {
            return;
        }
        self.request_results(self.continuation.clone(), cx);
    }
}

pub(super) fn catalog_kind(kind: Kind) -> CatalogKind {
    match kind {
        Kind::Song => CatalogKind::Track,
        Kind::Album => CatalogKind::Album,
        Kind::Artist => CatalogKind::Artist,
        Kind::Playlist => CatalogKind::Playlist,
    }
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;
