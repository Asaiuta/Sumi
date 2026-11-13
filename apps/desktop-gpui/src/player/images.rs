//! Player-owned decoded artwork. Cleanup never starts a GPUI asset load.
use gpui_kit::{App, Image, ImageFormat, RenderImage, Task};
use std::io::Cursor;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct ArtworkImage {
    pub pending: Option<Arc<Vec<u8>>>,
    pub source: Option<Arc<Image>>,
    pub color: Option<u32>,
    pub pixels: Option<Arc<RenderImage>>,
    pub decode: Option<Task<()>>,
}
impl ArtworkImage {
    pub fn clear(&mut self, cx: &mut App) {
        // Keep an in-flight decoder until completion; its owner starts only the latest source.
        // Pixels are decoded by our task, never admitted into App.loading_assets.
        if let Some(image) = self.pixels.take() {
            cx.drop_image(image, None);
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
pub(super) fn decode(bytes: &[u8]) -> anyhow::Result<DecodedArtwork> {
    let pixels = crate::image_decode::decode(bytes, 2048)?;
    // Borrow the normalized RGBA before the foreground owner converts it to BGRA.
    // Re-decoding its PNG used to allocate another full normalized raster.
    let color = crate::palette::from_pixels(&pixels);
    Ok(DecodedArtwork {
        pixels: crate::image_decode::render_image(pixels),
        color,
    })
}

/// The SVG scene needs encoded pixels only while the full player is visible.
/// Preserve the normalized foreground exactly; no second source decode or resize.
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
    fn palette_reuses_rgba_with_identical_legacy_sampling_and_color() {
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
            let legacy = image::load_from_memory(png.get_ref())
                .unwrap()
                .resize_exact(64, 64, image::imageops::FilterType::Triangle)
                .to_rgba8();
            let direct =
                image::imageops::resize(&pixels, 64, 64, image::imageops::FilterType::Triangle);
            assert_eq!(legacy, direct, "RGBA sampling changed for {width}x{height}");
            assert_eq!(
                crate::palette::from_pixels(&pixels),
                crate::palette::from_artwork(png.get_ref()).unwrap()
            );
            eprintln!(
                "palette eliminated full decode: {width}x{height}, {} RGBA bytes; shared source PNG {} bytes retained",
                pixels.as_raw().len(),
                png.get_ref().len()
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
        let DecodedArtwork { pixels: render, .. } = decode(encoded.get_ref()).unwrap();
        assert_eq!(render.size(0).width.0, 2048);
        assert_eq!(render.size(0).height.0, 16);
        assert_eq!(&render.as_bytes(0).unwrap()[..4], &[201, 63, 17, 128]);
        let source = encode_source(&render).unwrap();
        let background = image::load_from_memory(&source.bytes).unwrap().into_rgba8();
        assert_eq!(background.dimensions(), (2048, 16));
        assert_eq!(background.get_pixel(0, 0).0, [17, 63, 201, 128]);
        assert!(decode(b"invalid artwork").is_err());
    }
}
