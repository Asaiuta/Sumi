mod batch;
mod data;
mod view;
use crate::{
    account::AccountView,
    latest_request::LatestRequest,
    navigation::Navigate,
    paged_list::PagedList,
    service_adapter::{Catalog, Client, Command, state::Snapshot},
};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

pub struct LikedView {
    row_actions: Entity<crate::list_actions::ListActions>,
    client: Arc<Client>,
    account: Entity<AccountView>,
    active: bool,
    online: bool,
    snapshot: Arc<Snapshot>,
    likes: Arc<crate::likes::Snapshot>,
    online_likes: Arc<crate::online_likes::Snapshot>,
    local: Vec<usize>,
    remote: Arc<Vec<Arc<sumi_application::application::catalog::CatalogTrack>>>,
    visible: Arc<Vec<usize>>,
    filter: Entity<crate::track_filter::TrackFilter>,
    local_index: Arc<crate::track_filter::SearchIndex>,
    remote_index: Arc<crate::track_filter::SearchIndex>,
    local_lane: LatestRequest<(Arc<Catalog>, Arc<crate::likes::Snapshot>)>,
    local_task: Option<Task<()>>,
    _filter: Subscription,
    query: String,
    input: Entity<InputState>,
    scroll: PagedList,
    user: Option<u64>,
    loading: bool,
    error: Option<crate::i18n::Message>,
    lane: LatestRequest<(Arc<crate::online_likes::Snapshot>, u64, bool)>,
    loaded_online: Option<(u64, u64)>,
    generation: Arc<AtomicU64>,
    request: Option<Task<()>>,
    prepare: Option<Task<()>>,
    selection: crate::selection::Selection<crate::selection::SelectionKey>,
    confirm: Vec<(String, String)>,
    confirm_focus: FocusHandle,
    restore_focus: Option<FocusHandle>,
    mutation: Option<Task<()>>,
    picker: Entity<crate::playlist_picker::PlaylistPicker>,
    _input: Subscription,
    _account: Subscription,
    _updates: Task<()>,
    _downloads: Subscription,
}
impl EventEmitter<Navigate> for LikedView {}
probe_content!(LikedView, |view| (
    view.loading,
    view.error.is_some(),
    !if view.online {
        view.remote.is_empty()
    } else {
        view.local.is_empty()
    },
));
impl LikedView {
    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_online(&self) -> bool {
        self.online
    }

    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_select_online(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.select(true, window, cx);
    }

    pub fn new(
        client: Arc<Client>,
        account: Entity<AccountView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| crate::text_input::localized_state("assets.search", window, cx));
        let picker =
            cx.new(|cx| crate::playlist_picker::PlaylistPicker::new(client.clone(), window, cx));
        let filter = cx.new(|_| crate::track_filter::TrackFilter::default());
        let filter_sub = cx.subscribe(
            &filter,
            |this, filter, _: &crate::track_filter::Changed, cx| {
                this.accept_visible(filter.read(cx).visible.clone());
                if this.active {
                    cx.notify();
                }
            },
        );
        let input_sub = cx.subscribe(&input, |this, state, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = state.read(cx).value().trim().to_lowercase();
                this.filter(cx);
                this.scroll.reset();
                cx.notify();
            }
        });
        let account_sub = cx.subscribe(&account, |this, _, _: &crate::account::Changed, cx| {
            this.account_changed(cx)
        });
        let updates = client.updates.subscribe(
            crate::updates::LIKES
                | crate::updates::CATALOG
                | crate::updates::TRACK
                | crate::updates::COVERS,
        );
        let updates_task = crate::updates::observe(updates, cx, |this, cx| {
            if !this.active {
                return;
            }
            let likes = this.client.likes.snapshot();
            let snapshot = this.client.state.snapshot();
            let catalog = snapshot.catalog.clone();
            let mut changed = this.likes.revision != likes.revision;
            this.likes = likes;
            let online = this.client.online_likes.snapshot();
            let online_changed = this.online_likes.user != online.user
                || this.online_likes.ready != online.ready
                || this.online_likes.revision != online.revision;
            this.online_likes = online;
            {
                let replaced = !Arc::ptr_eq(&this.snapshot.catalog.library, &catalog.library);
                if replaced && !this.online {
                    reconcile_local_selection(
                        &mut this.selection,
                        &this.snapshot.catalog,
                        &catalog,
                    );
                }
                changed |= replaced;
                this.snapshot = snapshot;
            }
            if changed {
                this.rebuild_local(cx);
            }
            if this.active {
                if this.online && online_changed {
                    this.sync_online(false, cx);
                }
                cx.notify();
            }
        });
        cx.on_release(|this, _| {
            this.generation.fetch_add(1, Ordering::AcqRel);
        })
        .detach();
        Self {
            _downloads: cx.observe(&crate::downloads::owner(cx), |_, _, cx| cx.notify()),
            row_actions: cx
                .new(|cx| crate::list_actions::ListActions::new(client.clone(), window, cx)),
            client: client.clone(),
            account,
            active: false,
            online: false,
            snapshot: client.state.snapshot(),
            likes: Arc::default(),
            online_likes: Arc::default(),
            local: vec![],
            remote: Arc::default(),
            visible: Arc::default(),
            filter,
            local_index: Arc::default(),
            remote_index: Arc::default(),
            local_lane: LatestRequest::default(),
            local_task: None,
            _filter: filter_sub,
            query: String::new(),
            input,
            scroll: PagedList::default(),
            user: None,
            loading: false,
            error: None,
            lane: LatestRequest::default(),
            loaded_online: None,
            generation: Arc::new(AtomicU64::new(0)),
            request: None,
            prepare: None,
            selection: crate::selection::Selection::default(),
            confirm: vec![],
            confirm_focus: cx.focus_handle(),
            restore_focus: None,
            mutation: None,
            picker,
            _input: input_sub,
            _account: account_sub,
            _updates: updates_task,
        }
    }
    pub fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.selection.exit();
        }
        self.active = active;
        if active {
            self.client.likes.refresh();
            self.account_changed(cx);
            self.likes = self.client.likes.snapshot();
            self.online_likes = self.client.online_likes.snapshot();
            let snapshot = self.client.state.snapshot();
            if !self.online
                && !Arc::ptr_eq(&self.snapshot.catalog.library, &snapshot.catalog.library)
            {
                reconcile_local_selection(
                    &mut self.selection,
                    &self.snapshot.catalog,
                    &snapshot.catalog,
                );
            }
            self.snapshot = snapshot;
            self.rebuild_local(cx);
            if self.online {
                self.sync_online(false, cx);
            }
        } else {
            self.local_lane.invalidate();
            self.snapshot = Arc::new(Snapshot::default());
            self.local.clear();
            self.local_index = Arc::default();
        }
    }
    fn account_changed(&mut self, cx: &mut Context<Self>) {
        let user = self.account.read(cx).active_user_id();
        if self.user != user {
            if self.online {
                self.selection.exit();
            }
            self.user = user;
            self.remote = Arc::default();
            self.loaded_online = None;
            self.remote_index = Arc::default();
            self.lane.invalidate();
            self.generation.fetch_add(1, Ordering::AcqRel);
            self.loading = false;
            self.error = None;
            self.filter(cx);
            if self.online && self.active {
                self.sync_online(false, cx);
            }
            cx.notify();
        }
    }
    fn select(&mut self, online: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.online == online {
            return;
        }
        self.online = online;
        self.selection.exit();
        self.query.clear();
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.scroll.reset();
        self.filter(cx);
        if online {
            // The id refresh publishes a new snapshot revision when anything
            // changed; rows already loaded for this revision are kept.
            self.client.online_likes.refresh();
            self.sync_online(false, cx);
        }
        cx.notify();
    }
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.sync_online(true, cx);
    }
    fn sync_online(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(user) = self.user else {
            return;
        };
        let snapshot = self.client.online_likes.snapshot();
        if snapshot.user != Some(user) || !snapshot.ready {
            self.client.online_likes.refresh();
            return;
        }
        if !force && self.loaded_online == Some((user, snapshot.revision)) {
            return;
        }
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.loading = true;
        self.error = None;
        self.lane.replace((snapshot, generation, force));
        self.pump(cx);
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        let Some((request, (snapshot, generation, force))) = self.lane.start() else {
            return;
        };
        let app = self.client.services.clone();
        let current = self.generation.clone();
        let Some(user) = snapshot.user else {
            return;
        };
        let loaded = (user, snapshot.revision);
        let known = if force {
            Arc::default()
        } else {
            self.remote.clone()
        };
        let work = cx.background_executor().spawn(async move {
            data::load(&app, user, &snapshot.ordered, known, generation, &current)
                .await
                .map(|rows| {
                    rows.map(|rows| {
                        let index = crate::track_filter::SearchIndex::build(
                            rows.iter().enumerate().map(|(i, track)| {
                                (
                                    i,
                                    [
                                        track.title.clone(),
                                        track.artist_names(),
                                        track.album_name().to_owned(),
                                    ],
                                )
                            }),
                        )
                        .with_values(|i| rows[i].as_ref().into());
                        (rows, Arc::new(index))
                    })
                })
                .map_err(|e| crate::i18n::error(&e))
        });
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.request = None;
                if this.lane.finish(request) {
                    this.loading = false;
                    match result {
                        Ok(Some((rows, index))) => {
                            this.visible = Arc::default();
                            this.remote = Arc::new(rows);
                            this.loaded_online = Some(loaded);
                            this.remote_index = index;
                            if this.online {
                                this.selection.retain_available(
                                    this.online_likes
                                        .members
                                        .iter()
                                        .copied()
                                        .map(crate::selection::SelectionKey::Online),
                                );
                            }
                            this.filter(cx);
                        }
                        Ok(None) => {}
                        Err(e) => this.error = Some(e),
                    }
                    cx.notify();
                }
                this.pump(cx);
            });
        }));
    }
    fn rebuild_local(&mut self, cx: &mut Context<Self>) {
        self.local.clear();
        self.local_index = Arc::default();
        if !self.online {
            self.filter(cx);
        }
        self.local_lane
            .replace((self.snapshot.catalog.clone(), self.likes.clone()));
        self.pump_local(cx);
    }
    fn pump_local(&mut self, cx: &mut Context<Self>) {
        let Some((generation, (catalog, likes))) = self.local_lane.start() else {
            return;
        };
        let work = cx.background_executor().spawn(async move {
            let local: Vec<_> = likes
                .ordered
                .iter()
                .filter_map(|id| catalog.collections.media_indices.get(id).copied())
                .collect();
            let index = catalog.collections.search.in_order(local.clone());
            (local, Arc::new(index))
        });
        self.local_task = Some(cx.spawn(async move |this, cx| {
            let (local, index) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.local_task = None;
                if this.local_lane.finish(generation) {
                    this.local = local;
                    this.local_index = index;
                    if !this.online {
                        this.selection.retain_available(this.local.iter().map(|&i| {
                            crate::selection::SelectionKey::Local(
                                this.snapshot.catalog.library.tracks[i].track_key,
                            )
                        }));
                        this.filter(cx);
                    }
                    if this.active {
                        cx.notify();
                    }
                }
                this.pump_local(cx);
            });
        }));
    }
    fn accept_visible(&mut self, visible: Arc<Vec<usize>>) {
        if !Arc::ptr_eq(&self.visible, &visible) {
            self.visible = visible;
            self.summarize_selection();
        }
    }
    fn sort_scope(&self) -> &'static str {
        if self.online {
            "liked.online"
        } else {
            "liked.local"
        }
    }
    fn filter(&mut self, cx: &mut Context<Self>) {
        let sort = crate::track_sort::preference(self.sort_scope(), self.online, cx);
        let index = if self.online {
            &self.remote_index
        } else {
            &self.local_index
        };
        let visible = self.filter.update(cx, |filter, cx| {
            filter.configure_sorted(index.clone(), &self.query, sort, cx);
            filter.visible.clone()
        });
        self.accept_visible(visible);
    }
    fn play(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(index) = self.visible.get(row).copied() else {
            return;
        };
        if !self.online {
            self.client.send(Command::PlayLibrary {
                ids: self
                    .visible
                    .iter()
                    .map(|i| self.snapshot.catalog.library.tracks[*i].media_id.clone())
                    .collect(),
                start: self.snapshot.catalog.library.tracks[index].media_id.clone(),
            });
            return;
        }
        let client = self.client.clone();
        let identity = (self.user, self.account.read(cx).revision());
        let tracks = self
            .visible
            .iter()
            .map(|i| self.remote[*i].as_ref().clone())
            .collect::<Vec<_>>();
        self.prepare = crate::online_playback::queue_task(
            client,
            tracks,
            Some(identity),
            crate::online_playback::QueueAction::Play(row),
            cx,
            |this, result, cx| {
                this.prepare = None;
                if let Err(e) = result {
                    crate::feedback::show(crate::i18n::error(&e), true, cx);
                }
                cx.notify();
            },
        );
    }
}

/// SQLite rowids may be reused after deletion. Preserve a selected key only when
/// both the row key and media identity survive the catalog replacement.
fn reconcile_local_selection(
    selection: &mut crate::selection::Selection<crate::selection::SelectionKey>,
    before: &Catalog,
    after: &Catalog,
) {
    use crate::selection::SelectionKey;
    if selection.len() == 0 {
        return;
    }
    selection.retain_available(before.library.tracks.iter().filter_map(|track| {
        let index = *after.collections.media_indices.get(&track.media_id)?;
        (after.library.tracks[index].track_key == track.track_key)
            .then_some(SelectionKey::Local(track.track_key))
    }));
}

#[cfg(all(windows, feature = "native-probe"))]
impl LikedView {
    pub(crate) fn probe_row_menu(&mut self, artwork_key: String, cx: &mut Context<Self>) {
        self.lane.invalidate();
        self.loading = false;
        self.error = None;
        self.online = true;
        self.user = Some(7);
        let track = crate::list_actions::probe::track(artwork_key);
        self.remote_index = crate::list_actions::probe::index(std::slice::from_ref(&track));
        self.remote = Arc::new(vec![Arc::new(track)]);
        self.query.clear();
        self.scroll.reset();
        self.filter(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Catalog, reconcile_local_selection};
    use crate::selection::{Selection, SelectionKey};
    use std::sync::Arc;

    fn catalog(rows: &[(i64, &str)]) -> Catalog {
        let library = crate::model::test_support::library(
            rows.iter()
                .map(|(key, id)| crate::model::test_support::track(*key, id, "fixture.wav"))
                .collect(),
            vec![],
            vec![],
        );
        Catalog {
            collections: Arc::new(crate::local_catalog::Collections::build(&library)),
            library: Arc::new(library),
            ..Default::default()
        }
    }

    #[test]
    fn catalog_refresh_preserves_identity_but_rejects_reused_and_reindexed_keys() {
        let before = catalog(&[(1, "first"), (2, "reindexed"), (3, "deleted")]);
        let after = catalog(&[(3, "replacement"), (20, "reindexed"), (1, "first")]);
        let mut selection = Selection::default();
        selection.enter();
        selection.toggle_all([1, 2, 3].into_iter().map(SelectionKey::Local));
        reconcile_local_selection(&mut selection, &before, &after);
        assert_eq!(selection.len(), 1);
        assert!(selection.contains(SelectionKey::Local(1)));
        assert!(!selection.contains(SelectionKey::Local(2)));
        assert!(!selection.contains(SelectionKey::Local(3)));
        assert!(!selection.contains(SelectionKey::Local(20)));
    }
}
