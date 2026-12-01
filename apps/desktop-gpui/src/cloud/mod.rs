//! Native cloud catalogue; account and read generations bound provider results.
mod batch;
mod data;
mod matching;
mod upload;
mod view;
use crate::{
    account::AccountView, latest_request::LatestRequest, navigation::Navigate,
    paged_list::PagedList, service_adapter::Client,
};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};
use std::{collections::HashSet, sync::Arc};
use sumi_application::application::catalog::CatalogTrack;
type AccountIdentity = (u64, u64);

fn account_matches(current: Option<AccountIdentity>, expected: AccountIdentity) -> bool {
    current == Some(expected)
}

fn take_focus_if_owned<T>(restore: &mut Option<T>, owner_is_focused: bool) -> Option<T> {
    let restore = restore.take()?;
    if owner_is_focused {
        Some(restore)
    } else {
        None
    }
}

#[derive(Default)]
struct MatchExit {
    owner: Option<FocusHandle>,
    restore: Option<FocusHandle>,
}
impl MatchExit {
    fn remember_owner(&mut self, owner: FocusHandle) {
        self.owner = Some(owner);
    }

    fn retain(&mut self, restore: Option<FocusHandle>) {
        self.restore = restore;
    }

    fn take_focus(&mut self, window: &mut Window, cx: &mut App) -> Option<FocusHandle> {
        let owner_is_focused = self
            .owner
            .take()
            .is_some_and(|owner| owner.contains_focused(window, cx));
        take_focus_if_owned(&mut self.restore, owner_is_focused)
    }
}

#[derive(Default)]
struct MatchState {
    dialog: Option<matching::MatchDialog>,
    lane: LatestRequest<String>,
    task: Option<Task<()>>,
    exit: MatchExit,
}

struct DeleteConfirmation {
    targets: Vec<(sumi_application::TrackId, String)>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    pending_restore: Option<FocusHandle>,
}
impl DeleteConfirmation {
    fn new(cx: &mut Context<CloudView>) -> Self {
        Self {
            targets: Vec::new(),
            focus: cx.focus_handle(),
            restore: None,
            pending_restore: None,
        }
    }

    fn open(
        &mut self,
        targets: Vec<(sumi_application::TrackId, String)>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if targets.is_empty() {
            return;
        }
        self.restore_pending_focus(window, cx);
        self.targets = targets;
        self.restore = window.focused(cx);
        window.focus(&self.focus, cx);
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut App) {
        let restore =
            take_focus_if_owned(&mut self.restore, self.focus.contains_focused(window, cx));
        self.targets.clear();
        if let Some(focus) = restore {
            window.focus(&focus, cx);
        }
    }

    fn complete(&mut self, window: &mut Window, cx: &mut App) {
        self.cancel(window, cx);
    }

    fn discard(&mut self) {
        self.targets.clear();
        if let Some(restore) = self.restore.take() {
            self.pending_restore = Some(restore);
        }
    }

    fn restore_pending_focus(&mut self, window: &mut Window, cx: &mut App) {
        let restore = take_focus_if_owned(
            &mut self.pending_restore,
            self.focus.contains_focused(window, cx),
        );
        if let Some(focus) = restore {
            window.focus(&focus, cx);
        }
    }
}

pub struct CloudView {
    row_actions: Entity<crate::list_actions::ListActions>,
    client: Arc<Client>,
    account: Entity<AccountView>,
    active: bool,
    user: Option<u64>,
    account_revision: u64,
    tracks: Vec<CatalogTrack>,
    identities: HashSet<sumi_application::TrackId>,
    visible: Arc<Vec<usize>>,
    index: Arc<crate::track_filter::SearchIndex>,
    filter: Entity<crate::track_filter::TrackFilter>,
    _filter: Subscription,
    query: String,
    input: Entity<InputState>,
    offset: usize,
    count: usize,
    used: u64,
    capacity: u64,
    more: bool,
    loading: bool,
    error: Option<crate::i18n::Message>,
    scroll: PagedList,
    lane: LatestRequest<(u64, usize)>,
    task: Option<Task<()>>,
    prepare: Option<Task<()>>,
    selection: crate::selection::Selection<sumi_application::TrackId>,
    picker: Entity<crate::playlist_picker::PlaylistPicker>,
    deletion: DeleteConfirmation,
    mutation: Option<Task<()>>,
    matching: MatchState,
    upload: Entity<upload::UploadDialog>,
    provider_dirty: bool,
    _account: Subscription,
    _providers: Task<()>,
    _input: Subscription,
    _updates: Task<()>,
    _downloads: Subscription,
}
impl EventEmitter<Navigate> for CloudView {}
probe_content!(CloudView, |view| (
    view.loading,
    view.error.is_some(),
    !view.tracks.is_empty()
));
impl CloudView {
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
            this.sync_account(cx)
        });
        let updates = client
            .updates
            .subscribe(crate::updates::COVERS | crate::updates::TRACK | crate::updates::LIKES);
        let update_task = crate::updates::observe(updates, cx, |this, cx| {
            if this.active {
                cx.notify();
            }
        });
        let providers = client.updates.subscribe(crate::updates::PROVIDERS);
        let _ = providers.try_recv();
        let providers_task = crate::updates::observe(providers, cx, |this, cx| {
            this.provider_dirty = true;
            this.refresh_providers(cx);
        });
        Self {
            _downloads: cx.observe(&crate::downloads::owner(cx), |_, _, cx| cx.notify()),
            row_actions: cx
                .new(|cx| crate::list_actions::ListActions::new(client.clone(), window, cx)),
            upload: cx.new(|cx| upload::UploadDialog::new(client.services.cloud_upload(), cx)),
            client,
            account,
            active: false,
            user: None,
            account_revision: 0,
            tracks: vec![],
            identities: HashSet::new(),
            visible: Arc::default(),
            index: Arc::default(),
            filter,
            _filter: filter_sub,
            query: String::new(),
            input,
            offset: 0,
            count: 0,
            used: 0,
            capacity: 0,
            more: true,
            loading: false,
            error: None,
            scroll: PagedList::default(),
            lane: LatestRequest::default(),
            task: None,
            prepare: None,
            selection: crate::selection::Selection::default(),
            picker,
            deletion: DeleteConfirmation::new(cx),
            mutation: None,
            matching: MatchState::default(),
            provider_dirty: false,
            _account: account_sub,
            _providers: providers_task,
            _input: input_sub,
            _updates: update_task,
        }
    }
    fn open_upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_account(cx);
        self.upload.update(cx, |upload, cx| upload.open(window, cx));
    }
    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_upload_open(&self, cx: &App) -> bool {
        self.upload.read(cx).is_open()
    }
    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_upload(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open {
            self.open_upload(window, cx);
        } else {
            self.upload
                .update(cx, |upload, cx| upload.close(window, cx));
        }
    }
    pub fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if !active {
            self.dismiss_match(cx);
            self.upload.update(cx, |upload, cx| upload.dismiss(cx));
            self.refresh_providers(cx);
        }
        if active {
            self.sync_account(cx);
            if self.more && self.error.is_none() {
                self.load_more(cx);
            }
        }
    }
    fn account_identity(&self) -> Option<AccountIdentity> {
        self.user.map(|user| (user, self.account_revision))
    }

    fn sync_account(&mut self, cx: &mut Context<Self>) {
        let user = self.account.read(cx).active_user_id();
        let revision = self.account.read(cx).revision();
        if self.user != user || self.account_revision != revision {
            self.user = user;
            self.account_revision = revision;
            self.dismiss_match(cx);
            let account =
                self.user.map(
                    |user| sumi_application::application::cloud_upload::Account { user, revision },
                );
            self.upload
                .update(cx, |upload, cx| upload.configure(account, cx));
            self.reset(cx);
            if self.active {
                self.load_more(cx);
            }
            cx.notify();
        }
    }
    fn reset(&mut self, cx: &mut Context<Self>) {
        self.lane.invalidate();
        self.selection.exit();
        self.deletion.discard();
        self.tracks.clear();
        self.identities.clear();
        self.visible = Arc::default();
        self.index = Arc::default();
        self.filter(cx);
        self.offset = 0;
        self.count = 0;
        self.used = 0;
        self.capacity = 0;
        self.more = true;
        self.loading = false;
        self.error = None;
        self.scroll.reset();
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.mutation.is_some() || self.matching.dialog.is_some() {
            return;
        }
        self.reset(cx);
        self.load_more(cx);
        cx.notify();
    }
    fn refresh_providers(&mut self, cx: &mut Context<Self>) {
        if !self.provider_dirty || self.mutation.is_some() || self.matching.dialog.is_some() {
            return;
        }
        self.provider_dirty = false;
        self.reset(cx);
        if self.active {
            self.load_more(cx);
        }
        cx.notify();
    }
    fn accept_visible(&mut self, visible: Arc<Vec<usize>>) {
        if !Arc::ptr_eq(&self.visible, &visible) {
            self.visible = visible;
            self.summarize_selection();
        }
    }
    fn filter(&mut self, cx: &mut Context<Self>) {
        let sort = crate::track_sort::preference("cloud", true, cx);
        let visible = self.filter.update(cx, |filter, cx| {
            filter.configure_sorted(self.index.clone(), &self.query, sort, cx);
            filter.visible.clone()
        });
        self.accept_visible(visible);
    }
    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(user) = self.user else {
            return;
        };
        if self.loading || !self.more || self.mutation.is_some() {
            return;
        }
        self.loading = true;
        self.error = None;
        self.lane.replace((user, self.offset));
        self.pump(cx);
        cx.notify();
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        let Some((generation, (user, offset))) = self.lane.start() else {
            return;
        };
        let account = self.user.map(
            |user| sumi_application::application::cloud_upload::Account {
                user,
                revision: self.account_revision,
            },
        );
        let cloud_upload = self.client.services.cloud_upload();
        let observation = cloud_upload.observation().ok();
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            data::load(&app, user, offset)
                .await
                .map_err(|e| crate::i18n::error(&e))
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                if this.lane.finish(generation) {
                    this.loading = false;
                    match result {
                        Ok(page) => {
                            let available = (page.capacity > 0)
                                .then(|| page.capacity.saturating_sub(page.used));
                            if let Some((account, seen)) = account.zip(observation) {
                                let _ = cloud_upload.observe_capacity(account, seen, available);
                            }
                            this.offset += page.consumed;
                            this.count = page.count;
                            this.used = page.used;
                            this.capacity = page.capacity;
                            this.more = page.more;
                            let mut indices = Vec::with_capacity(page.tracks.len());
                            for entry in page.tracks {
                                indices.push(if this.identities.insert(entry.id) {
                                    let index = this.tracks.len();
                                    this.tracks.push(entry);
                                    Some(index)
                                } else {
                                    None
                                });
                            }
                            Arc::make_mut(&mut this.index).append(page.index.remap(|i| indices[i]));
                            if !this.more {
                                this.identities = HashSet::new();
                            }
                            this.filter(cx);
                            // Complete the catalogue so filtering and play-all never act
                            // on a silently truncated cloud collection.
                            if this.active && this.more {
                                this.load_more(cx);
                            }
                        }
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                }
                this.pump(cx);
            });
        }));
    }
    fn play_all(&mut self, cx: &mut Context<Self>) {
        if self.prepare.is_some() || self.loading || self.more || self.tracks.is_empty() {
            return;
        }
        let tracks = self.tracks.to_vec();
        let client = self.client.clone();
        let Some(identity) = self.account_identity() else {
            return;
        };
        self.prepare = crate::online_playback::queue_task(
            client,
            tracks,
            Some((Some(identity.0), identity.1)),
            crate::online_playback::QueueAction::Play(0),
            cx,
            move |this, result, cx| {
                this.prepare = None;
                if account_matches(this.account_identity(), identity) {
                    match result {
                        Ok(_) => {}
                        Err(e) => crate::feedback::show(crate::i18n::error(&e), true, cx),
                    }
                }
                cx.notify();
            },
        );
        cx.notify();
    }
}

#[cfg(all(windows, feature = "native-probe"))]
impl CloudView {
    pub(crate) fn probe_row_menu(&mut self, artwork_key: String, cx: &mut Context<Self>) {
        self.lane.invalidate();
        self.loading = false;
        self.error = None;
        self.more = false;
        self.user = Some(7);
        self.account_revision = self.account.read(cx).revision();
        self.tracks = vec![crate::list_actions::probe::track(artwork_key)];
        self.identities = self.tracks.iter().map(|t| t.id).collect();
        self.count = self.tracks.len();
        self.index = crate::list_actions::probe::index(&self.tracks);
        self.query.clear();
        self.scroll.reset();
        self.filter(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod state_tests {
    use super::{AccountIdentity, account_matches, take_focus_if_owned};

    #[test]
    fn account_identity_includes_revision() {
        let current: AccountIdentity = (42, 7);
        assert!(account_matches(Some(current), current));
        assert!(!account_matches(Some((42, 8)), current));
        assert!(!account_matches(Some((99, 7)), current));
        assert!(!account_matches(None, current));
    }

    #[test]
    fn deferred_focus_restore_requires_current_ownership() {
        let mut restore = Some("previous focus");
        assert_eq!(take_focus_if_owned(&mut restore, false), None);
        assert_eq!(restore, None);

        let mut restore = Some("previous focus");
        assert_eq!(
            take_focus_if_owned(&mut restore, true),
            Some("previous focus")
        );
        assert_eq!(restore, None);
    }
}
