//! Auxiliary reads never occupy the ordered playback mutation worker.
use super::*;
use std::time::Duration;

use crate::updates::{ARTWORK, CATALOG, LYRICS, PLAYBACK, TRACK, Updates};

#[cfg(test)]
mod tests;

#[derive(Default)]
struct Intent {
    playback: bool,
    library: bool,
    queue: bool,
    filter: Option<TrackFilter>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TrackIdentity {
    path: Option<String>,
    media: Option<String>,
    online: Option<lyne_app::TrackId>,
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
}
impl MetadataRequest {
    fn replace(&mut self, identity: TrackIdentity) {
        self.cancel.cancel();
        self.identity = identity;
        self.generation += 1;
        self.cancel = Cancellation::default();
    }
}

struct Shared {
    app: AppServices,
    playback: Arc<Mutex<Playback>>,
    catalog: Arc<Mutex<Catalog>>,
    lyrics: Arc<Mutex<Lyrics>>,
    artwork: Arc<Mutex<Artwork>>,
    covers: Arc<crate::cover_cache::CoverCache>,
    updates: Updates,
    stop: Arc<AtomicBool>,
    intent: Mutex<Intent>,
    track: Mutex<MetadataRequest>,
    wake: SyncSender<()>,
    metadata: SyncSender<()>,
}

pub(super) struct Snapshots {
    pub playback: Arc<Mutex<Playback>>,
    pub catalog: Arc<Mutex<Catalog>>,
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
            lyrics,
            artwork,
        } = snapshots;
        let (wake, rx) = mpsc::sync_channel(1);
        let (metadata, meta_rx) = mpsc::sync_channel(1);
        let service = Self(Arc::new(Shared {
            app,
            playback,
            catalog,
            lyrics,
            artwork,
            covers,
            updates,
            stop,
            intent: Mutex::new(Intent::default()),
            track: Mutex::new(MetadataRequest::default()),
            wake,
            metadata,
        }));
        let closing = service.clone();
        workers.on_shutdown(move || closing.shutdown());
        let worker = service.clone();
        workers.spawn("lyne-state-reads", move || worker.run(rx))?;
        let worker = service.clone();
        workers
            .spawn("lyne-track-reads", move || worker.metadata(meta_rx))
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
        }
        self.wake();
    }
    pub fn library(&self) {
        if let Ok(mut intent) = self.0.intent.lock() {
            intent.library = true;
        }
        self.wake();
    }
    pub fn filter(&self, query: TrackFilter) {
        if let Ok(mut intent) = self.0.intent.lock() {
            intent.filter = Some(query);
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
    fn metadata_changed(&self, force: bool) {
        let changed = if let (Ok(p), Ok(mut track)) = (self.0.playback.lock(), self.0.track.lock())
        {
            if self.stopped() {
                return;
            }
            let key = TrackIdentity::read(&p);
            if force || track.identity != key {
                // Publish the empty new-track snapshots before any slow read finishes.
                if let Ok(mut lyrics) = self.0.lyrics.lock() {
                    lyrics.track = key.path.clone();
                    lyrics.lines = Arc::default();
                    lyrics.error = None;
                    lyrics.revision += 1;
                }
                if let Ok(mut art) = self.0.artwork.lock() {
                    art.media_id = key.media.clone();
                    art.bytes = Arc::default();
                    art.mime.clear();
                    art.revision += 1;
                }
                track.replace(key);
                true
            } else {
                false
            }
        } else {
            false
        };
        self.0
            .updates
            .publish(PLAYBACK | if changed { TRACK | LYRICS | ARTWORK } else { 0 });
        if changed {
            let _ = self.0.metadata.try_send(());
        }
    }
    fn stopped(&self) -> bool {
        self.0.stop.load(Ordering::Acquire)
    }

    fn run(&self, rx: mpsc::Receiver<()>) {
        let mut query = TrackFilter::default();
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
            if let Some(next) = intent.filter {
                query = next;
                self.publish_catalog(None, &mut query);
            }
            if intent.library {
                let known = self
                    .0
                    .catalog
                    .lock()
                    .map(|c| c.library.revision.clone())
                    .unwrap_or_default();
                let result = fetch_library(&self.0.app, known).map(|library| {
                    if let Some(library) = library {
                        self.publish_catalog(Some(library), &mut query);
                    }
                });
                if let Err(error) = result
                    && let Ok(mut c) = self.0.catalog.lock()
                {
                    c.error = Some(error.to_string());
                    c.loading = false;
                    c.revision += 1;
                    // An unchanged revision publishes nothing; a changed one
                    // is published by `publish_catalog`.
                    self.0.updates.publish(CATALOG);
                }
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
            if intent.queue
                && !self.stopped()
                && let Ok(entries) = self
                    .0
                    .app
                    .queue()
                    .entries()
                    .and_then(|ticket| ticket.blocking_result())
            {
                let entries: Vec<QueueEntry> = entries.into_iter().map(Into::into).collect();
                let previous = self
                    .0
                    .catalog
                    .lock()
                    .expect("catalog state poisoned")
                    .queue
                    .clone();
                if entries != *previous {
                    let mut c = self.0.catalog.lock().expect("catalog state poisoned");
                    c.queue = Arc::new(entries);
                    c.revision += 1;
                    drop(c);
                    self.0.updates.publish(CATALOG);
                }
            }
        }
    }

    fn publish_catalog(&self, incoming: Option<Library>, query: &mut TrackFilter) {
        let Some(old) = self.0.catalog.lock().ok().map(|c| c.library.clone()) else {
            return;
        };
        let changed = incoming
            .as_ref()
            .is_some_and(|l| l.revision != old.revision);
        let library = if changed {
            Arc::new(incoming.unwrap())
        } else {
            old
        };
        let collections = if changed {
            Arc::new(Collections::build(&library))
        } else {
            self.0
                .catalog
                .lock()
                .expect("catalog state poisoned")
                .collections
                .clone()
        };
        loop {
            if self.stopped() {
                return;
            }
            if let Ok(mut intent) = self.0.intent.lock()
                && let Some(next) = intent.filter.take()
            {
                *query = next;
            }
            let visible = Arc::new(query.indexed(&library, &collections.search));
            let Ok(intent) = self.0.intent.lock() else {
                return;
            };
            if intent.filter.is_some() {
                continue;
            }
            // Keep the intent guard until publication, making latest-wins atomic.
            if let Ok(mut c) = self.0.catalog.lock() {
                c.library = library;
                c.collections = collections;
                c.visible = visible;
                c.filter = query.clone();
                c.loading = false;
                c.error = None;
                c.revision += 1;
            }
            drop(intent);
            if changed {
                self.0.covers.invalidate();
            }
            self.0.updates.publish(CATALOG);
            return;
        }
    }

    fn metadata(&self, rx: mpsc::Receiver<()>) {
        let mut retry: Option<Instant> = None;
        let mut loaded_generation = None;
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
            } = request;
            if self.stopped() {
                break;
            }
            if cancel.is_cancelled() {
                continue;
            }
            if loaded_generation != Some(generation) {
                loaded_generation = Some(generation);
                need_lyrics = key.path.is_some();
                need_art = key.cover && key.media.is_some();
            }
            retry = None;
            if need_lyrics {
                let result = fetch_lyrics(&self.0.app, cancel).map(crate::lyric_content::prepare);
                need_lyrics = result.is_err();
                if !self.publish_current(&key, generation, || {
                    if let Ok(mut lyrics) = self.0.lyrics.lock() {
                        match result {
                            Ok(lines) => {
                                lyrics.lines = Arc::new(lines);
                                lyrics.error = None;
                            }
                            Err(error) => lyrics.error = Some(error.to_string()),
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
                if !self.publish_current(&key, generation, || {}) {
                    continue;
                }
                let result = fetch_artwork(&self.0.app, key.media.as_deref().unwrap_or_default());
                need_art = result.is_err();
                if !self.publish_current(&key, generation, || {
                    if let Ok(image) = result
                        && let Ok(mut art) = self.0.artwork.lock()
                    {
                        let (bytes, mime) = image.unwrap_or_default();
                        art.bytes = Arc::new(bytes);
                        art.mime = mime;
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
            || TrackIdentity::read(&playback) != *key
        {
            return false;
        }
        publish();
        true
    }
}
