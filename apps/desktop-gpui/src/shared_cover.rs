use gpui_kit::{base::motion::Easing, *};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const ANCHOR_CAPACITY: usize = 128;
const TARGET_WAIT_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Clone, Default)]
pub struct FrameEpoch(Arc<AtomicU64>);

impl FrameEpoch {
    /// Mark the start of a new rendered frame without notifying the owning view.
    pub fn advance(&self) -> u64 {
        self.0.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
    }

    fn current(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// A bounded, view-owned set of stable collection anchors.
#[derive(Clone, Default)]
pub struct AnchorSet {
    frame_epoch: FrameEpoch,
    state: Arc<Mutex<AnchorSetState>>,
}

#[derive(Default)]
struct AnchorSetState {
    anchors: HashMap<(String, Option<&'static str>), Anchor>,
    order: VecDeque<(String, Option<&'static str>)>,
    selected_instances: HashMap<String, &'static str>,
}

impl AnchorSet {
    pub fn shared_anchor(&self, key: &str) -> Anchor {
        self.anchor(key, None)
    }

    /// Keep repeated cards independent while retaining their collection identity.
    pub fn instance_anchor(&self, key: &str, instance: &'static str) -> Anchor {
        self.anchor(key, Some(instance))
    }

    /// Use the clicked instance for both the outgoing and returning transition.
    pub fn select_instance(&self, key: &str, instance: &'static str) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state
            .anchors
            .contains_key(&(key.to_owned(), Some(instance)))
        {
            state.selected_instances.insert(key.to_owned(), instance);
        }
    }

    fn anchor(&self, key: &str, instance: Option<&'static str>) -> Anchor {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let instance = instance.or_else(|| state.selected_instances.get(key).copied());
        let identity = (key.to_owned(), instance);
        if !state.anchors.contains_key(&identity) && state.anchors.len() >= ANCHOR_CAPACITY {
            if let Some(oldest) = state.order.pop_front() {
                state.anchors.remove(&oldest);
                if state.selected_instances.get(&oldest.0).copied() == oldest.1 {
                    state.selected_instances.remove(&oldest.0);
                }
            }
        }
        state.order.retain(|existing| existing != &identity);
        state.order.push_back(identity.clone());
        state
            .anchors
            .entry(identity)
            .or_insert_with(|| Anchor::with_frame_epoch(self.frame_epoch.clone()))
            .clone()
    }

    pub fn frame_epoch(&self) -> FrameEpoch {
        self.frame_epoch.clone()
    }

    pub fn advance_frame(&self) {
        self.frame_epoch.advance();
    }
}

#[derive(Clone, Default)]
pub struct Anchor {
    state: Arc<Mutex<AnchorState>>,
    frame_epoch: FrameEpoch,
}

#[derive(Default)]
struct AnchorState {
    bounds: Option<Bounds<Pixels>>,
    radius: f32,
    image: Option<Arc<RenderImage>>,
    recorded_epoch: Option<u64>,
    hidden: bool,
}

#[derive(Clone)]
pub struct Snapshot {
    /// Window-relative logical bounds recorded during element painting.
    pub bounds: Bounds<Pixels>,
    pub radius: f32,
    pub image: Arc<RenderImage>,
}

impl Anchor {
    pub fn with_frame_epoch(frame_epoch: FrameEpoch) -> Self {
        Self {
            state: Arc::default(),
            frame_epoch,
        }
    }

    #[cfg(test)]
    pub fn record(
        &self,
        bounds: Bounds<Pixels>,
        radius: f32,
        image: Option<Arc<RenderImage>>,
    ) -> bool {
        self.record_visible(bounds, radius, image, true)
    }

    /// Record this anchor only when its cover intersects the current content mask.
    pub fn record_visible(
        &self,
        bounds: Bounds<Pixels>,
        radius: f32,
        image: Option<Arc<RenderImage>>,
        visible: bool,
    ) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.bounds = visible.then_some(bounds);
        state.radius = radius;
        state.image = visible.then_some(image).flatten();
        state.recorded_epoch = Some(self.frame_epoch.current());
        state.hidden
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.recorded_epoch != Some(self.frame_epoch.current()) {
            return None;
        }
        Some(Snapshot {
            bounds: state.bounds?,
            radius: state.radius,
            image: state.image.clone()?,
        })
    }

    /// Hide the destination and clear stale geometry until its next real paint.
    pub fn arm(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.bounds = None;
        state.image = None;
        state.recorded_epoch = None;
        state.hidden = true;
    }

    /// Drop any observation that belongs to an inactive or invalidated route.
    pub fn invalidate(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.bounds = None;
        state.image = None;
        state.recorded_epoch = None;
    }

    pub fn set_hidden(&self, hidden: bool) {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .hidden = hidden;
    }

    pub fn is_hidden(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .hidden
    }
}

#[derive(Clone)]
pub struct Motion {
    source: Snapshot,
    target: Anchor,
    timing: Arc<Mutex<MotionTiming>>,
    duration: Duration,
    easing: Easing,
}

struct MotionTiming {
    target_wait_started: Instant,
    animation_started: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionPhase {
    WaitingForTarget,
    #[cfg(all(windows, feature = "native-probe"))]
    Ready,
    Moving,
    Complete,
}

#[derive(Clone, Copy)]
pub struct MotionSample {
    pub bounds: Bounds<Pixels>,
    pub radius: f32,
    pub progress: f32,
    pub phase: MotionPhase,
    #[cfg(any(test, all(windows, feature = "native-probe")))]
    pub elapsed: Option<Duration>,
}

impl Motion {
    pub fn new(source: Snapshot, target: Anchor, duration: Duration, easing: Easing) -> Self {
        Self {
            source,
            target,
            timing: Arc::new(Mutex::new(MotionTiming {
                target_wait_started: Instant::now(),
                animation_started: None,
            })),
            duration,
            easing,
        }
    }

    #[cfg(all(windows, feature = "native-probe"))]
    pub fn source(&self) -> &Snapshot {
        &self.source
    }

    pub fn current_snapshot(&self) -> Option<Snapshot> {
        let sample = self.sample()?;
        Some(Snapshot {
            bounds: sample.bounds,
            radius: sample.radius,
            image: self.source.image.clone(),
        })
    }

    /// Restart from the currently sampled geometry to support interruption/reversal.
    pub fn retarget(&mut self, target: Anchor, duration: Duration, easing: Easing) {
        if let Some(source) = self.current_snapshot() {
            self.source = source;
        }
        self.target = target;
        *self
            .timing
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = MotionTiming {
            target_wait_started: Instant::now(),
            animation_started: None,
        };
        self.duration = duration;
        self.easing = easing;
    }

    /// Hold the source image in place while the destination gets its first visible paint.
    pub fn sample(&self) -> Option<MotionSample> {
        let now = Instant::now();
        let mut timing = self
            .timing
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if timing.animation_started.is_none()
            && now.saturating_duration_since(timing.target_wait_started) >= TARGET_WAIT_TIMEOUT
        {
            return None;
        }
        let Some(target) = self.target.snapshot() else {
            return timing.animation_started.is_none().then_some(MotionSample {
                bounds: self.source.bounds,
                radius: self.source.radius,
                progress: 0.,
                phase: MotionPhase::WaitingForTarget,
                #[cfg(any(test, all(windows, feature = "native-probe")))]
                elapsed: None,
            });
        };
        let started = *timing.animation_started.get_or_insert(now);
        drop(timing);

        Some(sample_motion(
            &self.source,
            &target,
            self.duration,
            self.easing.clone(),
            now,
            started,
        ))
    }
}

fn sample_motion(
    source: &Snapshot,
    target: &Snapshot,
    duration: Duration,
    easing: Easing,
    now: Instant,
    started: Instant,
) -> MotionSample {
    let progress = if duration.is_zero() {
        1.
    } else {
        (now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32())
            .clamp(0., 1.)
    };
    let amount = easing.sample(progress);
    let bounds = Bounds {
        origin: point(
            source.bounds.origin.x + (target.bounds.origin.x - source.bounds.origin.x) * amount,
            source.bounds.origin.y + (target.bounds.origin.y - source.bounds.origin.y) * amount,
        ),
        size: size(
            source.bounds.size.width
                + (target.bounds.size.width - source.bounds.size.width) * amount,
            source.bounds.size.height
                + (target.bounds.size.height - source.bounds.size.height) * amount,
        ),
    };
    let radius = source.radius + (target.radius - source.radius) * amount;
    MotionSample {
        bounds,
        radius,
        progress: amount,
        phase: if progress < 1. {
            MotionPhase::Moving
        } else {
            MotionPhase::Complete
        },
        #[cfg(any(test, all(windows, feature = "native-probe")))]
        elapsed: Some(now.saturating_duration_since(started)),
    }
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;

pub fn key_for_route(route: &crate::navigation::Route) -> Option<String> {
    match route {
        crate::navigation::Route::Artist(name) | crate::navigation::Route::ArtistAlbums(name) => {
            Some(format!("artist:{name}"))
        }
        crate::navigation::Route::Album(name) => Some(format!("album:{name}")),
        crate::navigation::Route::Online(route) => {
            use sumi_application::application::catalog::{CollectionKind, Provider};

            let kind = match route.kind {
                crate::online::data::CollectionKind::Album => CollectionKind::Album,
                crate::online::data::CollectionKind::Artist => CollectionKind::Artist,
                crate::online::data::CollectionKind::Playlist => CollectionKind::Playlist,
            };
            Some(key_for_collection(
                Provider::Ncm,
                kind,
                &route.id.to_string(),
            ))
        }
        crate::navigation::Route::CatalogCollection(collection, _) => {
            Some(key_for_catalog_collection(collection))
        }
        _ => None,
    }
}

pub fn key_for_catalog_collection(
    collection: &sumi_application::application::catalog::CatalogCollection,
) -> String {
    key_for_collection(
        collection.id.provider(),
        collection.id.kind(),
        collection.id.native_id(),
    )
}

fn key_for_collection(
    provider: sumi_application::application::catalog::Provider,
    kind: sumi_application::application::catalog::CollectionKind,
    id: &str,
) -> String {
    use sumi_application::application::catalog::{CollectionKind, Provider};

    let kind = match kind {
        CollectionKind::Album => "album",
        CollectionKind::Artist => "artist",
        CollectionKind::Playlist => "playlist",
    };
    let provider = match provider {
        Provider::Ncm => "ncm",
        Provider::Qq => "qq",
        Provider::Kugou => "kugou",
    };
    format!("collection:{provider}:{kind}:{id}")
}

pub fn overlay(motion: Motion) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |viewport, _, window, _| {
            let Some(sample) = motion.sample() else {
                return;
            };
            let MotionSample {
                bounds,
                radius,
                phase,
                ..
            } = sample;
            let visible_bounds = bounds
                .intersect(&window.content_mask().bounds)
                .intersect(&viewport);
            if visible_bounds.size.width <= px(0.) || visible_bounds.size.height <= px(0.) {
                if phase == MotionPhase::Moving {
                    window.request_animation_frame();
                }
                return;
            }
            let image_bounds = ObjectFit::Cover.get_bounds(bounds, motion.source.image.size(0));
            let painted =
                window.with_content_mask(Some(ContentMask { bounds: viewport }), |window| {
                    window.paint_image(
                        bounds,
                        image_bounds,
                        Corners::all(px(radius)),
                        motion.source.image.clone(),
                        0,
                        false,
                    )
                });
            if let Err(error) = painted {
                log::error!("Cannot paint shared cover: {error}");
            }
            if phase == MotionPhase::Moving {
                window.request_animation_frame();
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::{
        ANCHOR_CAPACITY, Anchor, AnchorSet, FrameEpoch, Motion, MotionPhase, Snapshot,
        TARGET_WAIT_TIMEOUT, key_for_catalog_collection, key_for_route,
    };
    use crate::{navigation::Route, online::data::DetailRoute};
    use gpui_kit::{Bounds, Pixels, RenderImage, base::motion::Easing, point, px, size};
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    use sumi_application::application::catalog::{
        CatalogCollection, CollectionId, CollectionKind, Provider,
    };

    fn collection(provider: Provider, kind: CollectionKind, id: &str) -> CatalogCollection {
        CatalogCollection {
            id: CollectionId::new(provider, kind, id).unwrap(),
            title: "Collection".to_owned(),
            related_artists: Vec::new(),
            artwork_url: None,
            track_count: None,
            album_count: None,
        }
    }

    #[test]
    fn ncm_detail_and_catalog_routes_share_a_collection_key_across_sections() {
        for (online_kind, catalog_kind) in [
            (
                crate::online::data::CollectionKind::Album,
                CollectionKind::Album,
            ),
            (
                crate::online::data::CollectionKind::Artist,
                CollectionKind::Artist,
            ),
            (
                crate::online::data::CollectionKind::Playlist,
                CollectionKind::Playlist,
            ),
        ] {
            let collection = collection(Provider::Ncm, catalog_kind, "00042");
            let key = key_for_catalog_collection(&collection);
            for albums in [false, true] {
                let detail = DetailRoute {
                    kind: online_kind,
                    id: 42,
                    albums,
                };
                assert_eq!(key_for_route(&Route::Online(detail)), Some(key.clone()));
                assert_eq!(
                    key_for_route(&Route::CatalogCollection(collection.clone(), albums)),
                    Some(key.clone()),
                );
            }
        }
    }

    #[test]
    fn collection_keys_keep_provider_kind_and_native_id_distinct() {
        let mut keys = std::collections::HashSet::new();
        for provider in [Provider::Ncm, Provider::Qq, Provider::Kugou] {
            for kind in [
                CollectionKind::Album,
                CollectionKind::Artist,
                CollectionKind::Playlist,
            ] {
                for id in ["42", "43"] {
                    let collection = collection(provider, kind, id);
                    let key = key_for_catalog_collection(&collection);
                    assert!(keys.insert(key.clone()));
                    assert_eq!(
                        key_for_route(&Route::CatalogCollection(collection, false)),
                        Some(key),
                    );
                }
            }
        }
        assert_eq!(keys.len(), 18);
    }

    #[test]
    fn local_keys_keep_their_collection_namespace() {
        let artist = key_for_route(&Route::Artist("42".to_owned()));
        assert_eq!(artist, Some("artist:42".to_owned()));
        assert_eq!(artist, key_for_route(&Route::ArtistAlbums("42".to_owned())));
        let album = key_for_route(&Route::Album("42".to_owned()));
        assert_eq!(album, Some("album:42".to_owned()));
        let online_artist =
            key_for_catalog_collection(&collection(Provider::Ncm, CollectionKind::Artist, "42"));
        assert_ne!(artist, Some(online_artist));
        assert_ne!(artist, album);
        assert!(key_for_route(&Route::Home).is_none());
    }

    fn image() -> Arc<RenderImage> {
        let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255]));
        Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
    }

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(width), px(height)),
        }
    }

    #[test]
    fn recording_without_an_image_clears_the_previous_cover() {
        let anchor = Anchor::default();
        anchor.record(bounds(4., 8., 40., 40.), 8., Some(image()));

        anchor.record(bounds(4., 8., 40., 40.), 8., None);

        assert!(anchor.snapshot().is_none());
    }

    #[test]
    fn advancing_the_frame_epoch_rejects_a_virtualized_stale_anchor() {
        let epoch = FrameEpoch::default();
        let anchor = Anchor::with_frame_epoch(epoch.clone());
        anchor.record(bounds(4., 8., 40., 40.), 8., Some(image()));
        assert!(anchor.snapshot().is_some());

        epoch.advance();

        assert!(anchor.snapshot().is_none());
    }

    #[test]
    fn clipped_and_armed_anchors_do_not_expose_stale_geometry() {
        let anchor = Anchor::default();
        anchor.record(bounds(4., 8., 40., 40.), 8., Some(image()));
        anchor.record_visible(bounds(4., 8., 40., 40.), 8., Some(image()), false);
        assert!(anchor.snapshot().is_none());

        anchor.record(bounds(4., 8., 40., 40.), 8., Some(image()));
        anchor.arm();
        assert!(anchor.snapshot().is_none());
    }

    #[test]
    fn armed_target_accepts_a_new_image_without_losing_hidden_state() {
        let anchor = Anchor::default();
        anchor.arm();
        let image = image();
        assert!(anchor.record(bounds(20., 30., 80., 80.), 12., Some(image.clone())));
        assert_eq!(anchor.snapshot().unwrap().image.id, image.id);

        anchor.set_hidden(false);

        assert!(!anchor.record(bounds(20., 30., 80., 80.), 12., Some(image)));
    }

    #[test]
    fn selected_instance_is_used_as_the_transition_origin_and_return_target() {
        let anchors = AnchorSet::default();
        let recommended = anchors.instance_anchor("collection:ncm:playlist:42", "recommended");
        let radar = anchors.instance_anchor("collection:ncm:playlist:42", "radar");
        recommended.record(bounds(10., 20., 40., 40.), 8., Some(image()));
        radar.record(bounds(100., 200., 60., 60.), 12., Some(image()));

        anchors.select_instance("collection:ncm:playlist:42", "recommended");

        assert_eq!(
            anchors
                .shared_anchor("collection:ncm:playlist:42")
                .snapshot()
                .unwrap()
                .bounds,
            bounds(10., 20., 40., 40.),
        );

        anchors.select_instance("collection:ncm:playlist:42", "radar");

        assert_eq!(
            anchors
                .shared_anchor("collection:ncm:playlist:42")
                .snapshot()
                .unwrap()
                .bounds,
            bounds(100., 200., 60., 60.),
        );
        assert_eq!(
            recommended.snapshot().unwrap().bounds,
            bounds(10., 20., 40., 40.),
        );
    }

    #[test]
    fn instance_anchors_share_the_existing_capacity_bound() {
        let anchors = AnchorSet::default();
        for index in 0..=ANCHOR_CAPACITY {
            let key = format!("collection:{index}");
            anchors.instance_anchor(&key, "home-section");
        }

        assert_eq!(anchors.state.lock().unwrap().anchors.len(), ANCHOR_CAPACITY);
        assert!(
            anchors
                .instance_anchor("collection:0", "home-section")
                .snapshot()
                .is_none()
        );
    }

    #[test]
    fn missing_target_keeps_source_visible_then_times_out_to_the_route() {
        let source = Snapshot {
            bounds: bounds(20., 30., 80., 80.),
            radius: 12.,
            image: image(),
        };
        let target = Anchor::default();
        let motion = Motion::new(
            source.clone(),
            target.clone(),
            Duration::from_millis(260),
            Easing::Linear,
        );
        let waiting = motion.sample().unwrap();
        assert_eq!(waiting.bounds, source.bounds);
        assert_eq!(waiting.radius, source.radius);
        assert_eq!(waiting.phase, MotionPhase::WaitingForTarget);
        assert_eq!(waiting.elapsed, None);

        motion.timing.lock().unwrap().target_wait_started = Instant::now() - TARGET_WAIT_TIMEOUT;

        assert!(motion.sample().is_none());
        target.record(bounds(220., 330., 40., 40.), 8., Some(image()));
        assert!(motion.sample().is_none());
    }

    #[test]
    fn delayed_target_wait_is_excluded_from_animation_elapsed() {
        let source = Snapshot {
            bounds: bounds(20., 30., 80., 80.),
            radius: 12.,
            image: image(),
        };
        let target = Anchor::default();
        let motion = Motion::new(
            source.clone(),
            target.clone(),
            Duration::from_millis(260),
            Easing::Linear,
        );
        motion.timing.lock().unwrap().target_wait_started =
            Instant::now() - Duration::from_millis(400);
        target.record(bounds(220., 330., 40., 40.), 8., Some(image()));

        let first = motion.sample().unwrap();
        assert_eq!(first.phase, MotionPhase::Moving);
        assert_eq!(first.bounds, source.bounds);
        assert_eq!(first.radius, source.radius);
        assert!(
            first
                .elapsed
                .is_some_and(|elapsed| elapsed < Duration::from_millis(260))
        );

        motion.timing.lock().unwrap().animation_started =
            Some(Instant::now() - Duration::from_millis(261));

        assert_eq!(motion.sample().unwrap().phase, MotionPhase::Complete);
    }
}
