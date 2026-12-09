use gpui_kit::{App, RenderImage};
#[cfg(windows)]
use gpui_kit::{DevicePixels, size};
use std::sync::Arc;

const COVER_SCALE: f32 = 1.5;
const BLUR_RADIUS: f32 = 45.;
const SATURATION: f32 = 1.2;
const BASE_COVER_EDGE: u32 = 2048;
const MAX_FULL_COVER_EDGE: u32 = 4096;
const FULL_COVER_OVERSAMPLE: f32 = 1.5;
const FULL_COVER_EDGE_BUCKET: u32 = 256;

pub struct ArtworkScene {
    pub background: Arc<RenderImage>,
    pub fullscreen_cover: Option<Arc<RenderImage>>,
}
impl ArtworkScene {
    pub fn release(self, cx: &mut App) {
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
    #[cfg(windows)]
    {
        let pixels = match artwork.pixels {
            Some(pixels) => pixels,
            None => crate::image_decode::render_image(crate::image_decode::decode(
                include_bytes!("../assets/song.jpg"),
                BASE_COVER_EDGE,
            )?),
        };
        let cover_pixels = artwork.fullscreen_pixels.unwrap_or_else(|| pixels.clone());
        let scale_factor = key.scale_factor_milli as f32 / 1000.;
        let width = key.width.max(1);
        let height = key.height.max(1);
        let physical_width = (width as f32 * scale_factor).round().max(1.) as u32;
        let physical_height = (height as f32 * scale_factor).round().max(1.) as u32;
        let scale = (640. / width.max(height) as f32).min(1.);
        let rgb = crate::theme::tokens::player::FALLBACK_BACKGROUND;
        let background = Arc::new(RenderImage::with_effect(gpui_kit::ImageEffect::Blur(
            gpui_kit::BlurredImage {
                source: pixels.clone(),
                size: output_size(width, height, 640.),
                sigma: BLUR_RADIUS * COVER_SCALE * scale,
                source_scale: COVER_SCALE,
                saturation: SATURATION,
                background: [
                    ((rgb >> 16) & 255) as f32 / 255.,
                    ((rgb >> 8) & 255) as f32 / 255.,
                    (rgb & 255) as f32 / 255.,
                ],
            },
        ))?);
        let fullscreen_cover = if key.fullscreen_cover {
            Some(Arc::new(RenderImage::with_effect(
                gpui_kit::ImageEffect::Mask(gpui_kit::MaskedImage {
                    source: cover_pixels,
                    size: output_size(
                        (physical_width as f32 * 0.6).round().max(1.) as u32,
                        physical_height,
                        fullscreen_cover_decode_edge(key.width, key.height, scale_factor) as f32,
                    ),
                    stops: vec![
                        [0., 1.],
                        [0.1, 0.98],
                        [0.22, 0.92],
                        [0.32, 0.82],
                        [0.42, 0.68],
                        [0.52, 0.52],
                        [0.62, 0.36],
                        [0.72, 0.22],
                        [0.82, 0.1],
                        [0.92, 0.03],
                        [1., 0.],
                    ],
                }),
            )?))
        } else {
            None
        };
        Ok(ArtworkScene {
            background,
            fullscreen_cover,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (artwork, key);
        anyhow::bail!("Artwork composition requires the Windows DirectX renderer")
    }
}

#[cfg(windows)]
fn output_size(width: u32, height: u32, max_edge: f32) -> gpui_kit::Size<DevicePixels> {
    let scale = (max_edge / width.max(height).max(1) as f32).min(1.);
    size(
        DevicePixels((width as f32 * scale).round().max(1.) as i32),
        DevicePixels((height as f32 * scale).round().max(1.) as i32),
    )
}

#[cfg(test)]
mod tests {
    use super::{MAX_FULL_COVER_EDGE, fullscreen_cover_decode_edge};

    #[test]
    fn fullscreen_cover_decode_edge_scales_with_the_viewport_and_stays_bounded() {
        assert_eq!(fullscreen_cover_decode_edge(1280, 800, 1.), 2048);
        assert_eq!(fullscreen_cover_decode_edge(2500, 1440, 1.), 2304);
        assert_eq!(fullscreen_cover_decode_edge(2560, 1440, 1.), 2304);
        assert_eq!(fullscreen_cover_decode_edge(2560, 1440, 1.5), 3584);
        assert_eq!(
            fullscreen_cover_decode_edge(7680, 4320, 2.),
            MAX_FULL_COVER_EDGE
        );
    }
}
