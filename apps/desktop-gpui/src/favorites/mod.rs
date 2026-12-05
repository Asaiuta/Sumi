//! Account-scoped saved collections. One bounded read lane owns pagination.
mod view;
use crate::{
    account::AccountView, latest_request::LatestRequest, navigation::Navigate, ncm::Kind,
    paged_list::PagedList, service_adapter::Client,
};
use gpui_kit::*;
use std::{collections::HashSet, sync::Arc};
use sumi_application::application::catalog::{CatalogCollection, CollectionId};

pub struct FavoritesView {
    client: Arc<Client>,
    account: Entity<AccountView>,
    active: bool,
    user: Option<u64>,
    kind: Kind,
    selected_kind: Kind,
    items: Vec<CatalogCollection>,
    identities: HashSet<CollectionId>,
    offset: usize,
    more: bool,
    loading: bool,
    error: Option<crate::i18n::Message>,
    scroll: PagedList,
    shared_anchors: crate::shared_cover::AnchorSet,
    lane: LatestRequest<(u64, Kind, usize)>,
    task: Option<Task<()>>,
    kind_transition: Option<Task<()>>,
    _account: Subscription,
    _providers: Task<()>,
    _covers: Task<()>,
}
impl EventEmitter<Navigate> for FavoritesView {}

impl FavoritesView {
    pub fn new(client: Arc<Client>, account: Entity<AccountView>, cx: &mut Context<Self>) -> Self {
        let account_sub = cx.subscribe(&account, |this, _, _: &crate::account::Changed, cx| {
            this.sync_account(cx);
        });
        let updates = client.updates.subscribe(crate::updates::COVERS);
        let covers = crate::updates::observe(updates, cx, |this, cx| {
            if this.active {
                cx.notify();
            }
        });
        let providers = client.updates.subscribe(crate::updates::PROVIDERS);
        let _ = providers.try_recv();
        let providers_task = crate::updates::observe(providers, cx, |this, cx| {
            this.reset();
            if this.active {
                this.load_more(cx);
            }
            cx.notify();
        });
        Self {
            client,
            account,
            active: false,
            user: None,
            kind: Kind::Playlist,
            selected_kind: Kind::Playlist,
            items: vec![],
            identities: HashSet::new(),
            offset: 0,
            more: true,
            loading: false,
            error: None,
            scroll: PagedList::default(),
            shared_anchors: crate::shared_cover::AnchorSet::default(),
            lane: LatestRequest::default(),
            task: None,
            kind_transition: None,
            _account: account_sub,
            _providers: providers_task,
            _covers: covers,
        }
    }
    pub fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active && !active {
            self.shared_anchors.advance_frame();
        }
        self.active = active;
        if active {
            self.scroll.invalidate_observation();
            self.sync_account(cx);
            if self.offset == 0 && self.error.is_none() {
                self.load_more(cx);
            }
        }
    }
    pub fn shared_anchor(&self, key: &str) -> crate::shared_cover::Anchor {
        self.shared_anchors.shared_anchor(key)
    }
    fn sync_account(&mut self, cx: &mut Context<Self>) {
        let user = self.account.read(cx).active_user_id();
        if user != self.user {
            self.user = user;
            self.reset();
            if self.active {
                self.load_more(cx);
            }
            cx.notify();
        }
    }
    fn reset(&mut self) {
        self.shared_anchors.advance_frame();
        self.lane.invalidate();
        self.items.clear();
        self.identities.clear();
        self.offset = 0;
        self.more = true;
        self.error = None;
        self.loading = false;
        self.scroll.reset();
    }
    pub fn select(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if kind != self.selected_kind {
            self.selected_kind = kind;
            if !self.active || cx.reduce_motion() {
                self.kind_transition = None;
                self.commit_kind(cx);
            } else {
                self.kind_transition = None;
                self.kind_transition = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(150))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.kind_transition = None;
                        if this.kind != this.selected_kind {
                            this.commit_kind(cx);
                            cx.notify();
                        }
                    });
                }));
            }
            cx.notify();
        }
    }
    fn commit_kind(&mut self, cx: &mut Context<Self>) {
        self.kind = self.selected_kind;
        self.reset();
        self.load_more(cx);
    }
    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(user) = self.user else {
            return;
        };
        if self.loading || !self.more {
            return;
        }
        self.loading = true;
        self.error = None;
        self.lane.replace((user, self.kind, self.offset));
        self.pump(cx);
        cx.notify();
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        let Some((generation, (user, kind, offset))) = self.lane.start() else {
            return;
        };
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            let result: Result<_, anyhow::Error> = async {
                let ticket = app
                    .ncm_catalog()
                    .favorites_page(user, kind, offset)
                    .map_err(anyhow::Error::from)?;
                ticket.result().await.map_err(anyhow::Error::from)
            }
            .await;
            result.map_err(|error| crate::i18n::error(&error))
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                if this.lane.finish(generation) {
                    this.loading = false;
                    this.scroll.invalidate_observation();
                    match result {
                        Ok(page) => {
                            this.offset += page.consumed;
                            this.more = page.more;
                            this.items
                                .extend(page.items.into_iter().filter(|collection| {
                                    this.identities.insert(collection.id.clone())
                                }));
                            if this.active && this.items.is_empty() && this.more {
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
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;
