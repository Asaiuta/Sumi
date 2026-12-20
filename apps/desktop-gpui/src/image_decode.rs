//! Shared raster admission limits, checked before allocating decoded pixels.
use anyhow::{Result, ensure};
use image::ImageDecoder;
use sha2::{Digest, Sha256};
use std::io::Cursor;
use std::sync::{Condvar, Mutex};

const SOURCE_EDGE: u32 = 8192;
const SOURCE_PIXELS: u64 = 16 * 1024 * 1024;
const DECODE_BYTES: u64 = 64 * 1024 * 1024;

const MAX_DECODE_JOBS: usize = 3;
const TOTAL_DECODE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Default)]
struct Usage {
    jobs: usize,
    bytes: u64,
}

impl Usage {
    fn fits(&self, bytes: u64) -> bool {
        self.jobs < MAX_DECODE_JOBS && bytes <= TOTAL_DECODE_BYTES - self.bytes
    }
}

#[derive(Default)]
struct DecodeBudget {
    usage: Mutex<Usage>,
    available: Condvar,
}

struct Reservation<'a> {
    budget: &'a DecodeBudget,
    bytes: u64,
}

impl DecodeBudget {
    fn reserve(&self, bytes: u64) -> Reservation<'_> {
        debug_assert!(bytes <= DECODE_BYTES);
        let mut usage = self
            .available
            .wait_while(self.usage.lock().unwrap(), |usage| !usage.fits(bytes))
            .unwrap();
        usage.jobs += 1;
        usage.bytes += bytes;
        Reservation {
            budget: self,
            bytes,
        }
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut usage = self.budget.usage.lock().unwrap();
        usage.jobs -= 1;
        usage.bytes -= self.bytes;
        self.budget.available.notify_all();
    }
}

static BUDGET: std::sync::LazyLock<DecodeBudget> = std::sync::LazyLock::new(DecodeBudget::default);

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

fn decode_source<T>(bytes: &[u8], finish: impl FnOnce(image::DynamicImage) -> T) -> Result<T> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(SOURCE_EDGE);
    limits.max_image_height = Some(SOURCE_EDGE);
    limits.max_alloc = Some(DECODE_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    validate(width, height, decoder.total_bytes())?;
    // Charge the larger of native and RGBA pixel storage until the source
    // has been consumed, including orientation and thumbnail generation.
    let charge = decoder
        .total_bytes()
        .max(u64::from(width) * u64::from(height) * 4);
    let _reservation = BUDGET.reserve(charge);
    let orientation = decoder.orientation()?;
    let mut decoded = image::DynamicImage::from_decoder(decoder)?;
    decoded.apply_orientation(orientation);
    Ok(finish(decoded))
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
    decode_source(bytes, |source| thumbnail(source, edge))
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
    decode_source(bytes, |source| {
        let detail = thumbnail(source, detail_edge);
        if detail.width() <= base_edge && detail.height() <= base_edge {
            return (detail, None);
        }
        let (target_w, target_h) = scaled_dimensions(detail.width(), detail.height(), base_edge);
        let base = image::imageops::thumbnail(&detail, target_w, target_h);
        (base, Some(detail))
    })
}

// One standard raster (at most 4 MiB) shared by the player, island and taskbar.
// Never retain encoded bytes or full-screen detail. Only background workers enter here.
struct PlaybackRaster {
    digest: [u8; 32],
    base: image::RgbaImage,
}

static PLAYBACK: Mutex<Option<PlaybackRaster>> = Mutex::new(None);

pub fn playback_artwork(
    bytes: &[u8],
    detail_edge: u32,
) -> Result<(image::RgbaImage, Option<image::RgbaImage>)> {
    let edge = crate::background::BASE_COVER_EDGE;
    let digest = Sha256::digest(bytes).into();
    let mut cached = PLAYBACK.lock().unwrap();
    if detail_edge <= edge
        && let Some(hit) = cached.as_ref().filter(|hit| hit.digest == digest)
    {
        return Ok((hit.base.clone(), None));
    }
    let (base, detail) = decode_with_detail(bytes, edge, detail_edge.max(edge))?;
    *cached = Some(PlaybackRaster {
        digest,
        base: base.clone(),
    });
    Ok((base, detail))
}

pub fn playback_thumbnail(bytes: &[u8], edge: u32) -> Result<image::RgbaImage> {
    let base_edge = crate::background::BASE_COVER_EDGE;
    if edge > base_edge {
        return decode(bytes, edge);
    }
    let digest = Sha256::digest(bytes).into();
    let mut cached = PLAYBACK.lock().unwrap();
    if cached.as_ref().is_none_or(|hit| hit.digest != digest) {
        *cached = Some(PlaybackRaster {
            digest,
            base: decode(bytes, base_edge)?,
        });
    }
    let base = &cached.as_ref().unwrap().base;
    let (w, h) = scaled_dimensions(base.width(), base.height(), edge);
    if (w, h) == base.dimensions() {
        return Ok(base.clone());
    }
    Ok(image::imageops::thumbnail(base, w, h))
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
    fn decode_reservations_enforce_both_limits_and_return_capacity() {
        let budget = DecodeBudget::default();
        let a = budget.reserve(DECODE_BYTES);
        let b = budget.reserve(DECODE_BYTES);
        assert!(!budget.usage.lock().unwrap().fits(1));
        drop(a);
        let c = budget.reserve(1);
        let d = budget.reserve(1);
        assert!(!budget.usage.lock().unwrap().fits(1));
        drop((b, c, d));
        let usage = budget.usage.lock().unwrap();
        assert_eq!((usage.jobs, usage.bytes), (0, 0));
    }

    #[test]
    fn playback_derivatives_follow_source_and_keep_channel_order() {
        for color in [23, 101, 23] {
            let pixels = image::RgbaImage::from_pixel(64, 32, image::Rgba([color, 10, 2, 255]));
            let mut bytes = Cursor::new(Vec::new());
            pixels
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            let (base, _) = playback_artwork(bytes.get_ref(), 0).unwrap();
            assert_eq!(base, pixels);
            let small = playback_thumbnail(bytes.get_ref(), 16).unwrap();
            assert_eq!(small.dimensions(), (16, 8));
            assert_eq!(small.get_pixel(0, 0)[0], color);
        }
    }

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
