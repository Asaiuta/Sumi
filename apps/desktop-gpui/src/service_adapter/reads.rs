//! Auxiliary reads never occupy the ordered playback mutation worker.
use super::*;
use crate::model::Playback;
use std::{
    collections::HashSet,
    sync::Mutex,
    time::{Duration, Instant},
};
use sumi_application::application::assets::LyricsRequestControl;

use crate::model::QueueEntryPresentation;
use crate::updates::{ARTWORK, CATALOG, LYRICS, PLAYBACK, QUEUE, TRACK, Updates};

#[cfg(test)]
mod tests;

#[derive(Default)]
struct Intent {
    playback: bool,
    library: bool,
    queue: bool,
    queue_full: bool,
    queue_revision: Option<u64>,
}

fn merge_queue_entries(
    current: &[Arc<QueueEntry>],
    changed: Vec<QueueEntry>,
) -> Arc<Vec<Arc<QueueEntry>>> {
    let mut incoming = changed.into_iter().map(Arc::new).collect::<Vec<_>>();
    incoming.sort_unstable_by_key(|entry| (entry.order_index(), entry.entry_id));

    if incoming.len() == 1 {
        let entry = incoming.remove(0);
        let mut merged = current.to_vec();
        if let Some(index) = merged
            .iter()
            .position(|existing| existing.entry_id == entry.entry_id)
        {
            merged.remove(index);
        }
        let index = merged.partition_point(|existing| {
            (existing.order_index(), existing.entry_id) < (entry.order_index(), entry.entry_id)
        });
        merged.insert(index, entry);
        return Arc::new(merged);
    }

    let changed_ids = incoming
        .iter()
        .map(|entry| entry.entry_id)
        .collect::<HashSet<_>>();
    let retained = current
        .iter()
        .filter(|entry| !changed_ids.contains(&entry.entry_id))
        .cloned()
        .collect::<Vec<_>>();
    let mut merged = Vec::with_capacity(retained.len() + incoming.len());
    let (mut current_index, mut changed_index) = (0, 0);
    while current_index < retained.len() && changed_index < incoming.len() {
        let existing = &retained[current_index];
        let next = &incoming[changed_index];
        if (existing.order_index(), existing.entry_id) <= (next.order_index(), next.entry_id) {
            merged.push(Arc::clone(existing));
            current_index += 1;
        } else {
            merged.push(Arc::clone(next));
            changed_index += 1;
        }
    }
    merged.extend(retained.into_iter().skip(current_index));
    merged.extend(incoming.into_iter().skip(changed_index));
    Arc::new(merged)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TrackIdentity {
    path: Option<String>,
    media: Option<String>,
    online: Option<sumi_application::TrackId>,
    cover: bool,
}
impl TrackIdentity {
    fn read(p: &Playback) -> Self {
        Self {
            path: p.file_path.clone(),
            media: p.media_id.clone(),
            online: p.track_id,
            cover: p.has_cover_art,
        }
    }
}

#[derive(Clone, Default)]
struct MetadataRequest {
    identity: TrackIdentity,
    generation: u64,
    lyrics: LyricsRequestControl,
    lyric_revision: u64,
    lyric_dirs: Arc<Vec<String>>,
}
impl MetadataRequest {
    fn replace(&mut self, identity: TrackIdentity) {
        self.identity = identity;
        self.generation += 1;
        self.invalidate_lyrics();
    }
    fn invalidate_lyrics(&mut self) {
        self.lyrics.cancel();
        self.lyric_revision += 1;
        self.lyrics = LyricsRequestControl::default();
    }
}

struct Shared {
    app: AppServices,
    state: state::State,
    initial_queue_revision: u64,
    covers: Arc<crate::cover_cache::CoverCache>,
    updates: Updates,
    stop: Arc<AtomicBool>,
    intent: Mutex<Intent>,
    track: Mutex<MetadataRequest>,
    queue_cursor: Mutex<Option<i64>>,
    wake: SyncSender<()>,
    lyrics_wake: SyncSender<()>,
    artwork_wake: SyncSender<()>,
}

pub(super) struct Snapshots {
    pub state: state::State,
    pub queue_revision: u64,
}

#[derive(Clone)]
pub(super) struct ReadService(Arc<Shared>);
impl ReadService {
    pub fn start(
        app: AppServices,
        workers: &crate::workers::Workers,
        snapshots: Snapshots,
        covers: Arc<crate::cover_cache::CoverCache>,
        updates: Updates,
        stop: Arc<AtomicBool>,
    ) -> Result<Self> {
        let Snapshots {
            state,
            queue_revision,
        } = snapshots;
        let (wake, rx) = mpsc::sync_channel(1);
        let (lyrics_wake, lyric_rx) = mpsc::sync_channel(1);
        let (artwork_wake, artwork_rx) = mpsc::sync_channel(1);
        let service = Self(Arc::new(Shared {
            app,
            state,
            initial_queue_revision: queue_revision,
            covers,
            updates,
            stop,
            intent: Mutex::new(Intent::default()),
            track: Mutex::new(MetadataRequest::default()),
            queue_cursor: Mutex::new(None),
            wake,
            lyrics_wake,
            artwork_wake,
        }));
        let closing = service.clone();
        workers.on_shutdown(move || closing.shutdown());
        let worker = service.clone();
        workers.spawn("sumi-state-reads", move || worker.run(rx))?;
        let worker = service.clone();
        workers
            .spawn("sumi-lyric-reads", move || worker.lyrics(lyric_rx))
            .inspect_err(|_| service.shutdown())?;
        let worker = service.clone();
        workers
            .spawn("sumi-artwork-reads", move || worker.artwork(artwork_rx))
            .inspect_err(|_| service.shutdown())?;
        Ok(service)
    }
    pub fn refresh(&self) {
        if let Ok(mut intent) = self.0.intent.lock() {
            intent.playback = true;
        }
        self.wake();
    }
    fn wake(&self) {
        let _ = self.0.wake.try_send(());
    }
    pub fn queue(&self) {
        if let Ok(mut intent) = self.0.intent.lock() {
            intent.queue = true;
            intent.queue_full = true;
            intent.queue_revision = None;
        }
        self.wake();
    }
    pub fn queue_at_revision(&self, revision: u64) {
        if let Ok(mut intent) = self.0.intent.lock() {
            intent.queue = true;
            intent.queue_revision = Some(
                intent
                    .queue_revision
                    .map_or(revision, |current| current.max(revision)),
            );
        }
        self.wake();
    }
    pub fn library(&self) {
        if let Ok(mut intent) = self.0.intent.lock() {
            intent.library = true;
        }
        self.wake();
    }
    pub fn wake_shutdown(&self) {
        let _ = self.0.artwork_wake.try_send(());
        self.wake();
        let _ = self.0.lyrics_wake.try_send(());
    }
    pub fn shutdown(&self) {
        self.0.stop.store(true, Ordering::Release);
        if let Ok(track) = self.0.track.lock() {
            track.lyrics.cancel();
        }
        self.wake_shutdown();
    }
    pub fn playback_changed(&self) {
        self.metadata_changed(false);
    }
    pub fn account_changed(&self) {
        let Ok(mut track) = self.0.track.lock() else {
            return;
        };
        if self.stopped() || !track.lyrics.invalidate_account() {
            return;
        }
        track.invalidate_lyrics();
        self.clear_lyrics();
        drop(track);
        self.0.updates.publish(LYRICS);
        let _ = self.0.lyrics_wake.try_send(());
    }
    pub fn tags_changed(&self) {
        self.0.covers.invalidate();
        self.metadata_changed(true);
    }
    pub fn lyrics_changed(&self, directories: Option<Vec<String>>) {
        let Ok(mut track) = self.0.track.lock() else {
            return;
        };
        if self.stopped() {
            return;
        }
        if let Some(directories) = directories {
            if *track.lyric_dirs == directories {
                return;
            }
            track.lyric_dirs = Arc::new(directories);
        }
        track.invalidate_lyrics();
        self.clear_lyrics();
        drop(track);
        self.0.updates.publish(LYRICS);
        let _ = self.0.lyrics_wake.try_send(());
    }
    fn clear_lyrics(&self) {
        self.0.state.update_lyrics(|lyrics| {
            lyrics.lines = Arc::default();
            lyrics.format = None;
            lyrics.source = None;
            lyrics.error = None;
            lyrics.revision += 1;
        });
    }
    fn metadata_changed(&self, force: bool) {
        let (changed, cursor_changed) = {
            let playback = self.0.state.snapshot().playback.clone();
            if let Ok(mut track) = self.0.track.lock() {
                if self.stopped() {
                    return;
                }
                let cursor = playback.current_queue_entry_id;
                let cursor_changed = if let Ok(mut previous) = self.0.queue_cursor.lock() {
                    let changed = *previous != cursor;
                    *previous = cursor;
                    changed
                } else {
                    false
                };
                let key = TrackIdentity::read(&playback);
                if force || track.identity != key {
                    // Publish the empty new-track snapshots before any slow read finishes.
                    let cleared = self.0.state.update(|snapshot| {
                        if TrackIdentity::read(&snapshot.playback) != key {
                            return false;
                        }
                        let lyrics = Arc::make_mut(&mut snapshot.lyrics);
                        lyrics.track = key.path.clone();
                        lyrics.lines = Arc::default();
                        lyrics.format = None;
                        lyrics.source = None;
                        lyrics.error = None;
                        lyrics.revision += 1;
                        let art = Arc::make_mut(&mut snapshot.artwork);
                        art.media_id = key.media.clone();
                        art.bytes = Arc::default();
                        art.revision += 1;
                        true
                    });
                    if cleared {
                        track.replace(key);
                        (true, cursor_changed)
                    } else {
                        (false, cursor_changed)
                    }
                } else {
                    (false, cursor_changed)
                }
            } else {
                (false, false)
            }
        };
        self.0.updates.publish(
            PLAYBACK
                | if changed { TRACK | LYRICS | ARTWORK } else { 0 }
                | if cursor_changed { QUEUE } else { 0 },
        );
        if changed {
            let _ = self.0.artwork_wake.try_send(());
            let _ = self.0.lyrics_wake.try_send(());
        }
    }
    fn stopped(&self) -> bool {
        self.0.stop.load(Ordering::Acquire)
    }

    fn read_queue(&self, full: bool, requested_revision: Option<u64>) {
        let base = self.0.state.snapshot();
        let queue = self.0.app.queue();
        let target = requested_revision.unwrap_or_else(|| {
            queue
                .revision()
                .unwrap_or(base.queue_revision.unwrap_or(self.0.initial_queue_revision))
        });
        if !full && let Some(from) = base.queue_revision {
            if target <= from {
                return;
            }
            if let Ok(Some(delta)) = queue.projection_delta(from, target)
                && delta.from_revision == from
                && delta.revision == target
            {
                let rows = merge_queue_entries(base.catalog.queue.as_slice(), delta.entries);
                self.publish_queue(&base, target, Some(rows));
                return;
            }
        }

        // A full read may be newer than the event that woke us. Capture a lower
        // bound before querying; any later revision remains eligible for a read.
        let revision = queue.revision().map_or(target, |latest| latest.max(target));
        let Ok(entries) = queue.entries().and_then(|ticket| ticket.blocking_result()) else {
            return;
        };
        let entries = entries.into_iter().map(Arc::new).collect::<Vec<_>>();
        let current = &base.catalog.queue;
        let changed = base.queue_revision.is_none()
            || current.len() != entries.len()
            || current
                .iter()
                .zip(&entries)
                .any(|(old, new)| !old.same_projection(new));
        let rows = changed.then(|| Arc::new(entries));
        self.publish_queue(&base, revision, rows);
    }

    fn publish_queue(
        &self,
        base: &state::Snapshot,
        revision: u64,
        rows: Option<Arc<Vec<Arc<QueueEntry>>>>,
    ) {
        if self.stopped() {
            return;
        }
        let changed = rows.is_some();
        if !self.0.state.publish_queue(base, revision, rows) {
            // The merge was based on rows we no longer own. Start a new full
            // read instead of applying even a matching service delta to them.
            self.queue();
        } else if changed {
            self.0.updates.publish(QUEUE);
        }
    }

    fn run(&self, rx: mpsc::Receiver<()>) {
        while rx.recv().is_ok() {
            if self.stopped() {
                break;
            }
            let intent = self
                .0
                .intent
                .lock()
                .map(|mut i| std::mem::take(&mut *i))
                .unwrap_or_default();
            if intent.library {
                self.read_library();
            }
            if self.stopped() {
                break;
            }
            if intent.playback {
                let result = self
                    .0
                    .app
                    .playback()
                    .snapshot()
                    .and_then(|ticket| ticket.blocking_result());
                if let Ok(snapshot) = result {
                    let changed = self.0.state.update_playback(|playback| {
                        playback.apply_snapshot(&snapshot, Instant::now())
                    });
                    if changed {
                        self.playback_changed();
                    }
                }
            }
            if intent.queue && !self.stopped() {
                self.read_queue(intent.queue_full, intent.queue_revision);
            }
        }
    }

    fn read_library(&self) {
        let (known, retrying) = {
            let retrying = self.0.state.update_catalog(|catalog| {
                let retrying = catalog.status.begin_retry();
                if retrying {
                    catalog.revision += 1;
                }
                retrying
            });
            let catalog = self.0.state.snapshot().catalog.clone();
            (catalog.library.stats.revision.clone(), retrying)
        };
        if retrying {
            self.0.updates.publish(CATALOG);
        }
        let result = fetch_library(&self.0.app, known).map(|snapshot| {
            snapshot.map(|library| {
                let collections = Arc::new(Collections::build(&library));
                (library, collections)
            })
        });
        if self.stopped() {
            return;
        }
        let new_snapshot = matches!(&result, Ok(Some(_)));
        let status_changed = self.0.state.update_catalog(|catalog| {
            let changed = match result {
                Ok(snapshot) => {
                    if let Some((library, collections)) = snapshot {
                        catalog.library = library;
                        catalog.collections = collections;
                    }
                    catalog.status.accept()
                }
                Err(error) => catalog.status.fail(crate::i18n::error(&error)),
            };
            if new_snapshot || changed {
                catalog.revision += 1;
            }
            changed
        });
        if new_snapshot || status_changed {
            if new_snapshot {
                self.0.covers.invalidate();
            }
            self.0.updates.publish(CATALOG);
        }
    }

    fn lyrics(&self, rx: mpsc::Receiver<()>) {
        let mut retry: Option<Instant> = None;
        let mut loaded_lyrics = None;
        let mut need_lyrics = true;
        loop {
            let wake = match retry {
                Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            if matches!(wake, Err(mpsc::RecvTimeoutError::Disconnected)) || self.stopped() {
                break;
            }
            let Ok(request) = self.0.track.lock().map(|mut track| {
                if need_lyrics
                    && loaded_lyrics == Some(track.lyric_revision)
                    && !track.lyrics.is_cancelled()
                {
                    track.invalidate_lyrics();
                }
                track.clone()
            }) else {
                break;
            };
            let MetadataRequest {
                identity: key,
                generation,
                lyrics: control,
                lyric_revision,
                lyric_dirs,
            } = request;
            if self.stopped() {
                break;
            }
            if control.is_cancelled() {
                continue;
            }
            if loaded_lyrics != Some(lyric_revision) {
                loaded_lyrics = Some(lyric_revision);
                need_lyrics = key.path.is_some();
            }
            retry = None;
            if need_lyrics {
                let result = fetch_lyrics(&self.0.app, lyric_dirs.as_ref().clone(), control);
                need_lyrics = result.as_ref().is_err_and(|error| {
                    !matches!(
                        error.downcast_ref::<AppError>(),
                        Some(AppError::InvalidInput(_))
                    )
                });
                if !self.publish_current(&key, generation, Some(lyric_revision), |snapshot| {
                    let lyrics = Arc::make_mut(&mut snapshot.lyrics);
                    match result {
                        Ok(value) => {
                            lyrics.lines = value.lines;
                            lyrics.format = value.format;
                            lyrics.source = value.source;
                            lyrics.error = None;
                        }
                        Err(error) => lyrics.error = Some(crate::i18n::error(&error)),
                    }
                    lyrics.revision += 1;

                    self.0.updates.publish(LYRICS);
                }) {
                    continue;
                }
            }
            if need_lyrics {
                retry = Some(Instant::now() + Duration::from_secs(5));
            }
        }
    }

    // Artwork must not wait for local/online lyric lookup or its cancellation.
    // Both lanes coalesce one wake and share identity/generation publication guards.
    fn artwork(&self, rx: mpsc::Receiver<()>) {
        let mut retry: Option<Instant> = None;
        let mut loaded_generation = None;
        let mut need_art = false;
        loop {
            let wake = match retry {
                Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            if matches!(wake, Err(mpsc::RecvTimeoutError::Disconnected)) || self.stopped() {
                break;
            }
            let Ok(request) = self.0.track.lock().map(|track| track.clone()) else {
                break;
            };
            let key = request.identity;
            if loaded_generation != Some(request.generation) {
                loaded_generation = Some(request.generation);
                need_art = key.cover && key.media.is_some();
            }
            retry = None;
            if !need_art || !self.publish_current(&key, request.generation, None, |_| {}) {
                continue;
            }
            let result = fetch_artwork(&self.0.app, key.media.as_deref().unwrap_or_default());
            need_art = result.is_err();
            if !self.publish_current(&key, request.generation, None, |snapshot| {
                if let Ok(image) = result {
                    let art = Arc::make_mut(&mut snapshot.artwork);
                    art.bytes = image.unwrap_or_default();
                    art.revision += 1;
                    self.0.updates.publish(ARTWORK);
                }
            }) {
                continue;
            }
            if need_art {
                retry = Some(Instant::now() + Duration::from_secs(5));
            }
        }
    }

    fn publish_current(
        &self,
        key: &TrackIdentity,
        generation: u64,
        lyric_revision: Option<u64>,
        publish: impl FnOnce(&mut state::Snapshot),
    ) -> bool {
        let Ok(track) = self.0.track.lock() else {
            return false;
        };
        if self.stopped()
            || track.generation != generation
            || lyric_revision.is_some_and(|revision| {
                revision != track.lyric_revision || !track.lyrics.is_current()
            })
        {
            return false;
        }
        self.0.state.update(|snapshot| {
            if TrackIdentity::read(&snapshot.playback) != *key {
                return false;
            }
            publish(snapshot);
            true
        })
    }
}
