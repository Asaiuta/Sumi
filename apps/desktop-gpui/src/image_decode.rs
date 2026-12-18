//! Shared raster admission limits, checked before allocating decoded pixels.
use anyhow::{Result, ensure};
use image::ImageDecoder;
use std::io::Cursor;

const SOURCE_EDGE: u32 = 8192;
const SOURCE_PIXELS: u64 = 16 * 1024 * 1024;
const DECODE_BYTES: u64 = 64 * 1024 * 1024;

fn validate(width: u32, height: u32, decoded_bytes: u64) -> Result<()> {
    ensure!(
        width > 0
            && height > 0
            && width <= SOURCE_EDGE
            && height <= SOURCE_EDGE
            && u64::from(width) * u64::from(height) <= SOURCE_PIXELS
            && decoded_bytes <= DECODE_BYTES,
        "Artwork exceeds decoded image budget"
    );
    Ok(())
}

fn decode_source(bytes: &[u8]) -> Result<image::DynamicImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(SOURCE_EDGE);
    limits.max_image_height = Some(SOURCE_EDGE);
    limits.max_alloc = Some(DECODE_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    validate(width, height, decoder.total_bytes())?;
    let orientation = decoder.orientation()?;
    let mut decoded = image::DynamicImage::from_decoder(decoder)?;
    decoded.apply_orientation(orientation);
    Ok(decoded)
}

fn scaled_dimensions(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    if width <= max_edge && height <= max_edge {
        return (width, height);
    }
    let ratio = f64::from(max_edge) / f64::from(width.max(height));
    let target_w = (f64::from(width) * ratio).round().max(1.) as u32;
    let target_h = (f64::from(height) * ratio).round().max(1.) as u32;
    (target_w.min(max_edge), target_h.min(max_edge))
}

fn thumbnail(decoded: image::DynamicImage, edge: u32) -> image::RgbaImage {
    if decoded.width() > edge || decoded.height() > edge {
        decoded.thumbnail(edge, edge).into_rgba8()
    } else {
        decoded.into_rgba8()
    }
}

pub fn decode(bytes: &[u8], edge: u32) -> Result<image::RgbaImage> {
    Ok(thumbnail(decode_source(bytes)?, edge))
}

/// Decode one source for both the bounded player artwork and its larger full-player view.
pub fn decode_with_detail(
    bytes: &[u8],
    base_edge: u32,
    detail_edge: u32,
) -> Result<(image::RgbaImage, Option<image::RgbaImage>)> {
    anyhow::ensure!(
        detail_edge >= base_edge,
        "Detail edge must not be smaller than base edge"
    );
    let detail = thumbnail(decode_source(bytes)?, detail_edge);
    if detail.width() <= base_edge && detail.height() <= base_edge {
        return Ok((detail, None));
    }
    let (target_w, target_h) = scaled_dimensions(detail.width(), detail.height(), base_edge);
    let base = image::imageops::thumbnail(&detail, target_w, target_h);
    Ok((base, Some(detail)))
}

pub fn render_image(mut pixels: image::RgbaImage) -> std::sync::Arc<gpui_kit::RenderImage> {
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    std::sync::Arc::new(gpui_kit::RenderImage::new(vec![image::Frame::new(pixels)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_source_geometry_and_high_bit_depth_byte_budget() {
        assert!(validate(4096, 4096, 64 * 1024 * 1024).is_ok());
        assert!(validate(4096, 4096, 128 * 1024 * 1024).is_err());
        assert!(validate(8192, 4096, 64 * 1024 * 1024).is_err());
        let pixels = image::RgbaImage::new(SOURCE_EDGE + 1, 1);
        let mut encoded = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(pixels)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        assert!(decode(encoded.get_ref(), 320).is_err());
    }

    #[test]
    fn detail_decode_reuses_one_source_and_avoids_duplicate_small_rasters() {
        let pixels = image::RgbaImage::from_pixel(128, 64, image::Rgba([20, 40, 60, 255]));
        let mut encoded = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(pixels)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();

        let (base, detail) = decode_with_detail(encoded.get_ref(), 32, 64).unwrap();
        assert_eq!((base.width(), base.height()), (32, 16));
        assert_eq!(
            detail.map(|image| (image.width(), image.height())),
            Some((64, 32))
        );

        let (base, detail) = decode_with_detail(encoded.get_ref(), 128, 256).unwrap();
        assert_eq!((base.width(), base.height()), (128, 64));
        assert!(detail.is_none());
    }
}
