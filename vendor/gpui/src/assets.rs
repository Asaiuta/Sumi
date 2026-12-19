use crate::{DevicePixels, Pixels, Result, SharedString, Size, size};
use smallvec::SmallVec;

use image::{Delay, Frame};
use std::{
    borrow::Cow,
    fmt,
    hash::Hash,
    sync::Arc,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};

/// A source of assets for this app to use.
pub trait AssetSource: 'static + Send + Sync {
    /// Load the given asset from the source path.
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>>;

    /// List the assets at the given path.
    fn list(&self, path: &str) -> Result<Vec<SharedString>>;
}

impl AssetSource for () {
    fn load(&self, _path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(None)
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

/// A unique identifier for the image cache
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ImageId(pub usize);

#[derive(PartialEq, Eq, Hash, Clone, Copy)]
#[expect(missing_docs)]
pub struct RenderImageParams {
    pub image_id: ImageId,
    pub frame_index: usize,
}

/// A cached and processed image, in BGRA format
pub struct RenderImage {
    /// The ID associated with this image
    pub id: ImageId,
    /// The scale factor of this image on render.
    pub(crate) scale_factor: f32,
    data: SmallVec<[Frame; 1]>,
    effect: Option<ImageEffect>,
}

/// A lazily realized image on the platform's rendering device.
#[derive(Clone, Debug)]
pub enum ImageEffect {
    /// Opaque blurred artwork.
    Blur(BlurredImage),
    /// Center-cropped artwork with a horizontal alpha gradient.
    Mask(MaskedImage),
}

impl ImageEffect {
    /// Decoded pixels retained for device reconstruction.
    pub fn source(&self) -> &Arc<RenderImage> {
        match self {
            Self::Blur(v) => &v.source,
            Self::Mask(v) => &v.source,
        }
    }
    /// Bounded output size.
    pub fn size(&self) -> Size<DevicePixels> {
        match self {
            Self::Blur(v) => v.size,
            Self::Mask(v) => v.size,
        }
    }
    /// Validate before allocating any device resources.
    pub fn validate(&self) -> Result<()> {
        const MAX_BLUR_EDGE: i32 = 2048;
        const MAX_MASK_EDGE: i32 = 4096;
        const MAX_MASK_PIXELS: u64 = 16 * 1024 * 1024;

        let size = self.size();
        let source = self.source();
        anyhow::ensure!(
            size.width.0 > 0
                && size.height.0 > 0
                && source.effect.is_none()
                && source.size(0).width.0 > 0
                && source.size(0).height.0 > 0
                && source.as_bytes(0).is_some(),
            "Invalid image-effect geometry or source"
        );
        match self {
            Self::Blur(v) => anyhow::ensure!(
                size.width.0 <= MAX_BLUR_EDGE
                    && size.height.0 <= MAX_BLUR_EDGE
                    && (0.0..=128.0).contains(&v.sigma)
                    && (1.0..=4.0).contains(&v.source_scale)
                    && (0.0..=4.0).contains(&v.saturation)
                    && v.background.iter().all(|v| (0.0..=1.0).contains(v)),
                "Invalid blur parameters"
            ),
            Self::Mask(v) => anyhow::ensure!(
                size.width.0 <= MAX_MASK_EDGE
                    && size.height.0 <= MAX_MASK_EDGE
                    && u64::from(size.width.0 as u32) * u64::from(size.height.0 as u32)
                        <= MAX_MASK_PIXELS
                    && (2..=16).contains(&v.stops.len())
                    && v.stops.first().is_some_and(|p| p[0] == 0.)
                    && v.stops.last().is_some_and(|p| p[0] == 1.)
                    && v.stops.iter().flatten().all(|v| (0.0..=1.0).contains(v))
                    && v.stops.windows(2).all(|p| p[0][0] < p[1][0]),
                "Invalid alpha-mask stops"
            ),
        }
        Ok(())
    }
}

/// A horizontal, piecewise-linear alpha mask after centered object-fit cropping.
#[derive(Clone, Debug)]
pub struct MaskedImage {
    /// Straight-alpha BGRA pixels.
    pub source: Arc<RenderImage>,
    /// Output dimensions, each in 1..=4096 and at most 16 megapixels total.
    pub size: Size<DevicePixels>,
    /// 2..=16 strictly increasing [position, alpha] pairs, from position 0 to 1.
    pub stops: Vec<[f32; 2]>,
}

/// A lazily rendered, bounded image effect. Pixels remain on the rendering device.
/// The source is straight-alpha BGRA, as for ordinary `RenderImage` frames.
#[derive(Clone, Debug)]
pub struct BlurredImage {
    /// Decoded source, retained for device-loss reconstruction.
    pub source: Arc<RenderImage>,
    /// Output dimensions, independent of source resolution.
    pub size: Size<DevicePixels>,
    /// Gaussian standard deviation in output pixels.
    pub sigma: f32,
    /// Centered object-fit-cover scale relative to the output rectangle.
    pub source_scale: f32,
    /// Saturation applied in sRGB after filtering.
    pub saturation: f32,
    /// Opaque sRGB background used to composite transparent source pixels.
    pub background: [f32; 3],
}

impl PartialEq for RenderImage {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for RenderImage {}

impl RenderImage {
    /// Create a new image from the given data.
    pub fn new(data: impl Into<SmallVec<[Frame; 1]>>) -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

        Self {
            id: ImageId(NEXT_ID.fetch_add(1, SeqCst)),
            scale_factor: 1.0,
            data: data.into(),
            effect: None,
        }
    }

    /// Create a GPU image effect without allocating output pixels on the CPU.
    /// Backends without image-effect support return a paint error.
    pub fn with_effect(effect: ImageEffect) -> Result<Self> {
        effect.validate()?;
        let mut image = Self::new(SmallVec::new());
        image.effect = Some(effect);
        Ok(image)
    }

    /// The image effect to realize on the GPU, if present.
    pub fn effect(&self) -> Option<&ImageEffect> {
        self.effect.as_ref()
    }

    /// Convert this image into a byte slice.
    pub fn as_bytes(&self, frame_index: usize) -> Option<&[u8]> {
        self.data
            .get(frame_index)
            .map(|frame| frame.buffer().as_raw().as_slice())
    }

    /// Get the size of this image, in pixels.
    pub fn size(&self, frame_index: usize) -> Size<DevicePixels> {
        if let Some(effect) = &self.effect {
            return if frame_index == 0 {
                effect.size()
            } else {
                Size::default()
            };
        }
        self.data
            .get(frame_index)
            .map(|frame| {
                let (width, height) = frame.buffer().dimensions();
                size(width.into(), height.into())
            })
            .unwrap_or_default()
    }

    /// Get the size of this image, in pixels for display, adjusted for the scale factor.
    pub(crate) fn render_size(&self, frame_index: usize) -> Size<Pixels> {
        self.size(frame_index)
            .map(|v| (v.0 as f32 / self.scale_factor).into())
    }

    /// Get the delay of this frame from the previous
    pub fn delay(&self, frame_index: usize) -> Delay {
        self.data
            .get(frame_index)
            .map(|frame| frame.delay())
            .unwrap_or(Delay::from_numer_denom_ms(100, 1))
    }

    /// Get the number of frames for this image.
    pub fn frame_count(&self) -> usize {
        if self.effect.is_some() {
            1
        } else {
            self.data.len()
        }
    }
}

impl fmt::Debug for RenderImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageData")
            .field("id", &self.id)
            .field("size", &self.data.first().map(|f| f.buffer().dimensions()))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smallvec::SmallVec;

    #[test]
    fn empty_render_image_does_not_panic() {
        let image = RenderImage::new(SmallVec::new());
        assert_eq!(image.frame_count(), 0);
        assert_eq!(image.size(0), Size::default());
        assert_eq!(image.as_bytes(0), None);
        assert_eq!(image.render_size(0), Size::default());
        assert_eq!(image.delay(0), Delay::from_numer_denom_ms(100, 1));
        let _ = format!("{image:?}");
    }

    #[test]
    fn masked_images_allow_bounded_high_resolution_output_only() {
        let source = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::new(16, 16),
        )]));
        let stops = vec![[0., 1.], [1., 0.]];
        let mask = |width, height| {
            ImageEffect::Mask(MaskedImage {
                source: source.clone(),
                size: size(DevicePixels(width), DevicePixels(height)),
                stops: stops.clone(),
            })
        };

        assert!(mask(4096, 4096).validate().is_ok());
        assert!(mask(4097, 1).validate().is_err());
        assert!(mask(4096, 4097).validate().is_err());
    }
}
