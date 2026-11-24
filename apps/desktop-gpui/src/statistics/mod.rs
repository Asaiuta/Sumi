mod charts;
mod data;
mod library_summary;
mod overview;
mod panels;
mod rankings;
mod view;

use crate::{
    client::{Client, Command},
    latest_request::LatestRequest,
    model::Library,
    navigation::{Navigate, Route},
};
use gpui_kit::*;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RankingKind {
    Tracks,
    Albums,
    Artists,
}

impl RankingKind {
    const ALL: [Self; 3] = [Self::Tracks, Self::Albums, Self::Artists];

    const fn icon(self) -> &'static str {
        match self {
            Self::Tracks => "assets.library",
            Self::Albums => "account.albums",
            Self::Artists => "account.artists",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Tracks => crate::tr!("statistics.most_played_songs"),
            Self::Albums => crate::tr!("statistics.most_played_albums"),
            Self::Artists => crate::tr!("statistics.most_played_artists"),
        }
    }
}

pub struct StatisticsView {
    client: Arc<Client>,
    active: bool,
    library: Arc<Library>,
    summary: library_summary::LibrarySummary,
    derivations: LatestRequest<Arc<Library>>,
    derivation: Option<Task<()>>,
    snapshot: Option<data::Snapshot>,
    error: Option<crate::i18n::Message>,
    scroll: ScrollHandle,
    requests: LatestRequest<()>,
    task: Option<Task<()>>,
    _updates: Task<()>,
    _history: Task<()>,
}
impl EventEmitter<Navigate> for StatisticsView {}
impl StatisticsView {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        let updates = client
            .updates
            .subscribe(crate::updates::CATALOG | crate::updates::COVERS);
        let task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        if this.active {
                            this.sync_library(cx);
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
                            this.requests.replace(());
                            this.load(cx);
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
            summary: Default::default(),
            derivations: Default::default(),
            derivation: None,
            snapshot: None,
            error: None,
            scroll: ScrollHandle::new(),
            requests: LatestRequest::default(),
            task: None,
            _updates: task,
            _history: history_task,
        }
    }
    fn sync_library(&mut self, cx: &mut Context<Self>) {
        let library = self.client.catalog.lock().ok().map(|c| c.library.clone());
        if let Some(library) = library.filter(|v| !Arc::ptr_eq(v, &self.library)) {
            self.library = library.clone();
            self.summary = Default::default();
            self.derivations.replace(library);
            self.derive(cx);
        }
    }
    fn derive(&mut self, cx: &mut Context<Self>) {
        let Some((generation, library)) = self.derivations.start() else {
            return;
        };
        let work = cx
            .background_executor()
            .spawn(async move { library_summary::LibrarySummary::derive(&library) });
        self.derivation = Some(cx.spawn(async move |this, cx| {
            let summary = work.await;
            let _ = this.update(cx, |this, cx| {
                this.derivation = None;
                if this.derivations.finish(generation) {
                    this.summary = summary;
                    cx.notify();
                }
                this.derive(cx);
            });
        }));
    }
    pub fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        if !active && !self.active {
            return;
        }
        self.active = active;
        if active {
            self.sync_library(cx);
            self.requests.replace(());
            self.load(cx);
        } else {
            self.derivations.invalidate();
            self.library = Arc::default();
            self.summary = Default::default();
        }
    }
    fn load(&mut self, cx: &mut Context<Self>) {
        let Some((generation, ())) = self.requests.start() else {
            return;
        };
        let app = self.client.services.clone();
        let work = cx
            .background_executor()
            .spawn(async move { data::load(&app).await.map_err(|e| crate::i18n::error(&e)) });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                if this.requests.finish(generation) {
                    match result {
                        Ok(snapshot) => {
                            this.snapshot = Some(snapshot);
                            this.error = None;
                        }
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                }
                this.load(cx);
            });
        }));
    }
    fn open_rank(&self, kind: RankingKind, index: usize, cx: &mut Context<Self>) {
        match kind {
            RankingKind::Tracks => {
                if let Some(song) = self
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.top_tracks.get(index))
                {
                    if let Some(id) = song.track_id {
                        self.client.play_online(id);
                    } else {
                        self.client.send(Command::Load {
                            path: song.source_path.clone(),
                            source_key: None,
                        });
                    }
                }
            }
            RankingKind::Albums => {
                if let Some(group) = self
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.activity.albums.get(index))
                    .filter(|group| group.local)
                {
                    cx.emit(Navigate(Route::Album(group.name.clone())));
                }
            }
            RankingKind::Artists => {
                if let Some(group) = self
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.activity.artists.get(index))
                    .filter(|group| group.local)
                {
                    cx.emit(Navigate(Route::Artist(group.name.clone())));
                }
            }
        }
    }
}
