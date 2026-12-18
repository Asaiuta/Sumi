use gpui_kit::{App, RenderImage};
use std::sync::Arc;

#[cfg(any(not(windows), test))]
mod portable;
#[cfg(windows)]
mod windows;
#[cfg(not(windows))]
use portable::prepare_scene as prepare_for_platform;
#[cfg(windows)]
use windows::prepare_scene as prepare_for_platform;

pub(crate) const BASE_COVER_EDGE: u32 = 1024;
const MAX_FULL_COVER_EDGE: u32 = 2048;
const FULL_COVER_OVERSAMPLE: f32 = 1.5;
const FULL_COVER_EDGE_BUCKET: u32 = 256;

pub struct ArtworkScene {
    pub background: Arc<RenderImage>,
    pub fullscreen_cover: Option<Arc<RenderImage>>,
    owns_images: bool,
}
impl ArtworkScene {
    pub fn release(self, cx: &mut App) {
        if !self.owns_images {
            return;
        }
        // A rendering window is temporarily absent from App.windows. Release
        // after the update so drop_image reaches that window's atlas as well.
        cx.defer(move |cx| {
            cx.drop_image(self.background, None);
            if let Some(image) = self.fullscreen_cover {
                cx.drop_image(image, None);
            }
        });
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct SceneKey {
    pub width: u32,
    pub height: u32,
    pub revision: u64,
    pub fullscreen_cover: bool,
    pub high_resolution_cover: bool,
    pub scale_factor_milli: u32,
}

/// Keeps the bounded backdrop input separate from the optional detailed foreground cover.
pub struct SceneArtwork {
    pub pixels: Option<Arc<RenderImage>>,
    pub fullscreen_pixels: Option<Arc<RenderImage>>,
}

pub fn fullscreen_cover_decode_edge(width: u32, height: u32, scale_factor: f32) -> u32 {
    let scale_factor = scale_factor.max(1.);
    let width = (width as f32 * scale_factor).round();
    let height = (height as f32 * scale_factor).round();
    let cover_width = (width * 0.6).round();
    let target_edge = (cover_width.max(height) * FULL_COVER_OVERSAMPLE).ceil() as u32;
    target_edge
        .div_ceil(FULL_COVER_EDGE_BUCKET)
        .saturating_mul(FULL_COVER_EDGE_BUCKET)
        .clamp(BASE_COVER_EDGE, MAX_FULL_COVER_EDGE)
}

pub fn prepare_scene(artwork: SceneArtwork, key: SceneKey) -> anyhow::Result<ArtworkScene> {
    prepare_for_platform(artwork, key)
}

#[cfg(test)]
mod tests {
    use super::{MAX_FULL_COVER_EDGE, fullscreen_cover_decode_edge};

    #[test]
    fn fullscreen_cover_decode_edge_scales_with_the_viewport_and_stays_bounded() {
        assert_eq!(fullscreen_cover_decode_edge(640, 400, 1.), 1024);
        assert_eq!(fullscreen_cover_decode_edge(1280, 800, 1.), 1280);
        assert_eq!(fullscreen_cover_decode_edge(1920, 1080, 1.), 1792);
        assert_eq!(
            fullscreen_cover_decode_edge(2560, 1440, 1.),
            MAX_FULL_COVER_EDGE
        );
        assert_eq!(
            fullscreen_cover_decode_edge(7680, 4320, 2.),
            MAX_FULL_COVER_EDGE
        );
    }
}
