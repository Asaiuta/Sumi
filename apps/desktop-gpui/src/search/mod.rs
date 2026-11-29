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
use sumi_app::application::catalog::{
    CatalogEntry, CatalogId, CatalogKind, CatalogQuery, CollectionKind, CollectionReference,
    Continuation, Provider,
};
#[cfg(all(windows, feature = "native-probe"))]
mod native_probe;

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
    provider: Provider,
    query_generation: u64,
    items: Vec<CatalogEntry>,
    identities: HashSet<CatalogId>,
    continuation: Option<Continuation>,
    loading: bool,
    error: Option<crate::i18n::Message>,
    dialog_error: Option<crate::i18n::Message>,
    scroll: crate::paged_list::PagedList,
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
            let current_song = this.client.state.snapshot().playback.clone().track_id;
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
            input,
            dialog_focus: cx.focus_handle(),
            restore_focus: None,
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
        if let Some(focus) = self.restore_focus.take() {
            window.focus(&focus, cx);
        }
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
    fn pick_catalog(&mut self, entry: CatalogEntry, window: &mut Window, cx: &mut Context<Self>) {
        match entry {
            CatalogEntry::Track(track) => {
                let entry = catalog_track_entry(&track);
                if track.id.provider() == "ncm" {
                    self.pick(entry, window, cx);
                    return;
                }
                if self.prepare.is_some() {
                    return;
                }
                self.close(window, cx);
                self.prepare = crate::online_playback::queue_task(
                    self.client.clone(),
                    vec![entry],
                    None,
                    crate::online_playback::QueueAction::Play(0),
                    cx,
                    move |this, result, cx| {
                        this.prepare = None;
                        if let Err(error) = result {
                            crate::feedback::show(crate::i18n::error(&error), true, cx);
                        }
                        cx.notify();
                    },
                );
            }
            CatalogEntry::Collection(collection) => {
                if collection.id.provider() != Provider::Ncm {
                    self.close(window, cx);
                    cx.emit(Navigate(Route::CatalogCollection(collection, false)));
                    return;
                }
                let Ok(id) = collection.id.native_id().parse::<u64>() else {
                    crate::feedback::show(crate::tr!("search.invalid_catalog_entry"), true, cx);
                    return;
                };
                let kind = match collection.id.kind() {
                    sumi_app::application::catalog::CollectionKind::Album => Kind::Album,
                    sumi_app::application::catalog::CollectionKind::Artist => Kind::Artist,
                    sumi_app::application::catalog::CollectionKind::Playlist => Kind::Playlist,
                };
                let entry = Entry {
                    id: data::Id::Collection(id),
                    kind,
                    name: collection.title,
                    artist: collection
                        .related_artists
                        .iter()
                        .map(|artist| artist.name.as_str())
                        .collect::<Vec<_>>()
                        .join(" / "),
                    album: String::new(),
                    cover: collection.artwork_url,
                    duration: 0.0,
                    quality: None,
                    download_max_level: None,
                    provider_metadata: sumi_app::application::catalog::ProviderTrackMetadata::Ncm,
                    vip: false,
                    cloud: false,
                    alias: String::new(),
                    artists: collection
                        .related_artists
                        .iter()
                        .filter_map(|artist| {
                            ncm_collection_id(artist, CollectionKind::Artist)
                                .map(|id| (id, artist.name.clone()))
                        })
                        .collect(),
                    album_id: None,
                    track_count: collection.track_count,
                };
                self.pick(entry, window, cx);
            }
        }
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
        if self.loading || self.continuation.is_none() {
            return;
        }
        self.request_results(self.continuation.clone(), cx);
    }
}

fn ncm_collection_id(reference: &CollectionReference, kind: CollectionKind) -> Option<u64> {
    let id = reference.id.as_ref()?;
    if id.provider() == Provider::Ncm && id.kind() == kind {
        id.native_id().parse().ok()
    } else {
        None
    }
}

pub(super) fn catalog_track_entry(track: &sumi_app::application::catalog::CatalogTrack) -> Entry {
    let mut entry = Entry::unresolved(track.id);
    entry.name.clone_from(&track.title);
    entry.artist = track
        .artists
        .iter()
        .map(|artist| artist.name.as_str())
        .collect::<Vec<_>>()
        .join(" / ");
    entry.artists = track
        .artists
        .iter()
        .filter_map(|artist| {
            ncm_collection_id(artist, CollectionKind::Artist).map(|id| (id, artist.name.clone()))
        })
        .collect();
    entry.album = track
        .album
        .as_ref()
        .map_or_else(String::new, |album| album.name.clone());
    entry.album_id = track
        .album
        .as_ref()
        .and_then(|album| ncm_collection_id(album, CollectionKind::Album));
    entry.cover.clone_from(&track.artwork_url);
    entry.duration = track.duration_secs.unwrap_or_default();
    entry.quality.clone_from(&track.quality_label);
    entry.provider_metadata.clone_from(&track.provider_metadata);
    entry
}

pub(super) fn catalog_kind(kind: Kind) -> CatalogKind {
    match kind {
        Kind::Song => CatalogKind::Track,
        Kind::Album => CatalogKind::Album,
        Kind::Artist => CatalogKind::Artist,
        Kind::Playlist => CatalogKind::Playlist,
    }
}

#[cfg(test)]
mod tests {
    use super::{CollectionKind, CollectionReference, Provider, catalog_track_entry};
    use sumi_app::application::catalog::{CatalogTrack, CollectionId, ProviderTrackMetadata};
    #[test]
    fn catalog_track_entry_preserves_ncm_relationship_ids() {
        let artist_id = CollectionId::new(Provider::Ncm, CollectionKind::Artist, "77").unwrap();
        let foreign_artist_id =
            CollectionId::new(Provider::Qq, CollectionKind::Artist, "001qvvgF38HVc4").unwrap();
        let album_id = CollectionId::new(Provider::Ncm, CollectionKind::Album, "91").unwrap();
        let track = CatalogTrack {
            id: sumi_app::TrackId::Ncm(42),
            title: "Track".into(),
            artists: vec![
                CollectionReference {
                    id: Some(artist_id),
                    name: "Artist".into(),
                },
                CollectionReference {
                    id: Some(foreign_artist_id),
                    name: "Guest".into(),
                },
            ],
            album: Some(CollectionReference {
                id: Some(album_id),
                name: "Album".into(),
            }),
            artwork_url: Some("https://example.test/cover.jpg".into()),
            duration_secs: Some(123.0),
            quality_label: Some("HQ".into()),
            provider_metadata: ProviderTrackMetadata::Ncm,
        };

        let entry = catalog_track_entry(&track);

        assert_eq!(entry.artists, vec![(77, "Artist".into())]);
        assert_eq!(entry.album_id, Some(91));
        assert_eq!(entry.artist, "Artist / Guest");
        assert_eq!(
            entry.cover.as_deref(),
            Some("https://example.test/cover.jpg")
        );
        assert_eq!(entry.quality.as_deref(), Some("HQ"));
    }
}
