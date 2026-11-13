mod data;
mod view;

use crate::{
    client::{Client, Command},
    latest_request::LatestRequest,
    model::Library,
    navigation::Navigate,
};
use gpui_kit::*;
use rand::seq::SliceRandom;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub struct HomeView {
    client: Arc<Client>,
    active: bool,
    library: Arc<Library>,
    hero: Vec<usize>,
    summary: Option<data::Summary>,
    top: Vec<data::Track>,
    stats_error: Option<String>,
    stats_lane: LatestRequest<()>,
    stats_task: Option<Task<()>>,
    feed: data::Feed,
    feed_error: Option<String>,
    feed_loaded: Option<Instant>,
    feed_task: Option<Task<()>>,
    scroll: ScrollHandle,
    _updates: Task<()>,
    _history: Task<()>,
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
        let history = client.updates.subscribe(crate::updates::HISTORY);
        let history_task = cx.spawn(async move |this, cx| {
            while history.recv().await.is_ok() {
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
        Self {
            client,
            active: false,
            library: Arc::new(Library::default()),
            hero: vec![],
            summary: None,
            top: vec![],
            stats_error: None,
            stats_lane: LatestRequest::default(),
            stats_task: None,
            feed: data::Feed::default(),
            feed_error: None,
            feed_loaded: None,
            feed_task: None,
            scroll: ScrollHandle::new(),
            _updates: task,
            _history: history_task,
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
            self.load_feed(cx);
            cx.notify();
        } else {
            self.library = Arc::default();
            self.hero.clear();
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
    fn play_hero(&self, index: usize, append: bool) {
        let ids: Vec<_> = self
            .hero
            .iter()
            .filter_map(|i| self.library.tracks.get(*i))
            .map(|track| track.media_id.clone())
            .collect();
        if append {
            if !ids.is_empty() {
                self.client.send(Command::EnqueueMedia(ids));
            }
        } else if let Some(start) = ids.get(index).cloned() {
            self.client.send(Command::PlayLibrary { ids, start });
        }
    }
    fn play_top(&self, index: usize) {
        if let Some(track) = self.top.get(index) {
            self.client.send(if let Some(id) = track.ncm_song_id {
                Command::PlayOnline(id)
            } else {
                Command::Load {
                    path: track.source_path.clone(),
                    source_key: None,
                }
            });
        }
    }
    fn play_random(&self) {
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
        let work = cx
            .background_executor()
            .spawn(async move { data::listening(&app).await.map_err(|e| e.to_string()) });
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
    fn load_feed(&mut self, cx: &mut Context<Self>) {
        if self.feed_task.is_some()
            || self
                .feed_loaded
                .is_some_and(|at| at.elapsed() < Duration::from_secs(1800))
        {
            return;
        }
        let app = self.client.services.clone();
        let work = cx
            .background_executor()
            .spawn(async move { data::feed(&app).await.map_err(|e| e.to_string()) });
        self.feed_task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.feed_task = None;
                match result {
                    Ok(feed) => {
                        this.feed = feed;
                        this.feed_loaded = Some(Instant::now());
                        this.feed_error = None;
                    }
                    Err(error) => this.feed_error = Some(error),
                }
                cx.notify();
            });
        }));
    }
}
