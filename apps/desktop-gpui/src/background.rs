#[cfg(any(not(windows), test))]
use base64::{Engine, engine::general_purpose::STANDARD};
#[cfg(any(not(windows), test))]
use gpui_kit::SvgSize;
use gpui_kit::{App, DevicePixels, Image, RenderImage, SvgRenderer, size};
use std::sync::Arc;

const COVER_SCALE: f32 = 1.5;
const BLUR_RADIUS: f32 = 45.;
const SATURATION: f32 = 1.2;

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
}

pub fn prepare_scene(
    source: Option<Arc<Image>>,
    pixels: Option<Arc<RenderImage>>,
    key: SceneKey,
    renderer: SvgRenderer,
) -> anyhow::Result<ArtworkScene> {
    #[cfg(windows)]
    {
        let _ = (source, renderer);
        let pixels = match pixels {
            Some(pixels) => pixels,
            None => crate::image_decode::render_image(crate::image_decode::decode(
                include_bytes!("../assets/song.jpg"),
                2048,
            )?),
        };
        let width = key.width.max(1);
        let height = key.height.max(1);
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
                    source: pixels,
                    size: output_size((width as f32 * 0.6).round().max(1.) as u32, height, 2048.),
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
        let _ = pixels;
        let uri = image_uri(source.as_deref());
        let fullscreen_cover = if key.fullscreen_cover {
            Some(render_fullscreen_cover(
                &uri, key.width, key.height, &renderer,
            )?)
        } else {
            None
        };
        let background = render_background_uri(&uri, key.width, key.height, renderer)?;
        Ok(ArtworkScene {
            background,
            fullscreen_cover,
        })
    }
}

fn output_size(width: u32, height: u32, max_edge: f32) -> gpui_kit::Size<DevicePixels> {
    let scale = (max_edge / width.max(height).max(1) as f32).min(1.);
    size(
        DevicePixels((width as f32 * scale).round().max(1.) as i32),
        DevicePixels((height as f32 * scale).round().max(1.) as i32),
    )
}

#[cfg(any(not(windows), test))]
fn image_uri(source: Option<&Image>) -> String {
    let (bytes, mime) = source
        .map(|image| (image.bytes.as_slice(), image.format.mime_type()))
        .unwrap_or((include_bytes!("../assets/song.jpg"), "image/jpeg"));
    format!("data:{mime};base64,{}", STANDARD.encode(bytes))
}

/// Apply the reference's alpha mask after object-fit cropping. This texture is
/// produced once per artwork/viewport, never by repainting interface captures.
#[cfg(any(not(windows), test))]
fn render_fullscreen_cover(
    uri: &str,
    width: u32,
    height: u32,
    renderer: &SvgRenderer,
) -> anyhow::Result<Arc<RenderImage>> {
    let width = (width as f32 * 0.6).round().max(1.) as u32;
    let height = height.max(1);
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}">
<defs><linearGradient id="fade"><stop offset="0" stop-color="white"/><stop offset=".1" stop-color="white" stop-opacity=".98"/><stop offset=".22" stop-color="white" stop-opacity=".92"/><stop offset=".32" stop-color="white" stop-opacity=".82"/><stop offset=".42" stop-color="white" stop-opacity=".68"/><stop offset=".52" stop-color="white" stop-opacity=".52"/><stop offset=".62" stop-color="white" stop-opacity=".36"/><stop offset=".72" stop-color="white" stop-opacity=".22"/><stop offset=".82" stop-color="white" stop-opacity=".1"/><stop offset=".92" stop-color="white" stop-opacity=".03"/><stop offset="1" stop-color="white" stop-opacity="0"/></linearGradient><mask id="mask"><rect width="100%" height="100%" fill="url(#fade)"/></mask></defs>
<image width="{width}" height="{height}" preserveAspectRatio="xMidYMid slice" mask="url(#mask)" xlink:href="{uri}"/></svg>"##
    );
    rasterize(&svg, width, height, 2048., renderer)
}

/// Reproduce FullPlayerBackground's blur treatment from the original artwork.
/// The SVG renderer applies the reference blur and saturation in sRGB.
#[cfg(any(not(windows), test))]
fn blurred_artwork(uri: &str, width: u32, height: u32) -> String {
    let image_width = width as f32 * COVER_SCALE;
    let image_height = height as f32 * COVER_SCALE;
    let x = (width as f32 - image_width) * 0.5;
    let y = (height as f32 - image_height) * 0.5;
    // Next scales the object-fit cover and blur(45px) together by 1.5.
    let sigma = BLUR_RADIUS * COVER_SCALE;
    // usvg clamps saturate filters to 1. Use the equivalent sRGB matrix.
    let [r, g, b] = [0.213, 0.715, 0.072].map(|luminance| luminance * (1. - SATURATION));
    let red = r + SATURATION;
    let green = g + SATURATION;
    let blue = b + SATURATION;
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" viewBox="0 0 {width} {height}">
<defs><filter id="blur" x="-50%" y="-50%" width="200%" height="200%" color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="{sigma}"/><feColorMatrix type="matrix" values="{red} {g} {b} 0 0 {r} {green} {b} 0 0 {r} {g} {blue} 0 0 0 0 0 1 0"/></filter></defs>
<rect width="100%" height="100%" fill="#14141c"/><image x="{x}" y="{y}" width="{image_width}" height="{image_height}" preserveAspectRatio="xMidYMid slice" filter="url(#blur)" xlink:href="{uri}"/></svg>"##
    );
    svg
}

#[cfg(test)]
fn render_background(
    source: Option<Arc<Image>>,
    width: u32,
    height: u32,
    renderer: SvgRenderer,
) -> anyhow::Result<Arc<RenderImage>> {
    render_background_uri(&image_uri(source.as_deref()), width, height, renderer)
}
#[cfg(any(not(windows), test))]
fn render_background_uri(
    uri: &str,
    width: u32,
    height: u32,
    renderer: SvgRenderer,
) -> anyhow::Result<Arc<RenderImage>> {
    let width = width.max(1);
    let height = height.max(1);
    let svg = blurred_artwork(uri, width, height);
    // The source is already blurred by 67.5 logical pixels. Rasterize that smooth
    // field at bounded resolution instead of GPUI's 2x icon supersampling size.
    // The original artwork used by the foreground cover retains full resolution.
    rasterize(&svg, width, height, 640., &renderer)
}

#[cfg(any(not(windows), test))]
fn rasterize(
    svg: &str,
    width: u32,
    height: u32,
    max_edge: f32,
    renderer: &SvgRenderer,
) -> anyhow::Result<Arc<RenderImage>> {
    let parsed = renderer.parse_svg(svg.as_bytes())?;
    Ok(renderer.render_parsed(
        &parsed,
        SvgSize::ExactSize(output_size(width, height, max_edge)),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{ImageFormat, SvgRenderer};

    #[test]
    fn default_background_decodes_to_nonuniform_opaque_pixels() {
        let renderer = SvgRenderer::new(Arc::new(crate::assets::Assets));
        let image = render_background(None, 1220, 780, renderer)
            .expect("decode the production background SVG");
        assert!(image.size(0).width.0 <= 640 && image.size(0).height.0 <= 640);
        let pixels = image.as_bytes(0).expect("background frame");
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[3] == 255)
        );
        let range = pixels.as_chunks::<4>().0.iter().map(|pixel| pixel[0]);
        assert!(range.clone().max().unwrap() - range.min().unwrap() > 8);
    }

    #[test]
    fn svg_background_applies_reference_saturation_above_one() {
        let pixels = image::RgbaImage::from_pixel(16, 16, image::Rgba([60, 120, 180, 255]));
        let mut encoded = std::io::Cursor::new(Vec::new());
        pixels
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let source = Arc::new(Image::from_bytes(ImageFormat::Png, encoded.into_inner()));
        let renderer = SvgRenderer::new(Arc::new(crate::assets::Assets));
        let background = render_background(Some(source), 640, 400, renderer).unwrap();
        let center = (200 * 640 + 320) * 4;
        let pixel = &background.as_bytes(0).unwrap()[center..center + 4];
        // CSS saturate(1.2) applied to the source in sRGB, stored as BGRA.
        for (&actual, expected) in pixel.iter().zip([194u8, 122, 50, 255]) {
            assert!(actual.abs_diff(expected) <= 2, "center pixel: {pixel:?}");
        }
    }

    #[test]
    fn fullscreen_mask_preserves_left_color_and_fades_after_cropping() {
        let pixels = image::RgbaImage::from_pixel(32, 64, image::Rgba([17, 63, 201, 255]));
        let mut encoded = std::io::Cursor::new(Vec::new());
        pixels
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let source = Image::from_bytes(ImageFormat::Png, encoded.into_inner());
        let renderer = SvgRenderer::new(Arc::new(crate::assets::Assets));
        let cover =
            render_fullscreen_cover(&image_uri(Some(&source)), 4000, 2400, &renderer).unwrap();
        let size = cover.size(0);
        assert_eq!((size.width.0, size.height.0), (2048, 2048));
        let data = cover.as_bytes(0).unwrap();
        let row = &data[(size.height.0 as usize / 2 * size.width.0 as usize * 4)..];
        assert_eq!(&row[..4], &[201, 63, 17, 255]);
        let alphas: Vec<_> = row[..size.width.0 as usize * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[3])
            .collect();
        assert!(alphas.windows(2).all(|pair| pair[1] <= pair[0]));
        assert!(alphas[alphas.len() / 2] > 130 && alphas[alphas.len() / 2] < 145);
        assert_eq!(alphas.last(), Some(&0));
    }
}
