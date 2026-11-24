//! Native cloud catalogue; account and read generations bound provider results.
mod batch;
mod data;
mod matching;
mod picker;
mod upload;
mod view;
use crate::{
    account::AccountView, client::Client, latest_request::LatestRequest, navigation::Navigate,
    ncm::Entry, paged_list::PagedList,
};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
pub struct CloudView {
    row_actions: Entity<crate::list_actions::ListActions>,
    client: Arc<Client>,
    account: Entity<AccountView>,
    active: bool,
    user: Option<u64>,
    account_revision: u64,
    tracks: Vec<Entry>,
    identities: HashSet<crate::ncm::Id>,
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
    selection: crate::selection::Selection<sumi_app::TrackId>,
    picker: Entity<crate::playlist_picker::PlaylistPicker>,
    confirm: Vec<(sumi_app::TrackId, String)>,
    confirm_focus: FocusHandle,
    restore_focus: Option<FocusHandle>,
    mutation: Option<Task<()>>,
    matching: Option<matching::MatchDialog>,
    match_lane: LatestRequest<String>,
    match_task: Option<Task<()>>,
    match_restore: Option<FocusHandle>,
    upload_open: bool,
    upload_rows: Vec<sumi_app::application::cloud_upload::Row>,
    upload_sent: HashMap<u64, u64>,
    upload_focus: FocusHandle,
    upload_restore: Option<FocusHandle>,
    upload_scroll: PagedList,
    upload_poll: Option<Task<()>>,
    upload_operation: Option<Task<()>>,
    upload_error: Option<String>,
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
        let update_task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        if this.active {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let providers = client.updates.subscribe(crate::updates::PROVIDERS);
        let _ = providers.try_recv();
        let providers_task = cx.spawn(async move |this, cx| {
            while providers.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        this.provider_dirty = true;
                        this.refresh_providers(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            _downloads: cx.observe(&crate::downloads::owner(cx), |_, _, cx| cx.notify()),
            row_actions: cx
                .new(|cx| crate::list_actions::ListActions::new(client.clone(), window, cx)),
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
            confirm: Vec::new(),
            confirm_focus: cx.focus_handle(),
            restore_focus: None,
            mutation: None,
            matching: None,
            match_lane: LatestRequest::default(),
            match_task: None,
            match_restore: None,
            upload_open: false,
            upload_rows: Vec::new(),
            upload_sent: HashMap::new(),
            upload_focus: cx.focus_handle(),
            upload_restore: None,
            upload_scroll: PagedList::default(),
            upload_poll: None,
            upload_operation: None,
            upload_error: None,
            provider_dirty: false,
            _account: account_sub,
            _providers: providers_task,
            _input: input_sub,
            _updates: update_task,
        }
    }
    pub fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if !active {
            self.dismiss_match(cx);
            self.dismiss_upload();
            self.refresh_providers(cx);
        }
        if active {
            self.sync_account(cx);
            if self.more && self.error.is_none() {
                self.load_more(cx);
            }
        }
    }
    fn sync_account(&mut self, cx: &mut Context<Self>) {
        let user = self.account.read(cx).active_user_id();
        let revision = self.account.read(cx).revision();
        if self.user != user || self.account_revision != revision {
            self.user = user;
            self.account_revision = revision;
            self.dismiss_match(cx);
            self.dismiss_upload();
            self.upload_rows.clear();
            self.upload_sent.clear();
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
        self.confirm.clear();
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
        if self.mutation.is_some() || self.matching.is_some() {
            return;
        }
        self.reset(cx);
        self.load_more(cx);
        cx.notify();
    }
    fn refresh_providers(&mut self, cx: &mut Context<Self>) {
        if !self.provider_dirty || self.mutation.is_some() || self.matching.is_some() {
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
        let account = self
            .user
            .map(|user| sumi_app::application::cloud_upload::Account {
                user,
                revision: self.account_revision,
            });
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
        let tracks = self
            .tracks
            .iter()
            .map(|track| track.queue_track())
            .collect::<Vec<_>>();
        let client = self.client.clone();
        let generation = client.begin_online_preparation();
        let user = self.user;
        let identity = (user, self.account_revision);
        let work = cx.background_executor().spawn(async move {
            crate::online_playback::queue(
                &client,
                tracks,
                generation,
                Some(identity),
                crate::online_playback::QueueAction::Play(0),
            )
            .await
        });
        self.prepare = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.prepare = None;
                if this.user == user {
                    match result {
                        Ok(_) => {}
                        Err(e) => crate::feedback::show(crate::i18n::error(&e), true, cx),
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
