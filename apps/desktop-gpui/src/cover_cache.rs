//! Bounded, off-thread thumbnails shared by virtual lists. UI misses never wait on I/O.
use gpui_kit::{RenderImage, Window};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const CAPACITY: usize = 128;
const PENDING: usize = 24;
const MAX_EDGE: u32 = 320; // Preserve the existing maximum thumbnail resolution.
const RETRY_DELAY: Duration = Duration::from_secs(5);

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
#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    clock: u64,
    revision: u64,
    retired: Vec<Arc<RenderImage>>,
    released: u64,
}

impl State {
    fn expire_failures(&mut self, now: Instant) {
        let count = self.entries.len();
        self.entries.retain(|_, entry| {
            if matches!(entry.load, Load::Retry(at) if at <= now) {
                self.retired.extend(entry.image.take());
                false
            } else {
                true
            }
        });
        if count != self.entries.len() {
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
            self.revision += 1;
        }
    }
}

pub struct CoverCache {
    state: Arc<Mutex<State>>,
    sender: mpsc::SyncSender<(String, u64, u32)>,
    stop: Arc<AtomicBool>,
    updates: crate::updates::Updates,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}
impl CoverCache {
    pub fn new(
        load: impl Fn(&str) -> anyhow::Result<Option<Arc<[u8]>>> + Send + 'static,
        updates: crate::updates::Updates,
    ) -> anyhow::Result<Self> {
        let state = Arc::new(Mutex::new(State::default()));
        let worker_state = state.clone();
        let (sender, receiver) = mpsc::sync_channel::<(String, u64, u32)>(PENDING);
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let notifications = updates.clone();
        let worker = thread::Builder::new()
            .name("native-thumbnails".into())
            .spawn(move || {
                while !cancelled.load(Ordering::Acquire) {
                    let deadline = worker_state.lock().ok().and_then(|mut state| {
                        let revision = state.revision;
                        state.expire_failures(Instant::now());
                        if state.revision != revision {
                            notifications.publish(crate::updates::COVERS);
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
                    let next = match deadline {
                        Some(at) => {
                            receiver.recv_timeout(at.saturating_duration_since(Instant::now()))
                        }
                        None => receiver
                            .recv()
                            .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                    };
                    let (id, request, edge) = match next {
                        Ok(job) => job,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if let Ok(mut state) = worker_state.lock() {
                                state.expire_failures(Instant::now());
                            }
                            notifications.publish(crate::updates::COVERS);
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    // Invalidation/eviction must skip queued work before network or decode.
                    if cancelled.load(Ordering::Acquire)
                        || !worker_state.lock().is_ok_and(|s| {
                            s.entries
                                .get(&id)
                                .is_some_and(|entry| entry.request == request)
                        })
                    {
                        if let Ok(mut state) = worker_state.lock() {
                            state.revision += 1;
                        }
                        // Space became available for visible misses that were not admitted.
                        notifications.publish(crate::updates::COVERS);
                        continue;
                    }
                    let bytes = load(&id);
                    if cancelled.load(Ordering::Acquire)
                        || !worker_state.lock().is_ok_and(|s| {
                            s.entries
                                .get(&id)
                                .is_some_and(|entry| entry.request == request)
                        })
                    {
                        continue;
                    }
                    let thumbnail = bytes.and_then(|bytes| {
                        bytes
                            .map(|bytes| decode_thumbnail(&bytes, edge))
                            .transpose()
                    });
                    if let Ok(mut state) = worker_state.lock() {
                        state.complete(&id, request, thumbnail, Instant::now());
                    }
                    notifications.publish(crate::updates::COVERS);
                }
            })?;
        Ok(Self {
            state,
            sender,
            stop,
            updates,
            worker: Mutex::new(Some(worker)),
        })
    }
    pub fn request_shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.sender.try_send((String::new(), 0, 0));
    }
    pub fn join(&self) -> anyhow::Result<()> {
        self.request_shutdown();
        if let Some(worker) = self.worker.lock().expect("cover worker poisoned").take() {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("Artwork worker failed"))?;
        }
        Ok(())
    }
    pub fn revision(&self) -> u64 {
        self.state.lock().map(|state| state.revision).unwrap_or(0)
    }
    /// Changes whenever thumbnails handed out earlier may have been dropped.
    /// A cached view that still paints one must rebuild when this moves.
    pub fn retirement(&self) -> (u64, bool) {
        self.state
            .lock()
            .map(|state| (state.released, !state.retired.is_empty()))
            .unwrap_or_default()
    }
    pub fn invalidate(&self) {
        if let Ok(mut state) = self.state.lock() {
            let entries = std::mem::take(&mut state.entries);
            state
                .retired
                .extend(entries.into_values().filter_map(|entry| entry.image));
            state.revision += 1;
        }
        self.updates.publish(crate::updates::COVERS);
    }
    /// Called by the owning window before drawing its current thumbnail users.
    pub fn release_retired(&self, window: &mut Window) {
        let images = self
            .state
            .lock()
            .map(|mut state| {
                if !state.retired.is_empty() {
                    state.released += 1;
                }
                std::mem::take(&mut state.retired)
            })
            .unwrap_or_default();
        for image in images {
            if let Err(error) = window.drop_image(image) {
                log::error!("Cannot release cover texture: {error}");
            }
        }
    }
    pub fn get(&self, id: &str, logical_edge: f32, window: &Window) -> Option<Arc<RenderImage>> {
        self.get_pixels(id, pixel_edge(logical_edge, window.scale_factor()))
    }

    fn get_pixels(&self, id: &str, edge: u32) -> Option<Arc<RenderImage>> {
        let mut state = self.state.lock().ok()?;
        state.clock += 1;
        let touched = state.clock;
        if let Some(entry) = state.entries.get_mut(id) {
            entry.touched = touched;
            if edge > entry.edge
                && matches!(entry.load, Load::Pending | Load::Ready)
                && self.sender.try_send((id.to_owned(), touched, edge)).is_ok()
            {
                entry.edge = edge;
                entry.request = touched;
                entry.load = Load::Pending;
            }
            return entry.image.clone();
        }
        // Reserve only after acceptance; a full channel retries on the next view update.
        if self.sender.try_send((id.to_owned(), touched, edge)).is_ok() {
            if state.entries.len() >= CAPACITY
                && let Some(oldest) = state
                    .entries
                    .iter()
                    .min_by_key(|(_, e)| e.touched)
                    .map(|(id, _)| id.clone())
                && let Some(image) = state.entries.remove(&oldest).and_then(|entry| entry.image)
            {
                state.retired.push(image);
            }
            state.entries.insert(
                id.to_owned(),
                Entry {
                    image: None,
                    touched,
                    request: touched,
                    edge,
                    load: Load::Pending,
                },
            );
        }
        None
    }
}

impl Drop for CoverCache {
    fn drop(&mut self) {
        if let Err(error) = self.join() {
            log::error!("{error}");
        }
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
    use std::io::Cursor;
    #[test]
    fn missing_images_do_not_retry_or_upgrade_until_invalidated() {
        let (sender, jobs) = mpsc::sync_channel(1);
        let cache = CoverCache {
            state: Arc::new(Mutex::new(State::default())),
            sender,
            stop: Arc::new(AtomicBool::new(false)),
            updates: Default::default(),
            worker: Mutex::new(None),
        };
        cache.get_pixels("missing", 64);
        let (_, request, _) = jobs.try_recv().unwrap();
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
        assert_eq!(jobs.try_recv().unwrap().2, 320);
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
        let (sender, jobs) = mpsc::sync_channel(1);
        let cache = CoverCache {
            state: Arc::new(Mutex::new(State::default())),
            sender,
            stop: Arc::new(AtomicBool::new(false)),
            updates: Default::default(),
            worker: Mutex::new(None),
        };
        assert!(cache.get_pixels("cover", 64).is_none());
        let (_, first, edge) = jobs.try_recv().unwrap();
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
        let (_, middle, edge) = jobs.try_recv().unwrap();
        assert_eq!(edge, 192);
        cache.get_pixels("cover", 320);
        let (_, latest, edge) = jobs.try_recv().unwrap();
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
        let updates = crate::updates::Updates::default();
        let events = updates.subscribe(crate::updates::COVERS);
        let (started, observed) = mpsc::channel();
        let (resume, blocked) = mpsc::channel();
        let cache = CoverCache::new(
            move |id| {
                started.send(id.to_owned()).unwrap();
                if id == "running" {
                    blocked.recv_timeout(Duration::from_secs(3)).unwrap();
                }
                anyhow::bail!("fixture failure")
            },
            updates,
        )
        .unwrap();
        cache.get_pixels("running", 64);
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(2)).unwrap(),
            "running"
        );
        for index in 0..PENDING {
            cache.get_pixels(&format!("obsolete-{index}"), 64);
        }
        cache.invalidate();
        resume.send(()).unwrap();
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
}
