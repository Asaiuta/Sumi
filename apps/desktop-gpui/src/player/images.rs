//! Player-owned decoded artwork. Cleanup never starts a GPUI asset load.
use gpui_kit::base::motion::Easing;
use gpui_kit::{App, Context, RenderImage, Task};
#[cfg(test)]
use std::io::Cursor;
use std::sync::Arc;

// Keep the player-owned base raster aligned with the shared background pipeline.
use crate::background::BASE_COVER_EDGE as BASE_ARTWORK_EDGE;

#[derive(Default)]
struct ArtworkImage {
    source_bytes: Option<Arc<[u8]>>,
    pending: Option<Arc<[u8]>>,
    color: Option<u32>,
    pixels: Option<Arc<RenderImage>>,
    fullscreen_pixels: Option<Arc<RenderImage>>,
    fullscreen_edge: u32,
    fullscreen_revision: u64,
    decode: Option<Task<()>>,
    fullscreen_decode: Option<Task<()>>,
}

/// Owns decoded foreground pixels and every scene derived from the same artwork revision.
pub(super) struct Pipeline {
    artwork: ArtworkImage,
    seeds: crate::palette::SeedCache,
    revision: u64,
    scene: Option<crate::background::ArtworkScene>,
    previous_scene: Option<crate::background::ArtworkScene>,
    scene_key: Option<crate::background::SceneKey>,
    scene_changed: std::time::Instant,
    previous_cover: Option<Arc<RenderImage>>,
    cover_changed: std::time::Instant,
    cover_transition: u64,
    cover_timer: Option<Task<()>>,
    full_player_visible: bool,
    full_cover_viewport: Option<(u32, u32)>,
    cover_scene_fallback: Option<(u64, u32, u32, u32)>,
    background: BackgroundRequests,
    background_task: Option<Task<()>>,
    fade_timer: Option<Task<()>>,
    viewport: Option<(u32, u32, bool, u32)>,
}

pub(super) struct ImageBlend {
    pub previous: Option<Arc<RenderImage>>,
    pub current: Option<Arc<RenderImage>>,
    pub progress: f32,
}

impl ImageBlend {
    fn same(&self, other: &Self) -> bool {
        self.progress == other.progress
            && [
                (&self.previous, &other.previous),
                (&self.current, &other.current),
            ]
            .into_iter()
            .all(|(left, right)| match (left, right) {
                (None, None) => true,
                (Some(left), Some(right)) => Arc::ptr_eq(left, right),
                _ => false,
            })
    }
}

pub(super) struct Frame {
    pub color: Option<u32>,
    pub background: ImageBlend,
    pub cover: ImageBlend,
    pub masked_cover: ImageBlend,
}

impl Frame {
    pub(super) fn same(&self, other: &Self) -> bool {
        self.background.same(&other.background)
            && self.cover.same(&other.cover)
            && self.masked_cover.same(&other.masked_cover)
    }

    pub(super) fn animating(&self) -> bool {
        self.background.progress < 1. || self.cover.progress < 1.
    }
}

#[derive(Default)]
struct BackgroundRequests {
    desired: crate::background::SceneKey,
    running: Option<crate::background::SceneKey>,
    ready: Option<crate::background::SceneKey>,
    failed: Option<crate::background::SceneKey>,
}

impl BackgroundRequests {
    pub fn request(&mut self, key: crate::background::SceneKey) -> bool {
        self.desired = key;
        if self.running.is_some() || self.ready == Some(key) || self.failed == Some(key) {
            return false;
        }
        self.running = Some(key);
        true
    }

    pub fn finish(
        &mut self,
        key: crate::background::SceneKey,
        succeeded: bool,
        can_commit: bool,
    ) -> bool {
        if self.running != Some(key) {
            return false;
        }
        self.running = None;
        if self.desired != key {
            return false;
        }
        if !succeeded {
            self.failed = Some(key);
            return false;
        }
        if !can_commit {
            return false;
        }
        self.ready = Some(key);
        self.failed = None;
        true
    }

    pub fn invalidate(&mut self) {
        self.desired = crate::background::SceneKey::default();
        self.ready = None;
        self.failed = None;
    }
}

pub(super) const FADE_DURATION: std::time::Duration = std::time::Duration::from_millis(500);

fn cover_transition_alpha(elapsed: std::time::Duration, immediate: bool) -> f32 {
    if immediate {
        1.
    } else {
        (elapsed.as_secs_f32() / FADE_DURATION.as_secs_f32()).min(1.)
    }
}

/// Only cross-fade when the artwork revision actually changes; same-revision
/// resolution upgrades replace in place to avoid alpha-blend dips and anchor
/// invalidation.
fn should_transition_scene(
    previous_key: Option<crate::background::SceneKey>,
    next_key: crate::background::SceneKey,
) -> bool {
    previous_key.is_none_or(|old| old.revision != next_key.revision)
}

impl Default for Pipeline {
    fn default() -> Self {
        Self {
            artwork: ArtworkImage::default(),
            seeds: Default::default(),
            revision: 0,
            scene: None,
            previous_scene: None,
            scene_key: None,
            scene_changed: std::time::Instant::now(),
            previous_cover: None,
            cover_changed: std::time::Instant::now(),
            cover_transition: 0,
            cover_timer: None,
            full_player_visible: false,
            full_cover_viewport: None,
            cover_scene_fallback: None,
            background: BackgroundRequests::default(),
            background_task: None,
            fade_timer: None,
            viewport: None,
        }
    }
}

impl Pipeline {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            this.artwork.clear(cx);
            this.clear_background(cx);
        })
        .detach();
        Self::default()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn color(&self) -> Option<u32> {
        self.artwork.color
    }
    pub fn pixels(&self) -> Option<&Arc<RenderImage>> {
        self.artwork.pixels.as_ref()
    }

    pub fn replace_artwork(
        &mut self,
        artwork: &crate::service_adapter::Artwork,
        keep_background: bool,
        cx: &mut Context<Self>,
    ) {
        self.revision = artwork.revision;
        self.cover_scene_fallback = None;
        let keep_cover_visible = self.full_player_visible;
        if !keep_cover_visible {
            self.artwork.clear(cx);
            self.clear_cover_transition(cx);
        }
        if !keep_background || self.viewport.is_none() {
            self.clear_background(cx);
        }
        self.artwork.source_bytes = (!artwork.bytes.is_empty()).then(|| artwork.bytes.clone());
        self.artwork.pending = self.artwork.source_bytes.clone();

        if !artwork.pending && artwork.bytes.is_empty() {
            crate::theme::update_cover(None, cx);
            self.commit_artwork(None, None, 0, cx);
            self.prepare_background(cx);
        } else {
            self.decode_artwork(cx);
        }
    }

    fn decode_artwork(&mut self, cx: &mut Context<Self>) {
        if self.artwork.decode.is_some() {
            return;
        }
        let Some(bytes) = self.artwork.pending.clone() else {
            return;
        };
        let revision = self.revision;
        let detail_edge = self.fullscreen_detail_edge();
        let mut seeds = std::mem::take(&mut self.seeds);
        let work = cx.background_executor().spawn(async move {
            let decoded = decode(&bytes, &mut seeds, detail_edge);
            (decoded, seeds)
        });
        self.artwork.decode = Some(cx.spawn(async move |this, cx| {
            let (result, seeds) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.seeds = seeds;
                this.artwork.decode = None;
                if this.revision != revision {
                    if let Ok(decoded) = result {
                        for image in [Some(decoded.pixels), decoded.fullscreen_pixels]
                            .into_iter()
                            .flatten()
                        {
                            cx.defer(move |cx| cx.drop_image(image, None));
                        }
                    }
                    this.decode_artwork(cx);
                    return;
                }
                this.artwork.pending = None;
                match result {
                    Ok(decoded) => {
                        this.artwork.color = decoded.color;
                        crate::theme::update_cover(decoded.color, cx);
                        this.commit_artwork(
                            Some(decoded.pixels),
                            decoded.fullscreen_pixels,
                            detail_edge,
                            cx,
                        );
                    }
                    Err(error) => {
                        crate::theme::update_cover(None, cx);
                        this.commit_artwork(None, None, 0, cx);
                        log::error!("Cannot decode player artwork: {error}");
                    }
                }
                this.prepare_background(cx);
                this.decode_fullscreen_artwork(cx);
                cx.notify();
            });
        }));
    }

    fn commit_artwork(
        &mut self,
        pixels: Option<Arc<RenderImage>>,
        fullscreen_pixels: Option<Arc<RenderImage>>,
        fullscreen_edge: u32,
        cx: &mut Context<Self>,
    ) {
        let previous = if self.full_player_visible {
            self.artwork
                .fullscreen_pixels
                .clone()
                .or_else(|| self.artwork.pixels.clone())
        } else {
            None
        };
        self.artwork.pixels = pixels;
        if self.full_cover_viewport.is_some() {
            self.artwork.fullscreen_pixels = fullscreen_pixels;
            self.artwork.fullscreen_edge = fullscreen_edge;
            self.artwork.fullscreen_revision = self.revision;
        } else {
            if let Some(image) = fullscreen_pixels {
                cx.defer(move |cx| cx.drop_image(image, None));
            }
            self.artwork.fullscreen_pixels = None;
            self.artwork.fullscreen_edge = 0;
            self.artwork.fullscreen_revision = 0;
        }
        self.begin_cover_transition(previous, cx);
    }

    fn fullscreen_detail_edge(&self) -> u32 {
        self.full_cover_viewport.map_or(0, |(width, height)| {
            crate::background::fullscreen_cover_decode_edge(width, height, 1.)
        })
    }

    pub fn set_full_player_visible(
        &mut self,
        visible: bool,
        fullscreen_cover: bool,
        width: f32,
        height: f32,
        scale_factor: f32,
        cx: &mut Context<Self>,
    ) {
        self.full_player_visible = visible;
        let scale_factor = scale_factor.max(1.);
        let full_cover_viewport = (visible && fullscreen_cover).then(|| {
            (
                (width * scale_factor).round().max(1.) as u32,
                (height * scale_factor).round().max(1.) as u32,
            )
        });
        let viewport_changed = self.full_cover_viewport != full_cover_viewport;
        self.full_cover_viewport = full_cover_viewport;
        if !visible {
            self.clear_cover_transition(cx);
        }
        if full_cover_viewport.is_none() {
            self.artwork.clear_fullscreen(cx);
            return;
        }
        if viewport_changed {
            self.decode_fullscreen_artwork(cx);
        }
    }

    fn decode_fullscreen_artwork(&mut self, cx: &mut Context<Self>) {
        if self.full_cover_viewport.is_none()
            || self.artwork.pending.is_some()
            || self.artwork.pixels.is_none()
            || self.artwork.fullscreen_decode.is_some()
        {
            return;
        }
        let edge = self.fullscreen_detail_edge();
        if edge <= BASE_ARTWORK_EDGE
            || (self.artwork.fullscreen_revision == self.revision
                && self.artwork.fullscreen_edge >= edge)
        {
            return;
        }
        let Some(bytes) = self.artwork.source_bytes.clone() else {
            return;
        };

        let revision = self.revision;
        let work = cx
            .background_executor()
            .spawn(async move { decode_fullscreen(&bytes, edge) });
        self.artwork.fullscreen_decode = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.artwork.fullscreen_decode = None;
                if this.revision != revision || this.full_cover_viewport.is_none() {
                    if let Ok(Some(image)) = result {
                        cx.defer(move |cx| cx.drop_image(image, None));
                    }
                    this.decode_fullscreen_artwork(cx);
                    return;
                }
                this.artwork.fullscreen_edge = edge;
                this.artwork.fullscreen_revision = revision;
                match result {
                    Ok(Some(image)) => {
                        if let Some(retired) = this.artwork.fullscreen_pixels.replace(image) {
                            cx.defer(move |cx| cx.drop_image(retired, None));
                        }
                    }
                    Ok(None) => {}
                    Err(error) => log::warn!("Cannot decode detailed player artwork: {error}"),
                }
                this.prepare_background(cx);
                this.decode_fullscreen_artwork(cx);
                cx.notify();
            });
        }));
    }

    fn begin_cover_transition(
        &mut self,
        previous: Option<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) {
        self.clear_cover_transition(cx);
        if !self.full_player_visible {
            return;
        }
        let Some(previous) = previous else {
            return;
        };
        self.previous_cover = Some(previous);
        self.cover_changed = std::time::Instant::now();
        self.cover_transition = self.cover_transition.wrapping_add(1);
        let transition = self.cover_transition;
        self.cover_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FADE_DURATION).await;
            let _ = this.update(cx, |this, cx| {
                if this.cover_transition != transition {
                    return;
                }
                this.cover_timer = None;
                this.release_previous_cover(cx);
                cx.notify();
            });
        }));
    }

    fn clear_cover_transition(&mut self, cx: &mut App) {
        self.cover_transition = self.cover_transition.wrapping_add(1);
        self.cover_timer = None;
        self.release_previous_cover(cx);
    }

    fn release_previous_cover(&mut self, cx: &mut App) {
        if let Some(image) = self.previous_cover.take() {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
    }

    pub fn clear_background(&mut self, cx: &mut App) {
        self.viewport = None;
        self.fade_timer = None;
        self.scene_key = None;
        self.cover_scene_fallback = None;
        if self.full_cover_viewport.is_none() {
            self.artwork.clear_fullscreen(cx);
        }
        for scene in [self.scene.take(), self.previous_scene.take()]
            .into_iter()
            .flatten()
        {
            scene.release(cx);
        }
        self.background.invalidate();
    }

    /// Keep only the current song's completed scene between full-player visits.
    /// No new hidden jobs or multi-song cache; in-flight results still check the viewport.
    pub fn suspend_background(&mut self, cx: &mut App) {
        self.viewport = None;
        self.fade_timer = None;
        if let Some(scene) = self.previous_scene.take() {
            scene.release(cx);
        }
        if self
            .background
            .ready
            .is_some_and(|key| key.revision != self.revision)
        {
            self.clear_background(cx);
        }
    }

    pub fn request_background(
        &mut self,
        width: f32,
        height: f32,
        fullscreen_cover: bool,
        scale_factor: f32,
        cx: &mut Context<Self>,
    ) {
        self.viewport = Some((
            width.round() as u32,
            height.round() as u32,
            fullscreen_cover,
            (scale_factor.max(1.) * 1000.).round() as u32,
        ));
        self.prepare_background(cx);
    }

    fn prepare_background(&mut self, cx: &mut Context<Self>) {
        let Some((width, height, fullscreen_cover, scale_factor_milli)) = self.viewport else {
            return;
        };
        if self.artwork.pending.is_some() {
            return;
        }
        let high_resolution_cover = fullscreen_cover
            && self.artwork.fullscreen_pixels.is_some()
            && self.cover_scene_fallback
                != Some((self.revision, width, height, scale_factor_milli));
        let fullscreen_pixels = high_resolution_cover
            .then(|| self.artwork.fullscreen_pixels.clone())
            .flatten();
        let key = crate::background::SceneKey {
            width,
            height,
            revision: self.revision,
            fullscreen_cover,
            high_resolution_cover,
            scale_factor_milli,
        };
        if !self.background.request(key) {
            return;
        }
        let pixels = self.artwork.pixels.clone();
        // GPU descriptors contain no pixel processing. Commit already-decoded
        // artwork in this render so the first frame needs no worker round trip.
        if pixels.is_some() {
            let result = crate::background::prepare_scene(
                crate::background::SceneArtwork {
                    pixels,
                    fullscreen_pixels,
                },
                key,
            );
            self.finish_background(key, result, cx);
            self.prepare_background(cx);
            return;
        }
        let prepare = cx.background_executor().spawn(async move {
            crate::background::prepare_scene(
                crate::background::SceneArtwork {
                    pixels,
                    fullscreen_pixels,
                },
                key,
            )
        });
        self.background_task = Some(cx.spawn(async move |this, cx| {
            let image = prepare.await;
            let _ = this.update(cx, |this, cx| {
                this.background_task = None;
                this.finish_background(key, image, cx);
                this.prepare_background(cx);
                cx.notify();
            });
        }));
    }

    fn finish_background(
        &mut self,
        key: crate::background::SceneKey,
        image: anyhow::Result<crate::background::ArtworkScene>,
        cx: &mut Context<Self>,
    ) {
        let can_commit = self.viewport
            == Some((
                key.width,
                key.height,
                key.fullscreen_cover,
                key.scale_factor_milli,
            ))
            && self.revision == key.revision;
        let current = self.background.finish(key, image.is_ok(), can_commit);
        match image {
            Ok(scene) if current => {
                if should_transition_scene(self.scene_key, key) {
                    if let Some(retired) = self.previous_scene.take() {
                        retired.release(cx);
                    }
                    self.previous_scene = self.scene.take();
                    self.scene_changed = std::time::Instant::now();
                    self.fade_timer = self.previous_scene.as_ref().map(|_| {
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(FADE_DURATION).await;
                            let _ = this.update(cx, |this, cx| {
                                if let Some(retired) = this.previous_scene.take() {
                                    retired.release(cx);
                                }
                                this.fade_timer = None;
                                cx.notify();
                            });
                        })
                    });
                    self.scene = Some(scene);
                } else if let Some(retired) = self.scene.replace(scene) {
                    retired.release(cx);
                }
                self.scene_key = Some(key);
                if key.high_resolution_cover {
                    self.cover_scene_fallback = None;
                }
            }
            Ok(scene) => scene.release(cx),
            Err(error) => {
                if key.high_resolution_cover {
                    self.cover_scene_fallback =
                        Some((key.revision, key.width, key.height, key.scale_factor_milli));
                    log::warn!(
                        "Cannot render detailed player cover; using bounded artwork: {error}"
                    );
                } else {
                    log::error!("Cannot render artwork background: {error}");
                }
            }
        }
    }

    pub fn frame(&self, reduce_motion: bool) -> Frame {
        let scene_alpha = if self.previous_scene.is_some() && !reduce_motion {
            Easing::CubicBezier {
                x1: 0.42,
                y1: 0.,
                x2: 0.58,
                y2: 1.,
            }
            .sample(
                (self.scene_changed.elapsed().as_secs_f32() / FADE_DURATION.as_secs_f32()).min(1.),
            )
        } else {
            1.
        };
        let cover_alpha = cover_transition_alpha(
            self.cover_changed.elapsed(),
            reduce_motion || self.previous_cover.is_none() || !self.full_player_visible,
        );
        let previous_mask = self
            .previous_scene
            .as_ref()
            .and_then(|scene| scene.fullscreen_cover.clone());
        let mask_alpha = if previous_mask.is_some() && self.previous_cover.is_some() {
            cover_alpha
        } else {
            scene_alpha
        };
        Frame {
            color: self.artwork.color,
            background: ImageBlend {
                previous: self
                    .previous_scene
                    .as_ref()
                    .map(|scene| scene.background.clone()),
                current: self.scene.as_ref().map(|scene| scene.background.clone()),
                progress: scene_alpha,
            },
            cover: ImageBlend {
                previous: self.previous_cover.clone(),
                current: self
                    .artwork
                    .fullscreen_pixels
                    .as_ref()
                    .or(self.artwork.pixels.as_ref())
                    .cloned(),
                progress: cover_alpha,
            },
            masked_cover: ImageBlend {
                previous: previous_mask,
                current: self
                    .scene
                    .as_ref()
                    .and_then(|scene| scene.fullscreen_cover.clone()),
                progress: mask_alpha,
            },
        }
    }
}

impl ArtworkImage {
    pub fn clear(&mut self, cx: &mut App) {
        // Keep in-flight decoders alive; their completion checks revision and visibility.
        self.clear_display(cx);
        self.pending = None;
        self.source_bytes = None;
        self.color = None;
    }

    fn clear_display(&mut self, cx: &mut App) {
        for image in [self.pixels.take(), self.fullscreen_pixels.take()]
            .into_iter()
            .flatten()
        {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
        self.fullscreen_edge = 0;
        self.fullscreen_revision = 0;
    }

    fn clear_fullscreen(&mut self, cx: &mut App) {
        self.fullscreen_decode = None;
        if let Some(image) = self.fullscreen_pixels.take() {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
        self.fullscreen_edge = 0;
        self.fullscreen_revision = 0;
    }
}

/// The standard and detailed rasters share one validated source decode.
pub(super) struct DecodedArtwork {
    pub pixels: Arc<RenderImage>,
    pub fullscreen_pixels: Option<Arc<RenderImage>>,
    pub color: Option<u32>,
}
fn decode(
    bytes: &[u8],
    seeds: &mut crate::palette::SeedCache,
    detail_edge: u32,
) -> anyhow::Result<DecodedArtwork> {
    let (pixels, fullscreen_pixels) = if detail_edge > BASE_ARTWORK_EDGE {
        let (pixels, detail) =
            crate::image_decode::decode_with_detail(bytes, BASE_ARTWORK_EDGE, detail_edge)?;
        (pixels, detail.map(crate::image_decode::render_image))
    } else {
        (crate::image_decode::decode(bytes, BASE_ARTWORK_EDGE)?, None)
    };
    let color = seeds.color(bytes, || {
        crate::render_probe::record(crate::render_probe::PALETTE_SAMPLE);
        crate::palette::from_pixels(&pixels)
    });
    Ok(DecodedArtwork {
        pixels: crate::image_decode::render_image(pixels),
        fullscreen_pixels,
        color,
    })
}

fn decode_fullscreen(bytes: &[u8], edge: u32) -> anyhow::Result<Option<Arc<RenderImage>>> {
    let pixels = crate::image_decode::decode(bytes, edge)?;
    if pixels.width().max(pixels.height()) <= BASE_ARTWORK_EDGE {
        return Ok(None);
    }
    Ok(Some(crate::image_decode::render_image(pixels)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_background_request_supersedes_in_flight_scene() {
        let key = |width| crate::background::SceneKey {
            width,
            height: 720,
            revision: 1,
            fullscreen_cover: false,
            high_resolution_cover: false,
            scale_factor_milli: 1000,
        };
        let (a, b) = (key(1280), key(1440));
        let mut requests = BackgroundRequests::default();

        assert!(requests.request(a));
        assert!(!requests.request(b));
        assert!(!requests.finish(a, true, true));
        assert!(requests.request(b));
        assert!(requests.finish(b, true, true));
        assert!(!requests.request(b));
    }

    #[test]
    fn detailed_cover_request_supersedes_an_in_flight_bounded_scene() {
        let bounded = crate::background::SceneKey {
            width: 2560,
            height: 1440,
            revision: 3,
            fullscreen_cover: true,
            high_resolution_cover: false,
            scale_factor_milli: 1000,
        };
        let detailed = crate::background::SceneKey {
            high_resolution_cover: true,
            scale_factor_milli: 1500,
            ..bounded
        };
        let mut requests = BackgroundRequests::default();

        assert!(requests.request(bounded));
        assert!(!requests.request(detailed));
        assert!(!requests.finish(bounded, true, true));
        assert!(requests.request(detailed));
        assert!(requests.finish(detailed, true, true));
        assert!(!requests.request(detailed));
    }

    #[test]
    fn cover_transition_is_halfway_at_250ms_and_respects_reduced_motion() {
        assert_eq!(cover_transition_alpha(std::time::Duration::ZERO, false), 0.);
        assert_eq!(
            cover_transition_alpha(std::time::Duration::from_millis(250), false),
            0.5
        );
        assert_eq!(cover_transition_alpha(FADE_DURATION, false), 1.);
        assert_eq!(cover_transition_alpha(std::time::Duration::ZERO, true), 1.);
    }

    #[test]
    fn failed_background_key_is_not_retried_until_key_changes() {
        let key = crate::background::SceneKey {
            width: 1280,
            height: 720,
            revision: 1,
            fullscreen_cover: false,
            high_resolution_cover: false,
            scale_factor_milli: 1000,
        };
        let mut requests = BackgroundRequests::default();

        assert!(requests.request(key));
        assert!(!requests.finish(key, false, false));
        assert!(!requests.request(key));
        assert!(requests.request(crate::background::SceneKey { revision: 2, ..key }));
    }

    #[test]
    fn successful_background_without_commit_can_be_requested_again() {
        let key = crate::background::SceneKey {
            width: 1280,
            height: 720,
            revision: 1,
            fullscreen_cover: false,
            high_resolution_cover: false,
            scale_factor_milli: 1000,
        };
        let mut requests = BackgroundRequests::default();

        assert!(requests.request(key));
        assert!(!requests.finish(key, true, false));
        assert!(requests.request(key));
    }

    #[test]
    fn palette_matches_color_from_encoded_rgba_input() {
        for (width, height) in [(32, 64), (97, 31), (1024, 1024), (2048, 64)] {
            let pixels = image::RgbaImage::from_fn(width, height, |x, y| {
                image::Rgba([
                    (x.wrapping_mul(13) % 256) as u8,
                    (y.wrapping_mul(29) % 256) as u8,
                    ((x + y) % 256) as u8,
                    if x % 7 == 0 { 0 } else { 255 },
                ])
            });
            let mut png = Cursor::new(Vec::new());
            pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
            let decoded_resize = image::load_from_memory(png.get_ref())
                .unwrap()
                .resize_exact(64, 64, image::imageops::FilterType::Triangle)
                .to_rgba8();
            let direct =
                image::imageops::resize(&pixels, 64, 64, image::imageops::FilterType::Triangle);
            assert_eq!(
                decoded_resize, direct,
                "RGBA sampling changed for {width}x{height}"
            );
            assert_eq!(
                crate::palette::from_pixels(&pixels),
                crate::palette::from_artwork(png.get_ref()).unwrap()
            );
        }
    }

    #[test]
    fn foreground_decode_preserves_bounds_and_gpu_channel_order() {
        let pixels = image::RgbaImage::from_pixel(4096, 32, image::Rgba([17, 63, 201, 128]));
        let mut encoded = Cursor::new(Vec::new());
        pixels
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let mut seeds = Default::default();
        let DecodedArtwork { pixels: render, .. } =
            decode(encoded.get_ref(), &mut seeds, 0).unwrap();
        assert_eq!(render.size(0).width.0, BASE_ARTWORK_EDGE as i32);
        assert_eq!(render.size(0).height.0, 8);
        assert_eq!(&render.as_bytes(0).unwrap()[..4], &[201, 63, 17, 128]);
        assert!(decode(b"invalid artwork", &mut seeds, 0).is_err());
    }

    #[test]
    fn same_revision_high_resolution_scene_replaces_in_place() {
        let base = crate::background::SceneKey {
            width: 1920,
            height: 1080,
            revision: 7,
            fullscreen_cover: true,
            high_resolution_cover: false,
            scale_factor_milli: 1000,
        };
        let detailed = crate::background::SceneKey {
            high_resolution_cover: true,
            ..base
        };
        let next_track = crate::background::SceneKey {
            revision: 8,
            ..base
        };

        assert!(should_transition_scene(None, base));
        assert!(!should_transition_scene(Some(base), detailed));
        assert!(should_transition_scene(Some(detailed), next_track));
    }

    #[test]
    fn fullscreen_detail_edge_is_zero_when_not_in_full_cover_mode() {
        let mut pipeline = Pipeline {
            full_player_visible: true,
            ..Pipeline::default()
        };
        assert_eq!(pipeline.fullscreen_detail_edge(), 0);

        pipeline.full_cover_viewport = Some((1920, 1080));
        assert!(pipeline.fullscreen_detail_edge() > BASE_ARTWORK_EDGE);
    }
}
