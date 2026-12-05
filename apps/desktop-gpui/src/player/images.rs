//! Player-owned decoded artwork. Cleanup never starts a GPUI asset load.
#[cfg(any(not(windows), test))]
use gpui_kit::ImageFormat;
use gpui_kit::base::motion::Easing;
use gpui_kit::{App, Context, Image, RenderImage, Task};
#[cfg(any(not(windows), test))]
use std::io::Cursor;
use std::sync::Arc;

#[derive(Default)]
struct ArtworkImage {
    pending: Option<Arc<[u8]>>,
    source: Option<Arc<Image>>,
    color: Option<u32>,
    pixels: Option<Arc<RenderImage>>,
    decode: Option<Task<()>>,
}

/// Owns decoded foreground pixels and every scene derived from the same artwork revision.
pub(super) struct Pipeline {
    artwork: ArtworkImage,
    seeds: crate::palette::SeedCache,
    revision: u64,
    scene: Option<crate::background::ArtworkScene>,
    previous_scene: Option<crate::background::ArtworkScene>,
    scene_changed: std::time::Instant,
    background: BackgroundRequests,
    background_task: Option<Task<()>>,
    fade_timer: Option<Task<()>>,
    viewport: Option<(u32, u32, bool)>,
}

pub(super) struct Frame {
    pub color: Option<u32>,
    pub images: [Option<Arc<RenderImage>>; 4],
    pub scene_alpha: f32,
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

impl Default for Pipeline {
    fn default() -> Self {
        Self {
            artwork: ArtworkImage::default(),
            seeds: Default::default(),
            revision: 0,
            scene: None,
            previous_scene: None,
            scene_changed: std::time::Instant::now(),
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
        self.artwork.clear(cx);
        if !artwork.pending && artwork.bytes.is_empty() {
            crate::theme::update_cover(None, cx);
        }
        if !keep_background || self.viewport.is_none() {
            self.clear_background(cx);
        }
        self.artwork.pending = (!artwork.bytes.is_empty()).then(|| artwork.bytes.clone());
        self.decode_artwork(cx);
    }

    fn decode_artwork(&mut self, cx: &mut Context<Self>) {
        if self.artwork.decode.is_some() {
            return;
        }
        let Some(bytes) = self.artwork.pending.clone() else {
            return;
        };
        let revision = self.revision;
        let mut seeds = std::mem::take(&mut self.seeds);
        let work = cx.background_executor().spawn(async move {
            let decoded = decode(&bytes, &mut seeds);
            (decoded, seeds)
        });
        self.artwork.decode = Some(cx.spawn(async move |this, cx| {
            let (result, seeds) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.seeds = seeds;
                this.artwork.decode = None;
                if this.revision != revision {
                    this.decode_artwork(cx);
                    return;
                }
                this.artwork.pending = None;
                match result {
                    Ok(artwork) => {
                        this.artwork.color = artwork.color;
                        crate::theme::update_cover(artwork.color, cx);
                        this.artwork.pixels = Some(artwork.pixels);
                    }
                    Err(error) => {
                        crate::theme::update_cover(None, cx);
                        log::error!("Cannot decode player artwork: {error}");
                    }
                }
                this.prepare_background(cx);
                cx.notify();
            });
        }));
    }

    pub fn clear_background(&mut self, cx: &mut App) {
        self.viewport = None;
        self.fade_timer = None;
        for scene in [self.scene.take(), self.previous_scene.take()]
            .into_iter()
            .flatten()
        {
            scene.release(cx);
        }
        self.artwork.source = None;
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
        cx: &mut Context<Self>,
    ) {
        self.viewport = Some((
            width.round() as u32,
            height.round() as u32,
            fullscreen_cover,
        ));
        self.prepare_background(cx);
    }

    fn prepare_background(&mut self, cx: &mut Context<Self>) {
        let Some((width, height, fullscreen_cover)) = self.viewport else {
            return;
        };
        if self.artwork.pending.is_some() {
            return;
        }
        let key = crate::background::SceneKey {
            width,
            height,
            revision: self.revision,
            fullscreen_cover,
        };
        if !self.background.request(key) {
            return;
        }
        let source = self.artwork.source.clone();
        let pixels = self.artwork.pixels.clone();
        let renderer = cx.svg_renderer();
        // GPU descriptors contain no pixel processing. Commit already-decoded
        // artwork in this render so the first frame needs no worker round trip.
        #[cfg(windows)]
        if pixels.is_some() {
            let result = crate::background::prepare_scene(None, pixels, key, renderer)
                .map(|scene| (scene, None));
            self.finish_background(key, result, cx);
            return;
        }
        let prepare = cx.background_executor().spawn(async move {
            #[cfg(not(windows))]
            let source = match source {
                Some(source) => Some(source),
                None => pixels.as_deref().map(encode_source).transpose()?,
            };
            crate::background::prepare_scene(source.clone(), pixels, key, renderer)
                .map(|scene| (scene, source))
        });
        self.background_task = Some(cx.spawn(async move |this, cx| {
            let image = prepare.await;
            let _ = this.update(cx, |this, cx| {
                this.background_task = None;
                this.finish_background(key, image, cx);
                // Start only the latest viewport/artwork after actual completion.
                this.prepare_background(cx);
                cx.notify();
            });
        }));
    }

    fn finish_background(
        &mut self,
        key: crate::background::SceneKey,
        image: anyhow::Result<(crate::background::ArtworkScene, Option<Arc<Image>>)>,
        cx: &mut Context<Self>,
    ) {
        let can_commit = self.viewport == Some((key.width, key.height, key.fullscreen_cover))
            && self.revision == key.revision;
        let current = self.background.finish(key, image.is_ok(), can_commit);
        match image {
            Ok((scene, source)) if current => {
                self.artwork.source = source;
                if let Some(retired) = self.previous_scene.take() {
                    retired.release(cx);
                }
                self.previous_scene = self.scene.take();
                self.scene_changed = std::time::Instant::now();
                self.scene = Some(scene);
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
            }
            Ok((scene, _)) => scene.release(cx),
            Err(error) => log::error!("Cannot render artwork background: {error}"),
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
        Frame {
            color: self.artwork.color,
            images: [
                self.previous_scene.as_ref().map(|s| s.background.clone()),
                self.scene.as_ref().map(|s| s.background.clone()),
                self.scene.as_ref().and_then(|s| s.fullscreen_cover.clone()),
                self.artwork.pixels.clone(),
            ],
            scene_alpha,
        }
    }
}

impl ArtworkImage {
    pub fn clear(&mut self, cx: &mut App) {
        // Keep an in-flight decoder until completion; its owner starts only the latest source.
        // Pixels are decoded by our task, never admitted into App.loading_assets.
        if let Some(image) = self.pixels.take() {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
        self.source = None;
        self.color = None;
        self.pending = None;
    }
}

/// One bounded normalized raster supplies both foreground and background.
pub(super) struct DecodedArtwork {
    pub pixels: Arc<RenderImage>,
    pub color: Option<u32>,
}
fn decode(bytes: &[u8], seeds: &mut crate::palette::SeedCache) -> anyhow::Result<DecodedArtwork> {
    let pixels = crate::image_decode::decode(bytes, 2048)?;
    // Borrow the normalized RGBA before the foreground owner converts it to BGRA.
    // Re-decoding its PNG used to allocate another full normalized raster.
    let color = seeds.color(bytes, || {
        crate::render_probe::record(crate::render_probe::PALETTE_SAMPLE);
        crate::palette::from_pixels(&pixels)
    });
    Ok(DecodedArtwork {
        pixels: crate::image_decode::render_image(pixels),
        color,
    })
}

/// Encode normalized pixels on demand for the mask or non-Windows SVG path.
/// Preserve the normalized foreground exactly; no second source decode or resize.
#[cfg(any(not(windows), test))]
pub(super) fn encode_source(pixels: &RenderImage) -> anyhow::Result<Arc<Image>> {
    let size = pixels.size(0);
    let mut bytes = pixels
        .as_bytes(0)
        .ok_or_else(|| anyhow::anyhow!("Missing artwork frame"))?
        .to_vec();
    for pixel in bytes.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let rgba = image::RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, bytes)
        .ok_or_else(|| anyhow::anyhow!("Invalid artwork dimensions"))?;
    let mut encoded = Cursor::new(Vec::new());
    rgba.write_to(&mut encoded, image::ImageFormat::Png)?;
    Ok(Arc::new(Image::from_bytes(
        ImageFormat::Png,
        encoded.into_inner(),
    )))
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
    fn failed_background_key_is_not_retried_until_key_changes() {
        let key = crate::background::SceneKey {
            width: 1280,
            height: 720,
            revision: 1,
            fullscreen_cover: false,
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
    fn foreground_and_background_share_bounded_color_correct_artwork() {
        let pixels = image::RgbaImage::from_pixel(4096, 32, image::Rgba([17, 63, 201, 128]));
        let mut encoded = Cursor::new(Vec::new());
        pixels
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let mut seeds = Default::default();
        let DecodedArtwork { pixels: render, .. } = decode(encoded.get_ref(), &mut seeds).unwrap();
        assert_eq!(render.size(0).width.0, 2048);
        assert_eq!(render.size(0).height.0, 16);
        assert_eq!(&render.as_bytes(0).unwrap()[..4], &[201, 63, 17, 128]);
        let source = encode_source(&render).unwrap();
        let background = image::load_from_memory(&source.bytes).unwrap().into_rgba8();
        assert_eq!(background.dimensions(), (2048, 16));
        assert_eq!(background.get_pixel(0, 0).0, [17, 63, 201, 128]);
        assert!(decode(b"invalid artwork", &mut seeds).is_err());
    }
}
