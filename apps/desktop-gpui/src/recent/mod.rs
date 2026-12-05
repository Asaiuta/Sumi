mod data;
mod view;

use crate::{
    local_catalog::TrackPresentation as _,
    modal::FocusRestore,
    paged_list::PagedList,
    service_adapter::{Client, Command, state::Playback},
};
use data::Track;
use gpui_kit::{component::input::InputState, *};
use std::sync::Arc;

pub struct RecentView {
    row_actions: Entity<crate::list_actions::ListActions>,
    client: Arc<Client>,
    active: bool,
    tracks: Vec<Track>,
    visible: Arc<Vec<usize>>,
    index: Arc<crate::track_filter::SearchIndex>,
    filter: Entity<crate::track_filter::TrackFilter>,
    _filter: Subscription,
    current_row: Option<usize>,
    playback: Arc<Playback>,
    cover_revision: u64,
    likes_revision: u64,
    online_likes_revision: u64,
    pub(super) input: Entity<InputState>,
    scroll: PagedList,
    error: Option<crate::i18n::Message>,
    loading: bool,
    reload_pending: bool,
    clear_pending: bool,
    request: Option<Task<()>>,
    prepare: Option<Task<()>>,
    confirm: bool,
    confirm_focus: FocusHandle,
    restore_focus: FocusRestore,
    _input: Subscription,
    _changes: Task<()>,
    _visuals: Task<()>,
}

impl RecentView {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| crate::track_filter::TrackFilter::new(window, cx));
        let input = filter.read(cx).input.clone();
        let filter_sub = cx.subscribe(
            &filter,
            |this, filter, _: &crate::track_filter::Changed, cx| {
                this.visible = filter.read(cx).visible.clone();
                this.locate_current();
                if this.active {
                    cx.notify();
                }
            },
        );
        let input_changes = cx.subscribe(
            &filter,
            |this, _, _: &crate::track_filter::QueryChanged, cx| {
                this.scroll.reset();
                cx.notify();
            },
        );
        let changes = client.updates.subscribe(crate::updates::HISTORY);
        let changes_task = crate::updates::observe(changes, cx, |this, cx| {
            if this.active {
                this.reload(cx);
            }
        });
        let visuals = client
            .updates
            .subscribe(crate::updates::TRACK | crate::updates::COVERS | crate::updates::LIKES);
        let visuals_task = crate::updates::observe(visuals, cx, Self::sync_rows);
        Self {
            row_actions: cx.new(|cx| crate::list_actions::ListActions::new(client.clone(), cx)),
            client: client.clone(),
            active: false,
            tracks: vec![],
            visible: Arc::default(),
            index: Arc::default(),
            filter,
            _filter: filter_sub,
            current_row: None,
            playback: client.state.snapshot().playback.clone(),
            cover_revision: client.covers.revision(),
            likes_revision: client.likes.snapshot().revision,
            online_likes_revision: client.online_likes.snapshot().revision,
            input,
            scroll: PagedList::default(),
            error: None,
            loading: false,
            reload_pending: false,
            clear_pending: false,
            request: None,
            prepare: None,
            confirm: false,
            confirm_focus: cx.focus_handle(),
            restore_focus: FocusRestore::default(),
            _input: input_changes,
            _changes: changes_task,
            _visuals: visuals_task,
        }
    }
    pub fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if active {
            self.sync_rows(cx);
            self.reload(cx);
        }
    }
    fn sync_rows(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        let next = self.client.state.snapshot().playback.clone();
        let playback_changed = (self.playback.track_id != next.track_id
            || self.playback.media_id != next.media_id
            || self.playback.file_path != next.file_path)
            && self.visible.iter().any(|&index| {
                let track = &self.tracks[index];
                track.current(&self.playback) != track.current(&next)
            });
        self.playback = next;
        if playback_changed {
            self.locate_current();
        }
        let covers = self.client.covers.revision();
        let likes = self.client.likes.snapshot().revision;
        let online_likes = self.client.online_likes.snapshot().revision;
        let artwork_changed = std::mem::replace(&mut self.cover_revision, covers) != covers;
        let likes_changed = std::mem::replace(&mut self.likes_revision, likes) != likes;
        let online_likes_changed =
            std::mem::replace(&mut self.online_likes_revision, online_likes) != online_likes;
        let rows_changed = self.visible.iter().any(|&index| {
            let track = &self.tracks[index];
            (artwork_changed && track.artwork_key().is_some())
                || if track.track_id.is_some() {
                    online_likes_changed
                } else {
                    likes_changed && track.media_id.is_some()
                }
        });
        if playback_changed || rows_changed {
            cx.notify();
        }
    }
    fn locate_current(&mut self) {
        self.current_row = self
            .visible
            .iter()
            .position(|&i| self.tracks[i].current(&self.playback));
    }
    fn filter(&mut self, cx: &mut Context<Self>) {
        let sort = crate::track_sort::preference("history", true, cx);
        self.filter.update(cx, |filter, cx| {
            filter.configure_sorted(self.index.clone(), sort, cx)
        });
    }
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_pending = true;
        self.pump(cx);
    }
    // Reads and clears share one serial lane. A late read cannot restore cleared
    // rows, and an event refresh can never replace a pending user mutation.
    fn pump(&mut self, cx: &mut Context<Self>) {
        if self.request.is_some() || (!self.clear_pending && !self.reload_pending) {
            return;
        }
        let clear = std::mem::take(&mut self.clear_pending);
        self.reload_pending = false;
        self.loading = true;
        self.error = None;
        let app = self.client.services.clone();
        let snapshot = self.client.state.snapshot();
        let catalog = &snapshot.catalog;
        let library = Some((catalog.library.clone(), catalog.collections.clone()));
        let work = cx.background_executor().spawn(async move {
            let result: anyhow::Result<Vec<Track>> = async {
                if clear {
                    app.library().clear_history()?.result().await?;
                    return Ok(Vec::new());
                }
                let entries = app.library().recent_tracks(1000)?.result().await?;
                let mut tracks: Vec<Track> = entries.into_iter().map(Into::into).collect();
                if let Some((library, collections)) = library {
                    for track in &mut tracks {
                        track.quality = track
                            .media_id
                            .as_ref()
                            .and_then(|id| collections.media_indices.get(id))
                            .and_then(|&i| library.tracks[i].quality());
                    }
                }
                Ok(tracks)
            }
            .await;
            result
                .map(|tracks: Vec<Track>| {
                    let index = crate::track_filter::SearchIndex::build(
                        tracks.iter().enumerate().map(|(i, t)| {
                            (
                                i,
                                [
                                    t.title(),
                                    t.artist.as_deref().unwrap_or_default(),
                                    t.album.as_deref().unwrap_or_default(),
                                ],
                            )
                        }),
                    )
                    .with_values(|i| crate::track_sort::Values {
                        identity: tracks[i].id.to_string(),
                        duration: tracks[i].duration_secs,
                        ..Default::default()
                    })
                    .all_words();
                    (tracks, Arc::new(index))
                })
                .map_err(|error| crate::i18n::error(&error))
        });
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.request = None;
                this.loading = false;
                match result {
                    Ok((tracks, index)) => {
                        this.tracks = tracks;
                        this.index = index;
                        this.visible = Arc::default();
                        this.current_row = None;
                        this.filter(cx);
                        if clear {
                            this.scroll.reset();
                            this.reload_pending = true;
                            this.client.updates.publish(crate::updates::HISTORY);
                        }
                    }
                    Err(error) => {
                        this.error = Some(error.clone());
                        if clear {
                            crate::feedback::show(
                                crate::i18n::error(&error)
                                    .context("recent.could_not_clear_playback_history", "error"),
                                true,
                                cx,
                            );
                        }
                    }
                }
                this.pump(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn play_row(
        &mut self,
        row: usize,
        scope: crate::preferences::PlayScope,
        cx: &mut Context<Self>,
    ) {
        if scope == crate::preferences::PlayScope::List {
            self.play(row, cx);
            return;
        }
        let Some(track) = self
            .visible
            .get(row)
            .and_then(|index| self.tracks.get(*index))
        else {
            return;
        };
        let Some(id) = track.track_id else {
            self.client.send(Command::PlaySourceNow(
                sumi_application::application::queue::QueueSource {
                    path: track.source_path.clone(),
                    source_key: None,
                },
            ));
            return;
        };
        if self.prepare.is_some() {
            return;
        }
        self.prepare = crate::online_playback::queue_task(
            self.client.clone(),
            vec![sumi_application::application::catalog::CatalogTrack::unresolved(id)],
            None,
            crate::online_playback::QueueAction::PlayNow,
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

    fn play(&mut self, start: usize, cx: &mut Context<Self>) {
        if self.prepare.is_some() {
            return;
        }
        let tracks: Vec<_> = self
            .visible
            .iter()
            .filter_map(|&i| self.tracks.get(i).cloned())
            .collect();
        if tracks.is_empty() {
            return;
        }
        let client = self.client.clone();
        let generation = client.begin_online_preparation();
        let work = cx.background_executor().spawn(async move {
            data::resolve(&client, &tracks, generation)
                .await
                .map_err(|e| crate::i18n::error(&e))
        });
        self.prepare = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.prepare = None;
                if this.client.online_preparation_current(generation) {
                    match result {
                        Ok(Some(paths)) => this.client.send(Command::PreparedOnline {
                            generation,
                            paths,
                            start,
                            append: false,
                        }),
                        Ok(None) => {}
                        Err(error) => crate::feedback::show(error, true, cx),
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;
