//! Auxiliary reads never occupy the ordered playback mutation worker.
use super::*;
use std::{collections::HashSet, time::Duration};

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
        let mut merged = current.to_vec();
        let entry = incoming.pop().unwrap();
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
    online: Option<sumi_app::TrackId>,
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
    cancel: Cancellation,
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
        self.cancel.cancel();
        self.lyric_revision += 1;
        self.cancel = Cancellation::default();
    }
}

#[derive(Default)]
struct QueueCursor {
    revision: u64,
    loaded: bool,
}

struct Shared {
    app: AppServices,
    playback: Arc<Mutex<Playback>>,
    catalog: Arc<Mutex<Catalog>>,
    queue_projection: Mutex<QueueCursor>,
    lyrics: Arc<Mutex<Lyrics>>,
    artwork: Arc<Mutex<Artwork>>,
    covers: Arc<crate::cover_cache::CoverCache>,
    updates: Updates,
    stop: Arc<AtomicBool>,
    intent: Mutex<Intent>,
    track: Mutex<MetadataRequest>,
    queue_cursor: Mutex<Option<i64>>,
    wake: SyncSender<()>,
    metadata: SyncSender<()>,
}

pub(super) struct Snapshots {
    pub playback: Arc<Mutex<Playback>>,
    pub catalog: Arc<Mutex<Catalog>>,
    pub queue_revision: u64,
    pub lyrics: Arc<Mutex<Lyrics>>,
    pub artwork: Arc<Mutex<Artwork>>,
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
            playback,
            catalog,
            queue_revision,
            lyrics,
            artwork,
        } = snapshots;
        let (wake, rx) = mpsc::sync_channel(1);
        let (metadata, meta_rx) = mpsc::sync_channel(1);
        let service = Self(Arc::new(Shared {
            app,
            playback,
            catalog,
            queue_projection: Mutex::new(QueueCursor {
                revision: queue_revision,
                loaded: false,
            }),
            lyrics,
            artwork,
            covers,
            updates,
            stop,
            intent: Mutex::new(Intent::default()),
            track: Mutex::new(MetadataRequest::default()),
            queue_cursor: Mutex::new(None),
            wake,
            metadata,
        }));
        let closing = service.clone();
        workers.on_shutdown(move || closing.shutdown());
        let worker = service.clone();
        workers.spawn("sumi-state-reads", move || worker.run(rx))?;
        let worker = service.clone();
        workers
            .spawn("sumi-track-reads", move || worker.metadata(meta_rx))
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
        self.wake();
        let _ = self.0.metadata.try_send(());
    }
    pub fn shutdown(&self) {
        self.0.stop.store(true, Ordering::Release);
        if let Ok(track) = self.0.track.lock() {
            track.cancel.cancel();
        }
        self.wake_shutdown();
    }
    pub fn playback_changed(&self) {
        self.metadata_changed(false);
    }
    pub fn account_changed(&self) {
        self.metadata_changed(true);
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
        if let Ok(mut lyrics) = self.0.lyrics.lock() {
            lyrics.lines = Arc::default();
            lyrics.format = None;
            lyrics.source = None;
            lyrics.error = None;
            lyrics.revision += 1;
        }
        drop(track);
        self.0.updates.publish(LYRICS);
        let _ = self.0.metadata.try_send(());
    }
    fn metadata_changed(&self, force: bool) {
        let (changed, cursor_changed) =
            if let (Ok(p), Ok(mut track)) = (self.0.playback.lock(), self.0.track.lock()) {
                if self.stopped() {
                    return;
                }
                let cursor = p.current_queue_entry_id;
                let cursor_changed = if let Ok(mut previous) = self.0.queue_cursor.lock() {
                    let changed = *previous != cursor;
                    *previous = cursor;
                    changed
                } else {
                    false
                };
                let key = TrackIdentity::read(&p);
                if force || track.identity != key {
                    // Publish the empty new-track snapshots before any slow read finishes.
                    if let Ok(mut lyrics) = self.0.lyrics.lock() {
                        lyrics.track = key.path.clone();
                        lyrics.lines = Arc::default();
                        lyrics.format = None;
                        lyrics.source = None;
                        lyrics.error = None;
                        lyrics.revision += 1;
                    }
                    if let Ok(mut art) = self.0.artwork.lock() {
                        art.media_id = key.media.clone();
                        art.bytes = Arc::default();
                        art.revision += 1;
                    }
                    track.replace(key);
                    (true, cursor_changed)
                } else {
                    (false, cursor_changed)
                }
            } else {
                (false, false)
            };
        self.0.updates.publish(
            PLAYBACK
                | if changed { TRACK | LYRICS | ARTWORK } else { 0 }
                | if cursor_changed { QUEUE } else { 0 },
        );
        if changed {
            let _ = self.0.metadata.try_send(());
        }
    }
    fn stopped(&self) -> bool {
        self.0.stop.load(Ordering::Acquire)
    }

    fn apply_queue_delta(
        &self,
        from_revision: u64,
        revision: u64,
        entries: Vec<sumi_app::app_database::QueueEntryRecord>,
    ) -> bool {
        let Ok(mut cursor) = self.0.queue_projection.lock() else {
            return false;
        };
        if !cursor.loaded || cursor.revision != from_revision {
            return false;
        }
        let Ok(mut catalog) = self.0.catalog.lock() else {
            return false;
        };
        catalog.queue = merge_queue_entries(catalog.queue.as_slice(), entries);
        cursor.revision = revision;
        catalog.revision += 1;
        drop(catalog);
        drop(cursor);
        self.0.updates.publish(QUEUE);
        true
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
                let stamp = self
                    .0
                    .playback
                    .lock()
                    .expect("playback state poisoned")
                    .stamp();
                let result = self
                    .0
                    .app
                    .playback()
                    .snapshot()
                    .and_then(|ticket| ticket.blocking_result());
                if let Ok(snapshot) = result {
                    let changed = self
                        .0
                        .playback
                        .lock()
                        .expect("playback state poisoned")
                        .apply_snapshot_reply(
                            &snapshot,
                            &stamp,
                            crate::model::ReplyScope::Snapshot,
                            Instant::now(),
                        );
                    if changed {
                        self.playback_changed();
                    }
                }
            }
            if intent.queue && !self.stopped() {
                let (loaded, from_revision) = self
                    .0
                    .queue_projection
                    .lock()
                    .map(|cursor| (cursor.loaded, cursor.revision))
                    .unwrap_or_default();
                let queue = self.0.app.queue();
                let target_revision = intent
                    .queue_revision
                    .unwrap_or_else(|| queue.revision().unwrap_or(from_revision));
                if loaded
                    && target_revision > from_revision
                    && !intent.queue_full
                    && let Ok(Some(delta)) = queue.projection_delta(from_revision, target_revision)
                    && delta.from_revision == from_revision
                    && delta.revision == target_revision
                    && self.apply_queue_delta(from_revision, target_revision, delta.entries)
                {
                    continue;
                }
                if !loaded || target_revision > from_revision {
                    let Ok(entries) = queue.entries().and_then(|ticket| ticket.blocking_result())
                    else {
                        continue;
                    };
                    let entries = entries.into_iter().map(Arc::new).collect::<Vec<_>>();
                    let Ok(mut cursor) = self.0.queue_projection.lock() else {
                        continue;
                    };
                    if cursor.loaded && cursor.revision >= target_revision {
                        continue;
                    }
                    let Ok(mut catalog) = self.0.catalog.lock() else {
                        continue;
                    };
                    let changed = !cursor.loaded
                        || catalog.queue.len() != entries.len()
                        || catalog
                            .queue
                            .iter()
                            .zip(&entries)
                            .any(|(current, next)| !current.same_projection(next));
                    catalog.queue = Arc::new(entries);
                    cursor.revision = target_revision;
                    cursor.loaded = true;
                    if changed {
                        catalog.revision += 1;
                        drop(catalog);
                        drop(cursor);
                        self.0.updates.publish(QUEUE);
                    }
                }
            }
        }
    }

    fn read_library(&self) {
        let (known, retrying) = {
            let mut catalog = self.0.catalog.lock().expect("catalog state poisoned");
            let retrying = catalog.status.begin_retry();
            if retrying {
                catalog.revision += 1;
            }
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
        let mut catalog = self.0.catalog.lock().expect("catalog state poisoned");
        let new_snapshot = matches!(&result, Ok(Some(_)));
        let status_changed = match result {
            Ok(snapshot) => {
                if let Some((library, collections)) = snapshot {
                    catalog.library = library;
                    catalog.collections = collections;
                }
                catalog.status.accept()
            }
            Err(error) => catalog.status.fail(crate::i18n::error(&error)),
        };
        if new_snapshot || status_changed {
            catalog.revision += 1;
            drop(catalog);
            if new_snapshot {
                self.0.covers.invalidate();
            }
            self.0.updates.publish(CATALOG);
        }
    }

    fn metadata(&self, rx: mpsc::Receiver<()>) {
        let mut retry: Option<Instant> = None;
        let mut loaded_generation = None;
        let mut loaded_lyrics = None;
        let mut need_lyrics = true;
        let mut need_art = true;
        loop {
            let wake = match retry {
                Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            if matches!(wake, Err(mpsc::RecvTimeoutError::Disconnected)) || self.stopped() {
                break;
            }
            let Ok(request) = self.0.track.lock().map(|t| t.clone()) else {
                break;
            };
            let MetadataRequest {
                identity: key,
                generation,
                cancel,
                lyric_revision,
                lyric_dirs,
            } = request;
            if self.stopped() {
                break;
            }
            if cancel.is_cancelled() {
                continue;
            }
            if loaded_generation != Some(generation) {
                loaded_generation = Some(generation);
                need_art = key.cover && key.media.is_some();
            }
            if loaded_lyrics != Some(lyric_revision) {
                loaded_lyrics = Some(lyric_revision);
                need_lyrics = key.path.is_some();
            }
            retry = None;
            if need_lyrics {
                let result = fetch_lyrics(&self.0.app, lyric_dirs.as_ref().clone(), cancel);
                need_lyrics = result.as_ref().is_err_and(|error| {
                    !matches!(
                        error.downcast_ref::<AppError>(),
                        Some(AppError::InvalidInput(_))
                    )
                });
                if !self.publish_current(&key, generation, Some(lyric_revision), || {
                    if let Ok(mut lyrics) = self.0.lyrics.lock() {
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
                    }
                    self.0.updates.publish(LYRICS);
                }) {
                    continue;
                }
            }
            if need_art {
                // Revalidate before starting another potentially slow request.
                if !self.publish_current(&key, generation, None, || {}) {
                    continue;
                }
                let result = fetch_artwork(&self.0.app, key.media.as_deref().unwrap_or_default());
                need_art = result.is_err();
                if !self.publish_current(&key, generation, None, || {
                    if let Ok(image) = result
                        && let Ok(mut art) = self.0.artwork.lock()
                    {
                        art.bytes = image.unwrap_or_default();
                        art.revision += 1;
                        self.0.updates.publish(ARTWORK);
                    }
                }) {
                    continue;
                }
            }
            if need_lyrics || need_art {
                retry = Some(Instant::now() + Duration::from_secs(5));
            }
        }
    }

    fn publish_current(
        &self,
        key: &TrackIdentity,
        generation: u64,
        lyric_revision: Option<u64>,
        publish: impl FnOnce(),
    ) -> bool {
        // Same lock order as playback_changed. A state mutation cannot slip between
        // the identity check and snapshot publication, even before its wake arrives.
        let Ok(playback) = self.0.playback.lock() else {
            return false;
        };
        let Ok(track) = self.0.track.lock() else {
            return false;
        };
        if self.stopped()
            || track.generation != generation
            || lyric_revision.is_some_and(|revision| revision != track.lyric_revision)
            || TrackIdentity::read(&playback) != *key
        {
            return false;
        }
        publish();
        true
    }
}
