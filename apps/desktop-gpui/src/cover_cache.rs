//! Bounded, coalesced thumbnails shared by virtual lists. UI misses never wait on I/O.
use gpui_kit::{App, Context, ElementId, EntityId, RenderImage, Task, Window};
use std::future::Future;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use sumi_application::application::jobs::Cancellation;

const CAPACITY: usize = 128;
const PENDING: usize = 24;
const MAX_CONCURRENT_LOADS: usize = 6;
const MAX_EDGE: u32 = 320; // Preserve the existing maximum thumbnail resolution.
const RETRY_DELAY: Duration = Duration::from_secs(5);
const COVER_NAMESPACE: &str = "cover:";
const ARTIST_NAMESPACE: &str = "artist:";

fn pixel_edge(logical_edge: f32, scale: f32) -> u32 {
    // Small size changes share a slot; a larger consumer upgrades the same entry.
    ((logical_edge * scale).ceil() as u32)
        .clamp(1, MAX_EDGE)
        .div_ceil(64)
        * 64
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Load {
    Pending,
    Ready,
    Missing,
    Retry(Instant),
}

struct Entry {
    image: Option<Arc<RenderImage>>,
    touched: u64,
    request: u64,
    edge: u32,
    load: Load,
}

struct Reader {
    view: EntityId,
    wake: async_channel::Sender<()>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        let _ = self.wake.try_send(());
    }
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    readers: HashMap<String, Vec<Weak<Reader>>>,
    waiting_for_worker: HashSet<String>,
    waiting_for_cache: HashSet<String>,
    changed: HashSet<String>,
    clock: u64,
    revision: u64,
    retired: Vec<Arc<RenderImage>>,
}

fn is_remote_cache_id(id: &str) -> bool {
    let source = id
        .strip_prefix(COVER_NAMESPACE)
        .or_else(|| id.strip_prefix(ARTIST_NAMESPACE))
        .unwrap_or(id);
    source.starts_with("http://") || source.starts_with("https://")
}

impl State {
    fn invalidate_matching(&mut self, predicate: impl Fn(&str) -> bool) {
        let matched = self
            .entries
            .keys()
            .chain(self.waiting_for_worker.iter())
            .chain(self.waiting_for_cache.iter())
            .filter(|id| predicate(id))
            .cloned()
            .collect::<HashSet<_>>();
        for id in &matched {
            if let Some(mut entry) = self.entries.remove(id) {
                self.retired.extend(entry.image.take());
            }
            self.changed.insert(id.clone());
        }
        self.waiting_for_worker.retain(|id| !predicate(id));
        self.waiting_for_cache.retain(|id| !predicate(id));
        if !matched.is_empty() {
            self.revision += 1;
        }
    }

    fn invalidate_artists(&mut self) {
        self.invalidate_matching(|id| id.starts_with(ARTIST_NAMESPACE));
    }

    fn trim_unused(&mut self) {
        self.readers.retain(|_, readers| {
            readers.retain(|reader| reader.strong_count() > 0);
            !readers.is_empty()
        });
        let unused: Vec<String> = self
            .entries
            .keys()
            .filter(|id| !self.readers.contains_key(*id))
            .cloned()
            .collect();
        for id in &unused {
            if let Some(mut entry) = self.entries.remove(id) {
                self.retired.extend(entry.image.take());
            }
            self.waiting_for_worker.remove(id);
            self.waiting_for_cache.remove(id);
        }
        if !unused.is_empty() {
            self.revision += 1;
        }
    }

    fn release_all(&mut self) {
        let entries = std::mem::take(&mut self.entries);
        let had_entries = !entries.is_empty();
        for (id, entry) in entries {
            self.changed.insert(id);
            self.retired.extend(entry.image);
        }
        self.waiting_for_worker.clear();
        self.waiting_for_cache.clear();
        if had_entries {
            self.revision += 1;
        }
    }

    fn expire_failures(&mut self, now: Instant) {
        let mut expired = false;
        self.entries.retain(|id, entry| {
            if matches!(entry.load, Load::Retry(at) if at <= now) {
                self.retired.extend(entry.image.take());
                self.changed.insert(id.clone());
                expired = true;
                false
            } else {
                true
            }
        });
        if expired {
            self.revision += 1;
        }
    }
    fn complete(
        &mut self,
        id: &str,
        request: u64,
        result: anyhow::Result<Option<Arc<RenderImage>>>,
        now: Instant,
    ) {
        if let Some(entry) = self
            .entries
            .get_mut(id)
            .filter(|entry| entry.request == request)
        {
            entry.load = match result {
                Ok(Some(image)) => {
                    self.retired.extend(entry.image.replace(image));
                    Load::Ready
                }
                Ok(None) => {
                    self.retired.extend(entry.image.take());
                    Load::Missing
                }
                Err(_) => Load::Retry(now + RETRY_DELAY),
            };
            if !matches!(entry.load, Load::Retry(_)) {
                self.changed.insert(id.to_owned());
            }
            self.revision += 1;
        }
    }

    fn eviction_candidate(&self) -> Option<&str> {
        self.entries
            .iter()
            .filter(|(id, _)| {
                !self
                    .readers
                    .get(*id)
                    .is_some_and(|readers| readers.iter().any(|reader| reader.strong_count() > 0))
            })
            .min_by_key(|(_, entry)| entry.touched)
            .map(|(id, _)| id.as_str())
    }

    fn take_changes(&mut self) -> (HashSet<EntityId>, Vec<Arc<RenderImage>>) {
        self.readers.retain(|_, readers| {
            readers.retain(|reader| reader.strong_count() > 0);
            !readers.is_empty()
        });
        self.waiting_for_cache
            .retain(|id| self.readers.contains_key(id));
        self.waiting_for_worker
            .retain(|id| self.readers.contains_key(id));
        if !self.waiting_for_cache.is_empty()
            && (self.entries.len() < CAPACITY || self.eviction_candidate().is_some())
        {
            self.changed.extend(self.waiting_for_cache.drain());
        }
        let views = self
            .changed
            .drain()
            .filter_map(|id| self.readers.get(&id))
            .flatten()
            .filter_map(|reader| reader.upgrade().map(|reader| reader.view))
            .collect();
        (views, std::mem::take(&mut self.retired))
    }
}

pub struct CoverCache {
    state: Arc<Mutex<State>>,
    sender: async_channel::Sender<(String, String, u64, u32)>,
    stop: Arc<AtomicBool>,
    cancellation: Cancellation,
    wake: async_channel::Sender<()>,
    notifications: async_channel::Receiver<()>,
}
impl CoverCache {
    pub fn new<F, Fut>(workers: &crate::workers::Workers, load: F) -> Self
    where
        F: Fn(String) -> Fut + Send + 'static,
        Fut: Future<Output = anyhow::Result<Option<Arc<[u8]>>>> + Send + 'static,
    {
        let state = Arc::new(Mutex::new(State::default()));
        let worker_state = state.clone();
        let (sender, receiver) = async_channel::bounded::<(String, String, u64, u32)>(PENDING);
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let cancellation = Cancellation::default();
        let worker_cancellation = cancellation.clone();
        let shutdown_cancellation = cancellation.clone();
        let (wake, notifications) = async_channel::bounded(1);
        let shutdown_stop = stop.clone();
        let shutdown_sender = sender.clone();
        let shutdown_wake = wake.clone();
        workers.on_shutdown(move || {
            shutdown_stop.store(true, Ordering::Release);
            shutdown_cancellation.cancel();
            shutdown_sender.close();
            shutdown_wake.close();
        });
        let worker_wake = wake.clone();
        workers.spawn_task(async move {
            let mut in_flight = tokio::task::JoinSet::new();
            enum Event {
                Cancel,
                RetryTick,
                Completed,
                Job(Option<(String, String, u64, u32)>),
            }
            while !cancelled.load(Ordering::Acquire) {
                let deadline = worker_state.lock().ok().and_then(|mut state| {
                    let revision = state.revision;
                    state.expire_failures(Instant::now());
                    if state.revision != revision {
                        let _ = worker_wake.try_send(());
                    }
                    state
                        .entries
                        .values()
                        .filter_map(|e| match e.load {
                            Load::Retry(at) => Some(at),
                            _ => None,
                        })
                        .min()
                });
                let event = tokio::select! {
                    biased;
                    _ = worker_cancellation.cancelled() => Event::Cancel,
                    _ = async {
                        match deadline {
                            Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
                            None => std::future::pending().await,
                        }
                    } => Event::RetryTick,
                    Some(_) = in_flight.join_next(), if !in_flight.is_empty() => Event::Completed,
                    job = receiver.recv(), if in_flight.len() < MAX_CONCURRENT_LOADS => Event::Job(job.ok()),
                };
                let (cache_id, source_id, request, edge) = match event {
                    Event::Cancel => break,
                    Event::RetryTick => {
                        if let Ok(mut state) = worker_state.lock() {
                            state.expire_failures(Instant::now());
                        }
                        let _ = worker_wake.try_send(());
                        continue;
                    }
                    Event::Completed => continue,
                    Event::Job(None) => {
                        if cancelled.load(Ordering::Acquire) {
                            break;
                        }
                        continue;
                    }
                    Event::Job(Some(job)) => job,
                };
                if let Ok(mut state) = worker_state.lock()
                    && !state.waiting_for_worker.is_empty()
                {
                    let waiting = std::mem::take(&mut state.waiting_for_worker);
                    state.changed.extend(waiting);
                    let _ = worker_wake.try_send(());
                }
                // Invalidation/eviction must skip queued work before network or decode.
                if cancelled.load(Ordering::Acquire)
                    || !worker_state.lock().is_ok_and(|s| {
                        s.entries
                            .get(&cache_id)
                            .is_some_and(|entry| entry.request == request)
                    })
                {
                    continue;
                }
                let load_future = load(source_id);
                let task_state = worker_state.clone();
                let task_stop = cancelled.clone();
                let task_cancellation = worker_cancellation.clone();
                let task_wake = worker_wake.clone();
                in_flight.spawn(async move {
                    let result = tokio::select! {
                        biased;
                        _ = task_cancellation.cancelled() => return,
                        result = load_future => result,
                    };
                    if task_stop.load(Ordering::Acquire)
                        || !task_state.lock().is_ok_and(|s| {
                            s.entries
                                .get(&cache_id)
                                .is_some_and(|entry| entry.request == request)
                        })
                    {
                        return;
                    }
                    let thumbnail = match result {
                        Ok(bytes) => tokio::task::spawn_blocking(move || {
                            bytes.map(|bytes| decode_thumbnail(&bytes, edge)).transpose()
                        })
                        .await
                        .map_err(anyhow::Error::from)
                        .and_then(|result| result),
                        Err(error) => Err(error),
                    };
                    if let Ok(mut state) = task_state.lock() {
                        state.complete(&cache_id, request, thumbnail, Instant::now());
                    }
                    let _ = task_wake.try_send(());
                });
            }
            in_flight.abort_all();
            while in_flight.join_next().await.is_some() {}
        });
        Self {
            state,
            sender,
            stop,
            cancellation,
            wake,
            notifications,
        }
    }
    pub fn request_shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        self.cancellation.cancel();
        self.wake.close();
        self.sender.close();
    }
    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn revision(&self) -> u64 {
        self.state.lock().map(|state| state.revision).unwrap_or(0)
    }
    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn is_ready(&self, id: &str) -> bool {
        let cover_id = format!("{COVER_NAMESPACE}{id}");
        let artist_id = format!("{ARTIST_NAMESPACE}{id}");
        self.state.lock().is_ok_and(|state| {
            [cover_id.as_str(), artist_id.as_str(), id]
                .into_iter()
                .any(|key| {
                    state
                        .entries
                        .get(key)
                        .is_some_and(|entry| entry.image.is_some())
                })
        })
    }
    #[cfg(test)]
    pub fn invalidate(&self) {
        if let Ok(mut state) = self.state.lock() {
            let entries = std::mem::take(&mut state.entries);
            for (id, entry) in entries {
                state.changed.insert(id);
                state.retired.extend(entry.image);
            }
            state.revision += 1;
        }
        let _ = self.wake.try_send(());
    }

    pub fn invalidate_artists(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.invalidate_artists();
        }
        let _ = self.wake.try_send(());
    }

    pub fn invalidate_local(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.invalidate_matching(|id| !is_remote_cache_id(id));
        }
        let _ = self.wake.try_send(());
    }

    pub fn invalidate_remote(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.invalidate_matching(is_remote_cache_id);
        }
        let _ = self.wake.try_send(());
    }

    /// Reclaims thumbnails with no live on-screen reader (e.g. when minimized).
    pub fn trim_unused(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.trim_unused();
        }
        let _ = self.wake.try_send(());
    }

    /// Drops all cached thumbnail rasters after the window stays hidden,
    /// marking subscribed views dirty so they reload from disk/cache on return.
    pub fn release_all_while_hidden(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.release_all();
        }
        let _ = self.wake.try_send(());
    }

    pub fn observe<T: 'static>(self: &Arc<Self>, window: &Window, cx: &Context<T>) -> Task<()> {
        let cache = self.clone();
        cx.spawn_in(window, async move |_, cx| {
            while cache.notifications.recv().await.is_ok() {
                if cx
                    .update(|window, cx| cache.publish_changes(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    fn publish_changes(&self, _window: &Window, cx: &mut App) {
        let (views, retired) = self
            .state
            .lock()
            .map(|mut state| state.take_changes())
            .unwrap_or_default();
        for view in views {
            cx.notify(view);
        }
        if !retired.is_empty() {
            // Defer on App rather than window.on_next_frame so textures retired
            // while hidden/minimized are released immediately instead of waiting for paint.
            cx.defer(move |cx| {
                for image in retired {
                    cx.drop_image(image, None);
                }
            });
        }
    }

    pub fn get_for(
        &self,
        id: &str,
        artist: bool,
        logical_edge: f32,
        window: &mut Window,
    ) -> Option<Arc<RenderImage>> {
        self.get_namespaced(
            if artist {
                ARTIST_NAMESPACE
            } else {
                COVER_NAMESPACE
            },
            id,
            logical_edge,
            window,
        )
    }

    pub fn get(
        &self,
        id: &str,
        logical_edge: f32,
        window: &mut Window,
    ) -> Option<Arc<RenderImage>> {
        self.get_for(id, false, logical_edge, window)
    }

    fn get_namespaced(
        &self,
        namespace: &str,
        source_id: &str,
        logical_edge: f32,
        window: &mut Window,
    ) -> Option<Arc<RenderImage>> {
        let view = window.current_view();
        let edge = pixel_edge(logical_edge, window.scale_factor());
        let cache_id = format!("{namespace}{source_id}");
        let key = ElementId::from((ElementId::from(("thumbnail", view)), cache_id.clone()));
        // Cached paint reuses this element state. A removed subtree releases its
        // interests with the frame, even when its route entity is retained.
        window.with_global_id(key, |key, window| {
            window.with_element_state(key, |reader: Option<Arc<Reader>>, _| {
                let reader = reader.unwrap_or_else(|| {
                    let reader = Arc::new(Reader {
                        view,
                        wake: self.wake.clone(),
                    });
                    if let Ok(mut state) = self.state.lock() {
                        state
                            .readers
                            .entry(cache_id.clone())
                            .or_default()
                            .push(Arc::downgrade(&reader));
                    }
                    reader
                });
                (self.get_pixels_scoped(&cache_id, source_id, edge), reader)
            })
        })
    }

    #[cfg(any(test, feature = "native-probe"))]
    pub(crate) fn get_pixels(&self, id: &str, edge: u32) -> Option<Arc<RenderImage>> {
        self.get_pixels_scoped(id, id, edge)
    }

    fn get_pixels_scoped(
        &self,
        cache_id: &str,
        source_id: &str,
        edge: u32,
    ) -> Option<Arc<RenderImage>> {
        let mut state = self.state.lock().ok()?;
        state.clock += 1;
        let touched = state.clock;
        if let Some(entry) = state.entries.get_mut(cache_id) {
            entry.touched = touched;
            if edge > entry.edge && matches!(entry.load, Load::Pending | Load::Ready) {
                if self
                    .sender
                    .try_send((cache_id.to_owned(), source_id.to_owned(), touched, edge))
                    .is_ok()
                {
                    entry.edge = edge;
                    entry.request = touched;
                    entry.load = Load::Pending;
                } else {
                    state.waiting_for_worker.insert(cache_id.to_owned());
                }
            }
            return state.entries[cache_id].image.clone();
        }
        let evict = if state.entries.len() >= CAPACITY {
            let Some(oldest) = state.eviction_candidate() else {
                state.waiting_for_cache.insert(cache_id.to_owned());
                return None;
            };
            Some(oldest.to_owned())
        } else {
            None
        };
        // Keep displayed entries resident. Waiting readers retry when either
        // the worker accepts another job or a rendered entry becomes unused.
        if self
            .sender
            .try_send((cache_id.to_owned(), source_id.to_owned(), touched, edge))
            .is_ok()
        {
            if let Some(oldest) = evict
                && let Some(image) = state.entries.remove(&oldest).and_then(|entry| entry.image)
            {
                state.retired.push(image);
                let _ = self.wake.try_send(());
            }
            state.entries.insert(
                cache_id.to_owned(),
                Entry {
                    image: None,
                    touched,
                    request: touched,
                    edge,
                    load: Load::Pending,
                },
            );
        } else {
            state.waiting_for_worker.insert(cache_id.to_owned());
        }
        None
    }
}

impl Drop for CoverCache {
    fn drop(&mut self) {
        self.request_shutdown();
    }
}

fn decode_thumbnail(bytes: &[u8], edge: u32) -> anyhow::Result<Arc<RenderImage>> {
    Ok(crate::image_decode::render_image(
        crate::image_decode::decode(bytes, edge)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Cursor, sync::mpsc, thread};

    #[test]
    fn cover_completion_only_notifies_live_readers_of_that_key() {
        let (wake, _) = async_channel::bounded(1);
        let reader = |id: u64| {
            Arc::new(Reader {
                view: id.into(),
                wake: wake.clone(),
            })
        };
        let first = reader(1);
        let unrelated = reader(2);
        let removed = reader(3);
        let mut state = State::default();
        state.readers.insert(
            "cover".into(),
            vec![Arc::downgrade(&first), Arc::downgrade(&removed)],
        );
        state
            .readers
            .insert("other".into(), vec![Arc::downgrade(&unrelated)]);
        state.entries.insert(
            "cover".into(),
            Entry {
                image: None,
                touched: 1,
                request: 1,
                edge: 64,
                load: Load::Pending,
            },
        );
        drop(removed);
        let image = crate::image_decode::render_image(image::RgbaImage::new(64, 64));
        state.complete("cover", 1, Ok(Some(image)), Instant::now());
        assert_eq!(state.take_changes().0, HashSet::from([first.view]));
        assert_eq!(state.eviction_candidate(), None);
        drop(first);
        assert_eq!(state.eviction_candidate(), Some("cover"));
    }

    #[test]
    fn artist_invalidation_keeps_general_thumbnails_and_original_load_keys() {
        let (sender, jobs) = async_channel::bounded(1);
        let (wake, notifications) = async_channel::bounded(1);
        let cache = CoverCache {
            state: Arc::new(Mutex::new(State::default())),
            sender,
            stop: Arc::new(AtomicBool::new(false)),
            cancellation: Cancellation::default(),
            wake,
            notifications,
        };
        assert!(
            cache
                .get_pixels_scoped(
                    "artist:https://images.example/artist.jpg",
                    "https://images.example/artist.jpg",
                    64,
                )
                .is_none()
        );
        let (cache_id, source_id, _, _) = jobs.try_recv().unwrap();
        assert_eq!(cache_id, "artist:https://images.example/artist.jpg");
        assert_eq!(source_id, "https://images.example/artist.jpg");
        cache.get_pixels_scoped(
            "cover:https://images.example/album.jpg",
            "https://images.example/album.jpg",
            64,
        );
        let (cache_id, _, _, _) = jobs.try_recv().unwrap();
        assert_eq!(cache_id, "cover:https://images.example/album.jpg");

        cache.invalidate_artists();

        let state = cache.state.lock().unwrap();
        assert!(
            !state
                .entries
                .contains_key("artist:https://images.example/artist.jpg")
        );
        assert!(
            state
                .entries
                .contains_key("cover:https://images.example/album.jpg")
        );
        assert!(
            state
                .changed
                .contains("artist:https://images.example/artist.jpg")
        );
        assert!(
            !state
                .changed
                .contains("cover:https://images.example/album.jpg")
        );
    }

    #[test]
    fn artist_invalidation_wakes_readers_waiting_for_worker_or_cache_capacity() {
        let (wake, _) = async_channel::bounded(1);
        let reader = Arc::new(Reader {
            view: 42.into(),
            wake,
        });
        let mut state = State::default();
        let worker_waiting = "artist:https://images.example/worker.jpg".to_owned();
        let cache_waiting = "artist:https://images.example/cache.jpg".to_owned();
        state
            .readers
            .insert(worker_waiting.clone(), vec![Arc::downgrade(&reader)]);
        state
            .readers
            .insert(cache_waiting.clone(), vec![Arc::downgrade(&reader)]);
        state.waiting_for_worker.insert(worker_waiting.clone());
        state.waiting_for_cache.insert(cache_waiting.clone());

        state.invalidate_artists();

        assert_eq!(state.take_changes().0, HashSet::from([reader.view]));
        assert!(state.waiting_for_worker.is_empty());
        assert!(state.waiting_for_cache.is_empty());
    }

    #[test]
    fn missing_images_do_not_retry_or_upgrade_until_invalidated() {
        let (sender, jobs) = async_channel::bounded(1);
        let (wake, notifications) = async_channel::bounded(1);
        let cache = CoverCache {
            state: Arc::new(Mutex::new(State::default())),
            sender,
            stop: Arc::new(AtomicBool::new(false)),
            cancellation: Cancellation::default(),
            wake,
            notifications,
        };
        cache.get_pixels("missing", 64);
        let (_, _, request, _) = jobs.try_recv().unwrap();
        let now = Instant::now();
        {
            let mut state = cache.state.lock().unwrap();
            state.complete("missing", request, Ok(None), now);
            state.expire_failures(now + RETRY_DELAY * 10);
            assert!(state.entries["missing"].load == Load::Missing);
        }
        assert!(cache.get_pixels("missing", 320).is_none());
        assert!(jobs.try_recv().is_err());
        cache.invalidate();
        cache.get_pixels("missing", 320);
        assert_eq!(jobs.try_recv().unwrap().3, 320);
    }
    #[test]
    fn pixel_budget_tracks_dpi_and_keeps_existing_resolution_ceiling() {
        assert_eq!(pixel_edge(48., 1.), 64);
        assert_eq!(pixel_edge(50., 1.25), 64);
        assert_eq!(pixel_edge(50., 2.), 128);
        assert_eq!(pixel_edge(160., 2.), 320);
        assert_eq!(pixel_edge(240., 2.), 320);
    }

    #[test]
    fn upgrades_keep_visible_pixels_and_reject_superseded_completions() {
        let (sender, jobs) = async_channel::bounded(1);
        let (wake, notifications) = async_channel::bounded(1);
        let cache = CoverCache {
            state: Arc::new(Mutex::new(State::default())),
            sender,
            stop: Arc::new(AtomicBool::new(false)),
            cancellation: Cancellation::default(),
            wake,
            notifications,
        };
        assert!(cache.get_pixels("cover", 64).is_none());
        let (_, _, first, edge) = jobs.try_recv().unwrap();
        assert_eq!(edge, 64);
        let small = crate::image_decode::render_image(image::RgbaImage::new(64, 64));
        cache.state.lock().unwrap().complete(
            "cover",
            first,
            Ok(Some(small.clone())),
            Instant::now(),
        );
        assert!(Arc::ptr_eq(
            &cache.get_pixels("cover", 192).unwrap(),
            &small
        ));
        // A saturated queue must not change the accepted request's identity.
        cache.get_pixels("cover", 320);
        let (_, _, middle, edge) = jobs.try_recv().unwrap();
        assert_eq!(edge, 192);
        cache.get_pixels("cover", 320);
        let (_, _, latest, edge) = jobs.try_recv().unwrap();
        assert_eq!(edge, 320);
        let large = crate::image_decode::render_image(image::RgbaImage::new(320, 320));
        {
            let mut state = cache.state.lock().unwrap();
            state.complete("cover", middle, Ok(Some(large.clone())), Instant::now());
            assert!(Arc::ptr_eq(
                state.entries["cover"].image.as_ref().unwrap(),
                &small
            ));
            state.complete("cover", latest, Ok(Some(large.clone())), Instant::now());
            assert_eq!(state.retired.len(), 1);
            assert!(Arc::ptr_eq(&state.retired[0], &small));
        }
        assert!(Arc::ptr_eq(&cache.get_pixels("cover", 64).unwrap(), &large));
        assert!(jobs.try_recv().is_err());
        cache.invalidate();
        assert_eq!(cache.state.lock().unwrap().retired.len(), 2);
    }

    #[test]
    fn failed_upgrade_keeps_fallback_until_retry_then_retires_it() {
        let now = Instant::now();
        let fallback = crate::image_decode::render_image(image::RgbaImage::new(64, 64));
        let mut state = State::default();
        state.entries.insert(
            "cover".into(),
            Entry {
                image: Some(fallback.clone()),
                touched: 2,
                request: 2,
                edge: 320,
                load: Load::Pending,
            },
        );
        state.complete("cover", 2, Err(anyhow::anyhow!("offline")), now);
        assert!(Arc::ptr_eq(
            state.entries["cover"].image.as_ref().unwrap(),
            &fallback
        ));
        state.expire_failures(now + RETRY_DELAY);
        assert!(state.entries.is_empty());
        assert_eq!(state.retired.len(), 1);
        assert!(Arc::ptr_eq(&state.retired[0], &fallback));
    }
    #[test]
    fn invalidation_skips_queued_io_and_worker_retries_without_view_polling() {
        let (started, observed) = mpsc::channel();
        let (resume, blocked) = async_channel::bounded::<()>(MAX_CONCURRENT_LOADS);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let workers = crate::workers::Workers::new(runtime.handle().clone());
        let cache = CoverCache::new(&workers, move |id| {
            let started = started.clone();
            let blocked = blocked.clone();
            async move {
                started.send(id.to_owned()).unwrap();
                if id.starts_with("running-") {
                    blocked.recv().await.unwrap();
                }
                anyhow::bail!("fixture failure")
            }
        });
        let events = cache.notifications.clone();
        for index in 0..MAX_CONCURRENT_LOADS {
            cache.get_pixels(&format!("running-{index}"), 64);
        }
        let mut running = HashSet::new();
        for _ in 0..MAX_CONCURRENT_LOADS {
            running.insert(observed.recv_timeout(Duration::from_secs(2)).unwrap());
        }
        assert_eq!(running.len(), MAX_CONCURRENT_LOADS);
        for index in 0..PENDING {
            cache.get_pixels(&format!("obsolete-{index}"), 64);
        }
        cache.invalidate();
        for _ in 0..MAX_CONCURRENT_LOADS {
            resume.try_send(()).unwrap();
        }
        let start = Instant::now();
        loop {
            cache.get_pixels("current", 64);
            if let Ok(id) = observed.try_recv() {
                assert_eq!(id, "current");
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(2));
            thread::sleep(Duration::from_millis(1));
        }
        // No get()/revision() tick is needed to wake subscribers at retry expiry.
        while events.try_recv().is_ok() {}
        let deadline = Instant::now() + RETRY_DELAY + Duration::from_secs(2);
        loop {
            let notified = events.try_recv().is_ok();
            let expired = !cache.state.lock().unwrap().entries.contains_key("current");
            if notified && expired {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "cover retry notification timed out"
            );
            thread::sleep(Duration::from_millis(10));
        }
        cache.get_pixels("current", 64);
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(2)).unwrap(),
            "current"
        );
        assert!(observed.try_recv().is_err());
        cache.request_shutdown();
        workers.join().unwrap();
    }

    #[test]
    fn concurrent_workers_load_multiple_thumbnails_in_parallel() {
        let (started, observed) = mpsc::channel();
        let (_release, blocked) = async_channel::bounded::<()>(1);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let workers = crate::workers::Workers::new(runtime.handle().clone());
        let cache = CoverCache::new(&workers, move |id| {
            let started = started.clone();
            let blocked = blocked.clone();
            async move {
                started.send(id).unwrap();
                let _ = blocked.recv().await;
                Ok(None)
            }
        });
        for index in 0..4 {
            cache.get_pixels(&format!("parallel-{index}"), 64);
        }
        let mut seen = HashSet::new();
        for _ in 0..4 {
            seen.insert(observed.recv_timeout(Duration::from_secs(2)).unwrap());
        }
        assert_eq!(seen.len(), 4);
        cache.request_shutdown();
        workers.join().unwrap();
    }

    #[test]
    fn shutdown_cancels_an_in_flight_async_thumbnail_request() {
        let (started, observed) = mpsc::channel();
        let (_release, blocked) = async_channel::bounded::<()>(1);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let workers = crate::workers::Workers::new(runtime.handle().clone());
        let cache = CoverCache::new(&workers, move |id| {
            let started = started.clone();
            let blocked = blocked.clone();
            async move {
                started.send(id).unwrap();
                blocked.recv().await.unwrap();
                Ok(None)
            }
        });
        cache.get_pixels("held", 64);
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(2)).unwrap(),
            "held"
        );
        let started = Instant::now();
        workers.request_shutdown();
        workers.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn thumbnail_bounds_and_gpu_channel_order_preserve_source_color() {
        let pixels = image::RgbaImage::from_pixel(800, 400, image::Rgba([17, 63, 201, 128]));
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(pixels)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("fixture");
        let thumbnail = decode_thumbnail(bytes.get_ref(), 320).expect("thumbnail");
        assert_eq!(thumbnail.size(0).width.0, 320);
        assert_eq!(thumbnail.size(0).height.0, 160);
        assert_eq!(
            &thumbnail.as_bytes(0).expect("pixels")[..4],
            &[201, 63, 17, 128]
        );
        let small = decode_thumbnail(bytes.get_ref(), 64).expect("small thumbnail");
        assert_eq!(small.size(0).width.0, 64);
        assert_eq!(small.size(0).height.0, 32);
        assert_eq!(
            small.as_bytes(0).unwrap().len(),
            thumbnail.as_bytes(0).unwrap().len() / 25
        );
    }
    #[test]
    fn failed_cover_retries_and_old_completion_cannot_replace_a_new_request() {
        let now = Instant::now();
        let mut state = State::default();
        state.entries.insert(
            "track".into(),
            Entry {
                image: None,
                touched: 2,
                request: 2,
                edge: 64,
                load: Load::Pending,
            },
        );
        state.complete("track", 1, Err(anyhow::anyhow!("offline")), now);
        assert_eq!(state.revision, 0);
        assert!(state.entries["track"].load == Load::Pending);
        state.complete("track", 2, Err(anyhow::anyhow!("offline")), now);
        state.expire_failures(now + RETRY_DELAY - Duration::from_millis(1));
        assert_eq!(state.entries.len(), 1);
        let failed_revision = state.revision;
        state.expire_failures(now + RETRY_DELAY);
        assert!(state.entries.is_empty());
        assert!(state.revision > failed_revision);
    }

    #[test]
    fn local_and_remote_invalidation_only_drop_their_own_entries() {
        let mut state = State::default();
        for key in [
            "cover:local-media-1",
            "artist:local-artist-1",
            "cover:https://p1.music.126.net/1.jpg",
            "artist:http://p2.music.126.net/2.jpg",
        ] {
            state.entries.insert(
                key.into(),
                Entry {
                    image: None,
                    touched: 1,
                    request: 1,
                    edge: 64,
                    load: Load::Ready,
                },
            );
        }

        state.invalidate_matching(|id| !is_remote_cache_id(id));
        assert!(!state.entries.contains_key("cover:local-media-1"));
        assert!(!state.entries.contains_key("artist:local-artist-1"));
        assert!(
            state
                .entries
                .contains_key("cover:https://p1.music.126.net/1.jpg")
        );
        assert!(
            state
                .entries
                .contains_key("artist:http://p2.music.126.net/2.jpg")
        );

        state.invalidate_matching(is_remote_cache_id);
        assert!(state.entries.is_empty());
    }

    #[test]
    fn hidden_window_trim_and_release_reclaim_entries_and_retire_textures() {
        let (wake, _) = async_channel::bounded(1);
        let live_reader = Arc::new(Reader {
            view: 7.into(),
            wake: wake.clone(),
        });
        let dead_reader = Arc::new(Reader {
            view: 8.into(),
            wake,
        });
        let mut state = State::default();
        let live_img = crate::image_decode::render_image(image::RgbaImage::new(64, 64));
        let unused_img = crate::image_decode::render_image(image::RgbaImage::new(64, 64));
        state
            .readers
            .insert("cover:live".into(), vec![Arc::downgrade(&live_reader)]);
        state
            .readers
            .insert("cover:unused".into(), vec![Arc::downgrade(&dead_reader)]);
        drop(dead_reader);
        state.entries.insert(
            "cover:live".into(),
            Entry {
                image: Some(live_img.clone()),
                touched: 1,
                request: 1,
                edge: 64,
                load: Load::Ready,
            },
        );
        state.entries.insert(
            "cover:unused".into(),
            Entry {
                image: Some(unused_img.clone()),
                touched: 2,
                request: 2,
                edge: 64,
                load: Load::Ready,
            },
        );

        state.trim_unused();
        assert!(state.entries.contains_key("cover:live"));
        assert!(!state.entries.contains_key("cover:unused"));
        assert_eq!(state.retired.len(), 1);
        assert!(Arc::ptr_eq(&state.retired[0], &unused_img));

        state.release_all();
        assert!(state.entries.is_empty());
        assert_eq!(state.retired.len(), 2);
        assert!(Arc::ptr_eq(&state.retired[1], &live_img));
        let (views, retired) = state.take_changes();
        assert_eq!(views, HashSet::from([live_reader.view]));
        assert_eq!(retired.len(), 2);
    }
}
