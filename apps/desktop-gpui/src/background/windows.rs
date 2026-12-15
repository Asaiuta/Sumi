use super::{ArtworkScene, BASE_COVER_EDGE, SceneArtwork, SceneKey, fullscreen_cover_decode_edge};
use gpui_kit::{DevicePixels, RenderImage, size};
use std::sync::Arc;

const COVER_SCALE: f32 = 1.5;
const BLUR_RADIUS: f32 = 45.;
const SATURATION: f32 = 1.2;

pub(super) fn prepare_scene(artwork: SceneArtwork, key: SceneKey) -> anyhow::Result<ArtworkScene> {
    let pixels = match artwork.pixels {
        Some(pixels) => pixels,
        None => crate::image_decode::render_image(crate::image_decode::decode(
            include_bytes!("../../assets/song.jpg"),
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
        owns_images: true,
    })
}

fn output_size(width: u32, height: u32, max_edge: f32) -> gpui_kit::Size<DevicePixels> {
    let scale = (max_edge / width.max(height).max(1) as f32).min(1.);
    size(
        DevicePixels((width as f32 * scale).round().max(1.) as i32),
        DevicePixels((height as f32 * scale).round().max(1.) as i32),
    )
}
