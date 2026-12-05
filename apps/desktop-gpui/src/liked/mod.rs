mod batch;
mod data;
mod view;
use crate::{
    account::AccountView,
    latest_request::LatestRequest,
    modal::FocusRestore,
    navigation::Navigate,
    paged_list::PagedList,
    service_adapter::{Catalog, Client, Command, state::Snapshot},
};
use gpui_kit::{component::input::InputState, *};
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
    cover_revision: u64,
    local: Vec<usize>,
    remote: Arc<Vec<Arc<sumi_application::application::catalog::CatalogTrack>>>,
    visible: Arc<Vec<usize>>,
    filter: Entity<crate::track_filter::TrackFilter>,
    local_index: Arc<crate::track_filter::SearchIndex>,
    remote_index: Arc<crate::track_filter::SearchIndex>,
    local_lane: LatestRequest<(Arc<Catalog>, Arc<crate::likes::Snapshot>)>,
    local_task: Option<Task<()>>,
    _filter: Subscription,
    pub(super) input: Entity<InputState>,
    scroll: PagedList,
    user: Option<u64>,
    account_revision: u64,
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
    restore_focus: FocusRestore,
    mutation: Option<Task<()>>,
    _input: Subscription,
    _account: Subscription,
    _updates: Task<()>,
    _downloads: Subscription,
}
impl EventEmitter<Navigate> for LikedView {}

impl LikedView {
    pub fn new(
        client: Arc<Client>,
        account: Entity<AccountView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| crate::track_filter::TrackFilter::new(window, cx));
        let input = filter.read(cx).input.clone();
        let filter_sub = cx.subscribe(
            &filter,
            |this, filter, _: &crate::track_filter::Changed, cx| {
                this.accept_visible(filter.read(cx).visible.clone());
                if this.active {
                    cx.notify();
                }
            },
        );
        let input_sub = cx.subscribe(
            &filter,
            |this, _, _: &crate::track_filter::QueryChanged, cx| {
                this.scroll.reset();
                cx.notify();
            },
        );
        let account_sub = cx.subscribe(&account, |this, _, _: &crate::account::Changed, cx| {
            this.account_changed(cx)
        });
        let updates = client.updates.subscribe(
            crate::updates::LIKES
                | crate::updates::CATALOG
                | crate::updates::TRACK
                | crate::updates::COVERS,
        );
        let updates_task = crate::updates::observe(updates, cx, Self::sync_rows);
        cx.on_release(|this, _| {
            this.generation.fetch_add(1, Ordering::AcqRel);
        })
        .detach();
        Self {
            _downloads: cx.observe(&crate::downloads::owner(cx), |this, _, cx| {
                if this.active && this.online && (this.selection.active || !this.visible.is_empty()) {
                    cx.notify();
                }
            }),
            row_actions: cx.new(|cx| crate::list_actions::ListActions::new(client.clone(), cx)),
            client: client.clone(),
            account,
            active: false,
            online: false,
            snapshot: client.state.snapshot(),
            cover_revision: client.covers.revision(),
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
            input,
            scroll: PagedList::default(),
            user: None,
            account_revision: 0,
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
            restore_focus: FocusRestore::default(),
            mutation: None,
            _input: input_sub,
            _account: account_sub,
            _updates: updates_task,
        }
    }

    fn sync_rows(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        let next = self.client.state.snapshot();
        let likes = self.client.likes.snapshot();
        let online_likes = self.client.online_likes.snapshot();
        let catalog_changed =
            !Arc::ptr_eq(&self.snapshot.catalog.library, &next.catalog.library);
        let local_changed = catalog_changed || self.likes.revision != likes.revision;
        let online_changed = self.online_likes.user != online_likes.user
            || self.online_likes.ready != online_likes.ready
            || self.online_likes.revision != online_likes.revision
            || self.online_likes.account_revision != online_likes.account_revision;
        let covers = self.client.covers.revision();
        let artwork_changed = std::mem::replace(&mut self.cover_revision, covers) != covers;
        let playback_changed = if self.online {
            crate::track_row::current_changed(
                self.snapshot.playback.track_id,
                next.playback.track_id,
                self.visible.iter().map(|&index| self.remote[index].id),
            )
        } else {
            !local_changed && crate::track_row::current_changed(
                self.snapshot.playback.media_id.as_deref(),
                next.playback.media_id.as_deref(),
                self.visible.iter().map(|&index| {
                    self.snapshot.catalog.library.tracks[index].media_id.as_str()
                }),
            )
        };
        if catalog_changed && !self.online {
            reconcile_local_selection(&mut self.selection, &self.snapshot.catalog, &next.catalog);
        }
        self.snapshot = next;
        self.likes = likes;
        self.online_likes = online_likes;
        if local_changed {
            self.rebuild_local(cx);
        }
        if self.online && online_changed {
            self.sync_online(false, cx);
        }
        let collection_changed = if self.online { online_changed } else { local_changed };
        if collection_changed || playback_changed || (artwork_changed && !self.visible.is_empty()) {
            cx.notify();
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
            self.cover_revision = self.client.covers.revision();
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
        let account = self.account.read(cx);
        let user = account.active_user_id();
        let revision = account.revision();
        if self.user != user || self.account_revision != revision {
            if self.online {
                self.selection.exit();
            }
            self.user = user;
            self.account_revision = revision;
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
        self.client.online_likes.refresh();
        self.sync_online(true, cx);
    }
    fn sync_online(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(user) = self.user else {
            return;
        };
        let snapshot = self.client.online_likes.snapshot();
        if snapshot.user != Some(user)
            || snapshot.account_revision != self.account_revision
            || !snapshot.ready
        {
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
            data::load(
                &app,
                (user, snapshot.account_revision),
                &snapshot.ordered,
                known,
                generation,
                &current,
            )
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
                                this.filter(cx);
                            }
                        }
                        Ok(None) => {}
                        Err(e) => this.error = Some(e),
                    }
                    if this.active && this.online {
                        cx.notify();
                    }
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
                    if this.active && !this.online {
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
            filter.configure_sorted(index.clone(), sort, cx);
            filter.visible.clone()
        });
        self.accept_visible(visible);
    }
    fn play(&mut self, row: usize, scope: crate::preferences::PlayScope, cx: &mut Context<Self>) {
        use crate::preferences::PlayScope;
        let Some(index) = self.visible.get(row).copied() else {
            return;
        };
        if !self.online {
            if scope == PlayScope::Track {
                self.client.send(Command::PlayMediaNow(
                    self.snapshot.catalog.library.tracks[index].media_id.clone(),
                ));
                return;
            }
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
        if self.prepare.is_some() {
            return;
        }
        let client = self.client.clone();
        let identity = (self.user, self.account.read(cx).revision());
        let tracks = scope.select(row, self.visible.len(), |row| {
            self.remote[self.visible[row]].as_ref().clone()
        });
        self.prepare = crate::online_playback::queue_task(
            client,
            tracks,
            Some(identity),
            scope.action(row),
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

#[cfg(test)]
mod tests {
    use super::{Catalog, reconcile_local_selection};
    use crate::selection::{Selection, SelectionKey};
    use std::sync::Arc;

    fn catalog(rows: &[(i64, &str)]) -> Catalog {
        let library = crate::local_catalog::test_support::library(
            rows.iter()
                .map(|(key, id)| crate::local_catalog::test_support::track(*key, id, "fixture.wav"))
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

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;
