mod data;
mod feed;
mod hero;
mod view;

use crate::{
    client::{Client, Command},
    latest_request::LatestRequest,
    model::Library,
    navigation::Navigate,
};
use gpui_kit::*;
use rand::seq::SliceRandom;
use std::sync::Arc;

pub struct HomeView {
    client: Arc<Client>,
    active: bool,
    library: Arc<Library>,
    hero: Vec<usize>,
    online_hero: Option<hero::OnlineHero>,
    hero_lane: LatestRequest<()>,
    hero_task: Option<Task<()>>,
    hero_action: Option<Task<()>>,
    summary: Option<sumi_app::app_database::ListeningSummary>,
    top: Vec<sumi_app::app_database::ListeningTopTrack>,
    stats_error: Option<crate::i18n::Message>,
    stats_lane: LatestRequest<()>,
    stats_task: Option<Task<()>>,
    feed: feed::FeedState,
    account_revision: Option<u64>,
    feed_task: Option<Task<()>>,
    scroll: ScrollHandle,
    _updates: Task<()>,
    _summary_updates: Task<()>,
    _accounts: Task<()>,
}
impl EventEmitter<Navigate> for HomeView {}

impl HomeView {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        let updates = client
            .updates
            .subscribe(crate::updates::CATALOG | crate::updates::COVERS);
        let task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        if this.active {
                            this.sync_library();
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let summary_updates = client
            .updates
            .subscribe(crate::updates::HISTORY | crate::updates::LIKES);
        let summary_updates_task = cx.spawn(async move |this, cx| {
            while summary_updates.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        if this.active {
                            this.stats_lane.replace(());
                            this.load_stats(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let accounts = client.updates.subscribe(crate::updates::ACCOUNTS);
        let accounts_task = cx.spawn(async move |this, cx| {
            while accounts.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        this.sync_account();
                        this.load_feed(cx);
                        this.load_hero(cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            client,
            active: false,
            library: Arc::new(Library::default()),
            hero: vec![],
            online_hero: None,
            hero_lane: Default::default(),
            hero_task: None,
            hero_action: None,
            summary: None,
            top: vec![],
            stats_error: None,
            stats_lane: LatestRequest::default(),
            stats_task: None,
            feed: feed::FeedState::default(),
            account_revision: None,
            feed_task: None,
            scroll: ScrollHandle::new(),
            _updates: task,
            _summary_updates: summary_updates_task,
            _accounts: accounts_task,
        }
    }
    pub fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        if !active && !self.active {
            return;
        }
        self.active = active;
        if active {
            if !self.sync_library() {
                self.shuffle();
            }
            self.stats_lane.replace(());
            self.load_stats(cx);
            self.sync_account();
            self.hero_lane.replace(());
            self.load_hero(cx);
            self.feed.activate();
            self.load_feed(cx);
            cx.notify();
        } else {
            self.library = Arc::default();
            self.hero.clear();
            self.online_hero = None;
            self.hero_lane.invalidate();
            self.feed.deactivate();
        }
    }
    fn sync_library(&mut self) -> bool {
        let library = self.client.catalog.lock().ok().map(|c| c.library.clone());
        if let Some(library) = library
            && !Arc::ptr_eq(&library, &self.library)
        {
            self.library = library;
            self.shuffle();
            return true;
        }
        false
    }
    fn shuffle(&mut self) {
        let count = self.library.tracks.len();
        self.hero = rand::seq::index::sample(&mut rand::thread_rng(), count, count.min(50))
            .into_iter()
            .collect();
    }
    fn play_hero(&mut self, index: usize, append: bool, cx: &mut Context<Self>) {
        if self.online_hero.is_some() {
            self.play_online_hero(index, append, cx);
            return;
        }
        let ids: Vec<_> = self
            .hero
            .iter()
            .filter_map(|i| self.library.tracks.get(*i))
            .map(|track| track.media_id.clone())
            .collect();
        if append {
            if !ids.is_empty() {
                self.client.send(Command::EnqueueNextMedia(ids));
            }
        } else if let Some(start) = ids.get(index).cloned() {
            self.client.send(Command::PlayLibrary { ids, start });
        }
    }
    fn play_top(&self, index: usize) {
        if let Some(track) = self.top.get(index) {
            if let Some(id) = track.track_id {
                self.client.play_online(id);
            } else {
                self.client.send(Command::Load {
                    path: track.source_path.clone(),
                    source_key: None,
                });
            }
        }
    }
    fn play_random(&self) {
        let likes = self.client.online_likes.snapshot();
        let total = self.library.tracks.len() + likes.ordered.len();
        if total == 0 {
            return;
        }
        let index = rand::random::<usize>() % total;
        if let Some(id) = index
            .checked_sub(self.library.tracks.len())
            .and_then(|i| likes.ordered.get(i))
        {
            self.client.play_online(*id);
            return;
        }
        if let Some(track) = self.library.tracks.choose(&mut rand::thread_rng()) {
            self.client.send(Command::PlayLibrary {
                ids: vec![track.media_id.clone()],
                start: track.media_id.clone(),
            });
        }
    }
    fn load_stats(&mut self, cx: &mut Context<Self>) {
        let Some((generation, ())) = self.stats_lane.start() else {
            return;
        };
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            data::listening(&app)
                .await
                .map_err(|e| crate::i18n::error(&e))
        });
        self.stats_task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.stats_task = None;
                if this.stats_lane.finish(generation) {
                    match result {
                        Ok((summary, top)) => {
                            this.summary = Some(summary);
                            this.top = top;
                            this.stats_error = None;
                        }
                        Err(error) => this.stats_error = Some(error),
                    }
                    cx.notify();
                }
                this.load_stats(cx);
            });
        }));
    }
    fn sync_account(&mut self) {
        // Read only the coalesced domain revision; no account/database I/O on UI.
        let revision = self
            .client
            .services
            .subscribe()
            .ok()
            .map(|s| s.initial.accounts);
        if revision != self.account_revision {
            self.account_revision = revision;
            self.feed.account_changed(self.active);
            self.online_hero = None;
            self.hero_lane.invalidate();
            if self.active {
                self.hero_lane.replace(());
            }
        }
    }
    fn load_feed(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        let Some(generation) = self.feed.start() else {
            return;
        };
        let app = self.client.services.clone();
        let work = cx
            .background_executor()
            .spawn(async move { data::feed(&app).await.map_err(|e| crate::i18n::error(&e)) });
        self.feed_task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.feed_task = None;
                this.sync_account();
                if this.feed.finish(generation, result) {
                    cx.notify();
                }
                this.load_feed(cx);
            });
        }));
    }
}
