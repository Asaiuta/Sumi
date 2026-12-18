//! Auxiliary reads never occupy the ordered playback mutation worker.
use super::projection::fetch_playback_artwork;
use super::*;
use crate::service_adapter::state::Playback;
use std::{
    collections::HashSet,
    sync::Mutex,
    time::{Duration, Instant},
};
use sumi_application::application::assets::LyricsRequestControl;

use crate::updates::{ARTWORK, CATALOG, LYRICS, PLAYBACK, QUEUE, TRACK, Updates};
use sumi_application::app_database::QueueEntryRecord;

#[cfg(test)]
mod tests;

async fn wait_for_read(rx: &async_channel::Receiver<()>, retry: Option<Instant>) -> bool {
    match retry {
        Some(at) => tokio::select! {
            wake = rx.recv() => wake.is_ok(),
            _ = tokio::time::sleep_until(at.into()) => true,
        },
        None => rx.recv().await.is_ok(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SeekCompletion {
    pub request: u64,
    pub succeeded: bool,
}

#[derive(Default)]
struct Intent {
    playback: bool,
    library: bool,
    queue: bool,
    queue_full: bool,
    queue_revision: Option<u64>,
}

fn merge_queue_entries(
    current: &[Arc<QueueEntryRecord>],
    changed: Vec<QueueEntryRecord>,
) -> Arc<Vec<Arc<QueueEntryRecord>>> {
    let mut incoming = changed.into_iter().map(Arc::new).collect::<Vec<_>>();
    incoming.sort_unstable_by_key(|entry| (queue_order_index(entry), entry.entry_id));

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
            (queue_order_index(existing), existing.entry_id)
                < (queue_order_index(&entry), entry.entry_id)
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
        if (queue_order_index(existing), existing.entry_id)
            <= (queue_order_index(next), next.entry_id)
        {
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

fn queue_order_index(entry: &QueueEntryRecord) -> i64 {
    entry.shuffle_index.unwrap_or(entry.position_index)
}

fn same_queue_projection(left: &QueueEntryRecord, right: &QueueEntryRecord) -> bool {
    left.entry_id == right.entry_id
        && queue_order_index(left) == queue_order_index(right)
        && left.source == right.source
        && left.title == right.title
        && left.artist == right.artist
        && left.media_id == right.media_id
        && left.external_artwork_url == right.external_artwork_url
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

    fn has_artwork(&self, url: Option<&str>) -> bool {
        (self.cover && self.media.is_some()) || url.is_some()
    }
}

#[derive(Clone, Default)]
struct MetadataRequest {
    identity: TrackIdentity,
    generation: u64,
    artwork_url: Option<String>,
    artwork_revision: u64,
    lyrics: LyricsRequestControl,
    lyric_revision: u64,
    lyric_dirs: Arc<Vec<String>>,
    lyric_options: sumi_application::application::assets::LyricResolutionOptions,
    lyric_processing: crate::preferences::LyricProcessing,
    lyric_filter: Arc<crate::lyric_content::Filter>,
}
impl MetadataRequest {
    fn replace(&mut self, identity: TrackIdentity) {
        self.identity = identity;
        self.generation += 1;
        self.invalidate_lyrics();
    }
    fn replace_artwork_url(&mut self, artwork_url: Option<String>) {
        self.artwork_url = artwork_url;
        self.artwork_revision += 1;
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
    wake: Sender<()>,
    lyrics_wake: Sender<()>,
    artwork_wake: Sender<()>,
    seek_completion: Mutex<Option<SeekCompletion>>,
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
    ) -> Self {
        let Snapshots {
            state,
            queue_revision,
        } = snapshots;
        let (wake, rx) = async_channel::bounded(1);
        let (lyrics_wake, lyric_rx) = async_channel::bounded(1);
        let (artwork_wake, artwork_rx) = async_channel::bounded(1);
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
            seek_completion: Mutex::new(None),
        }));
        let closing = service.clone();
        workers.on_shutdown(move || closing.shutdown());
        let worker = service.clone();
        workers.spawn_task(async move { worker.run(rx).await });
        let worker = service.clone();
        workers.spawn_task(async move { worker.lyrics(lyric_rx).await });
        let worker = service.clone();
        workers.spawn_task(async move { worker.artwork(artwork_rx).await });
        service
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
    pub fn seek_completed(&self, request: u64, succeeded: bool) {
        if let Ok(mut completion) = self.0.seek_completion.lock()
            && completion.is_none_or(|previous| request >= previous.request)
        {
            *completion = Some(SeekCompletion { request, succeeded });
        }
        self.0.updates.publish(PLAYBACK);
    }
    pub fn seek_completion(&self) -> Option<SeekCompletion> {
        self.0.seek_completion.lock().ok().and_then(|value| *value)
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
        self.0.covers.invalidate_local();
        self.metadata_changed(true);
    }
    pub fn lyric_resolution_changed(
        &self,
        options: sumi_application::application::assets::LyricResolutionOptions,
    ) {
        let Ok(mut track) = self.0.track.lock() else {
            return;
        };
        if self.stopped() || track.lyric_options == options {
            return;
        }
        track.lyric_options = options;
        track.invalidate_lyrics();
        self.clear_lyrics();
        drop(track);
        self.0.updates.publish(LYRICS);
        let _ = self.0.lyrics_wake.try_send(());
    }
    pub fn lyric_processing_changed(&self, options: crate::preferences::LyricProcessing) {
        let Ok(mut track) = self.0.track.lock() else {
            return;
        };
        if self.stopped() || track.lyric_processing == options {
            return;
        }
        track.lyric_processing = options;
        track.invalidate_lyrics();
        drop(track);
        let _ = self.0.lyrics_wake.try_send(());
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

    pub(super) fn set_lyric_filter(&self, filter: crate::lyric_content::Filter) {
        if let Ok(mut track) = self.0.track.lock() {
            track.lyric_filter = Arc::new(filter);
        }
        let _ = self.0.lyrics_wake.try_send(());
    }
    fn metadata_changed(&self, force: bool) {
        let (lyrics_changed, artwork_changed, cursor_changed) = {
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
                let identity_changed = force || track.identity != key;
                let artwork_url = playback.external_artwork_url.clone();
                let artwork_changed = identity_changed || track.artwork_url != artwork_url;
                if identity_changed || artwork_changed {
                    // Publish the empty new-track snapshots before any slow read finishes.
                    let cleared = self
                        .0
                        .state
                        .update_track_if(
                            |playback| {
                                TrackIdentity::read(playback) == key
                                    && playback.external_artwork_url == artwork_url
                            },
                            |lyrics, art| {
                                if identity_changed {
                                    lyrics.track = key.path.clone();
                                    lyrics.lines = Arc::default();
                                    lyrics.format = None;
                                    lyrics.source = None;
                                    lyrics.error = None;
                                    lyrics.revision += 1;
                                }
                                art.media_id = key.media.clone();
                                art.bytes = Arc::default();
                                art.pending = key.has_artwork(artwork_url.as_deref());
                                art.revision += 1;
                            },
                        )
                        .is_some();
                    if cleared {
                        if identity_changed {
                            track.replace(key);
                        }
                        if artwork_changed {
                            track.replace_artwork_url(artwork_url);
                        }
                        (identity_changed, true, cursor_changed)
                    } else {
                        (false, false, cursor_changed)
                    }
                } else {
                    (false, false, cursor_changed)
                }
            } else {
                (false, false, false)
            }
        };
        self.0.updates.publish(
            PLAYBACK
                | if lyrics_changed { TRACK | LYRICS } else { 0 }
                | if artwork_changed { ARTWORK } else { 0 }
                | if cursor_changed { QUEUE } else { 0 },
        );
        if artwork_changed {
            let _ = self.0.artwork_wake.try_send(());
        }
        if lyrics_changed {
            let _ = self.0.lyrics_wake.try_send(());
        }
    }
    fn stopped(&self) -> bool {
        self.0.stop.load(Ordering::Acquire)
    }

    async fn read_queue(&self, full: bool, requested_revision: Option<u64>) {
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
        let Ok(ticket) = queue.entries() else {
            return;
        };
        let Ok(entries) = ticket.result().await else {
            return;
        };
        let entries = entries.into_iter().map(Arc::new).collect::<Vec<_>>();
        let current = &base.catalog.queue;
        let changed = base.queue_revision.is_none()
            || current.len() != entries.len()
            || current
                .iter()
                .zip(&entries)
                .any(|(old, new)| !same_queue_projection(old, new));
        let rows = changed.then(|| Arc::new(entries));
        self.publish_queue(&base, revision, rows);
    }

    fn publish_queue(
        &self,
        base: &state::Snapshot,
        revision: u64,
        rows: Option<Arc<Vec<Arc<QueueEntryRecord>>>>,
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

    async fn run(&self, rx: async_channel::Receiver<()>) {
        while rx.recv().await.is_ok() {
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
                self.read_library().await;
            }
            if self.stopped() {
                break;
            }
            if intent.playback {
                let result = match self.0.app.playback().snapshot() {
                    Ok(ticket) => ticket.result().await,
                    Err(error) => Err(error),
                };
                if self.stopped() {
                    break;
                }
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
                self.read_queue(intent.queue_full, intent.queue_revision)
                    .await;
            }
        }
    }

    async fn read_library(&self) {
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
        let result = match fetch_library(&self.0.app, known).await {
            Ok(Some(library)) => tokio::task::spawn_blocking(move || {
                let collections = Arc::new(Collections::build(&library));
                Some((library, collections))
            })
            .await
            .map_err(anyhow::Error::from),
            Ok(None) => Ok(None),
            Err(error) => Err(error),
        };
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
                self.0.covers.invalidate_local();
            }
            self.0.updates.publish(CATALOG);
        }
    }

    async fn lyrics(&self, rx: async_channel::Receiver<()>) {
        let mut retry: Option<Instant> = None;
        let mut loaded_lyrics = None;
        let mut source = None;
        let mut published_filter = None;
        let mut need_lyrics = true;
        loop {
            if !wait_for_read(&rx, retry).await || self.stopped() {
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
                lyric_options,
                lyric_processing,
                lyric_filter,
                ..
            } = request;
            if self.stopped() {
                break;
            }
            if control.is_cancelled() {
                continue;
            }
            if loaded_lyrics != Some(lyric_revision) {
                loaded_lyrics = Some(lyric_revision);
                source = None;
                published_filter = None;
                need_lyrics = key.path.is_some();
            }
            retry = None;
            if need_lyrics {
                match fetch_lyrics(
                    &self.0.app,
                    lyric_dirs.as_ref().clone(),
                    lyric_options,
                    lyric_processing,
                    control,
                    |value| {
                        let playback = self.0.state.snapshot().playback.clone();
                        let lines =
                            lyric_filter.apply(&value.lines, &playback.title, &playback.artist);
                        if self.publish_current(
                            &key,
                            generation,
                            Some(lyric_revision),
                            Some(&lyric_filter),
                            |lyrics, _| {
                                lyrics.lines = lines;
                                lyrics.format = value.format;
                                lyrics.source = value.source;
                                lyrics.error = None;
                                lyrics.revision += 1;
                                self.0.updates.publish(LYRICS);
                            },
                        ) {
                            published_filter = Some(lyric_filter.clone());
                        }
                    },
                )
                .await
                {
                    Ok(value) => {
                        source = Some(value);
                        need_lyrics = false;
                    }
                    Err(error) => {
                        need_lyrics = !matches!(
                            error.downcast_ref::<AppError>(),
                            Some(AppError::InvalidInput(_))
                        );
                        if !self.publish_current(
                            &key,
                            generation,
                            Some(lyric_revision),
                            None,
                            |lyrics, _| {
                                lyrics.error = Some(crate::i18n::error(&error));
                                lyrics.revision += 1;
                                self.0.updates.publish(LYRICS);
                            },
                        ) {
                            continue;
                        }
                    }
                }
            }
            if let Some(value) = &source
                && published_filter
                    .as_ref()
                    .is_none_or(|previous| !Arc::ptr_eq(previous, &lyric_filter))
            {
                let playback = self.0.state.snapshot().playback.clone();
                let lines = lyric_filter.apply(&value.lines, &playback.title, &playback.artist);
                if self.publish_current(
                    &key,
                    generation,
                    Some(lyric_revision),
                    Some(&lyric_filter),
                    |lyrics, _| {
                        lyrics.lines = lines;
                        lyrics.format = value.format;
                        lyrics.source = value.source.clone();
                        lyrics.error = None;
                        lyrics.revision += 1;
                        self.0.updates.publish(LYRICS);
                    },
                ) {
                    published_filter = Some(lyric_filter);
                }
            }
            if need_lyrics {
                retry = Some(Instant::now() + Duration::from_secs(5));
            }
        }
    }

    // Artwork must not wait for local/online lyric lookup or its cancellation.
    // Both lanes coalesce one wake and guard publication against stale requests.
    async fn artwork(&self, rx: async_channel::Receiver<()>) {
        let mut retry: Option<Instant> = None;
        let mut loaded_revision = None;
        let mut need_art = false;
        loop {
            if !wait_for_read(&rx, retry).await || self.stopped() {
                break;
            }
            let Ok(request) = self.0.track.lock().map(|track| track.clone()) else {
                break;
            };
            let key = request.identity;
            let artwork_url = request.artwork_url.clone();
            if loaded_revision != Some(request.artwork_revision) {
                loaded_revision = Some(request.artwork_revision);
                need_art = key.has_artwork(artwork_url.as_deref());
            }
            retry = None;
            if !need_art
                || !self.publish_artwork_current(
                    &key,
                    request.generation,
                    request.artwork_revision,
                    artwork_url.as_deref(),
                    |_| {},
                )
            {
                continue;
            }
            let result = fetch_playback_artwork(
                &self.0.app,
                key.media.as_deref(),
                artwork_url.as_deref(),
                key.cover,
            )
            .await;
            need_art = result.is_err();
            if !self.publish_artwork_current(
                &key,
                request.generation,
                request.artwork_revision,
                artwork_url.as_deref(),
                |art| {
                    if art.pending || result.is_ok() {
                        art.pending = false;
                        art.bytes = result.ok().flatten().unwrap_or_default();
                        art.revision += 1;
                        self.0.updates.publish(ARTWORK);
                    }
                },
            ) {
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
        filter: Option<&Arc<crate::lyric_content::Filter>>,
        publish: impl FnOnce(&mut super::Lyrics, &mut super::Artwork),
    ) -> bool {
        let Ok(track) = self.0.track.lock() else {
            return false;
        };
        if self.stopped()
            || track.generation != generation
            || filter.is_some_and(|filter| !Arc::ptr_eq(filter, &track.lyric_filter))
            || lyric_revision.is_some_and(|revision| {
                revision != track.lyric_revision || !track.lyrics.is_current()
            })
        {
            return false;
        }
        self.0
            .state
            .update_track_if(|playback| TrackIdentity::read(playback) == *key, publish)
            .is_some()
    }

    fn publish_artwork_current(
        &self,
        key: &TrackIdentity,
        generation: u64,
        artwork_revision: u64,
        artwork_url: Option<&str>,
        publish: impl FnOnce(&mut super::Artwork),
    ) -> bool {
        let Ok(track) = self.0.track.lock() else {
            return false;
        };
        if self.stopped()
            || track.generation != generation
            || track.artwork_revision != artwork_revision
            || track.artwork_url.as_deref() != artwork_url
        {
            return false;
        }
        self.0
            .state
            .update_track_if(
                |playback| {
                    TrackIdentity::read(playback) == *key
                        && playback.external_artwork_url.as_deref() == artwork_url
                },
                |_, artwork| publish(artwork),
            )
            .is_some()
    }
}
