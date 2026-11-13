use base64::{Engine, engine::general_purpose::STANDARD};
use gpui_kit::{App, DevicePixels, Image, ImageFormat, RenderImage, SvgRenderer, SvgSize, size};
use std::sync::Arc;

pub struct ArtworkScene {
    pub background: Arc<RenderImage>,
    pub fullscreen_cover: Option<Arc<RenderImage>>,
}
impl ArtworkScene {
    pub fn release(self, cx: &mut App) {
        cx.drop_image(self.background, None);
        if let Some(image) = self.fullscreen_cover {
            cx.drop_image(image, None);
        }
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
    key: SceneKey,
    renderer: SvgRenderer,
) -> anyhow::Result<ArtworkScene> {
    let fullscreen_cover = if key.fullscreen_cover {
        Some(render_fullscreen_cover(
            source.as_deref(),
            key.width,
            key.height,
            &renderer,
        )?)
    } else {
        None
    };
    let background = render_background(source, key.width, key.height, renderer)?;
    Ok(ArtworkScene {
        background,
        fullscreen_cover,
    })
}

fn image_uri(source: Option<&Image>) -> String {
    let (bytes, mime) = source
        .map(|image| (image.bytes.as_slice(), image.format.mime_type()))
        .unwrap_or((include_bytes!("../assets/song.jpg"), "image/jpeg"));
    format!("data:{mime};base64,{}", STANDARD.encode(bytes))
}

/// Apply the reference's alpha mask after object-fit cropping. This texture is
/// produced once per artwork/viewport, never by repainting interface captures.
fn render_fullscreen_cover(
    source: Option<&Image>,
    width: u32,
    height: u32,
    renderer: &SvgRenderer,
) -> anyhow::Result<Arc<RenderImage>> {
    let width = (width as f32 * 0.6).round().max(1.) as u32;
    let height = height.max(1);
    let uri = image_uri(source);
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}">
<defs><linearGradient id="fade"><stop offset="0" stop-color="white"/><stop offset=".1" stop-color="white" stop-opacity=".98"/><stop offset=".22" stop-color="white" stop-opacity=".92"/><stop offset=".32" stop-color="white" stop-opacity=".82"/><stop offset=".42" stop-color="white" stop-opacity=".68"/><stop offset=".52" stop-color="white" stop-opacity=".52"/><stop offset=".62" stop-color="white" stop-opacity=".36"/><stop offset=".72" stop-color="white" stop-opacity=".22"/><stop offset=".82" stop-color="white" stop-opacity=".1"/><stop offset=".92" stop-color="white" stop-opacity=".03"/><stop offset="1" stop-color="white" stop-opacity="0"/></linearGradient><mask id="mask"><rect width="100%" height="100%" fill="url(#fade)"/></mask></defs>
<image width="{width}" height="{height}" preserveAspectRatio="xMidYMid slice" mask="url(#mask)" xlink:href="{uri}"/></svg>"##
    );
    rasterize(&svg, width, height, 2048., renderer)
}

/// Reproduce FullPlayerBackground's blur treatment from the original artwork.
/// The vector image is decoded by GPUI's image worker. No interface capture is used.
fn blurred_artwork(source: Option<Arc<Image>>, width: u32, height: u32) -> Arc<Image> {
    let uri = image_uri(source.as_deref());
    let image_width = width as f32 * 1.5;
    let image_height = height as f32 * 1.5;
    let x = (width as f32 - image_width) * 0.5;
    let y = (height as f32 - image_height) * 0.5;
    // Next scales the object-fit cover and blur(45px) together by 1.5.
    let sigma = 67.5;
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" viewBox="0 0 {width} {height}">
<defs><filter id="blur" x="-50%" y="-50%" width="200%" height="200%" color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="{sigma}"/><feColorMatrix type="saturate" values="1.2"/></filter></defs>
<rect width="100%" height="100%" fill="#14141c"/><image x="{x}" y="{y}" width="{image_width}" height="{image_height}" preserveAspectRatio="xMidYMid slice" filter="url(#blur)" xlink:href="{uri}"/></svg>"##
    );
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
}

pub fn render_background(
    source: Option<Arc<Image>>,
    width: u32,
    height: u32,
    renderer: SvgRenderer,
) -> anyhow::Result<Arc<RenderImage>> {
    let width = width.max(1);
    let height = height.max(1);
    let image = blurred_artwork(source, width, height);
    // The source is already blurred by 67.5 logical pixels. Rasterize that smooth
    // field at bounded resolution instead of GPUI's 2x icon supersampling size.
    // The original artwork used by the foreground cover retains full resolution.
    rasterize(
        std::str::from_utf8(&image.bytes)?,
        width,
        height,
        640.,
        &renderer,
    )
}

fn rasterize(
    svg: &str,
    width: u32,
    height: u32,
    max_edge: f32,
    renderer: &SvgRenderer,
) -> anyhow::Result<Arc<RenderImage>> {
    let parsed = renderer.parse_svg(svg.as_bytes())?;
    let scale = (max_edge / width.max(height) as f32).min(1.);
    Ok(renderer.render_parsed(
        &parsed,
        SvgSize::ExactSize(size(
            DevicePixels((width as f32 * scale).round().max(1.) as i32),
            DevicePixels((height as f32 * scale).round().max(1.) as i32),
        )),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::SvgRenderer;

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
    fn fullscreen_mask_preserves_left_color_and_fades_after_cropping() {
        let pixels = image::RgbaImage::from_pixel(32, 64, image::Rgba([17, 63, 201, 255]));
        let mut encoded = std::io::Cursor::new(Vec::new());
        pixels
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let source = Image::from_bytes(ImageFormat::Png, encoded.into_inner());
        let renderer = SvgRenderer::new(Arc::new(crate::assets::Assets));
        let cover = render_fullscreen_cover(Some(&source), 4000, 2400, &renderer).unwrap();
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
