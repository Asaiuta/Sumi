//! Crop zoomed artwork in the image primitive, preserving the stationary rounded mask.
use gpui_kit::*;
use std::sync::{Arc, OnceLock};

pub fn fallback(artist: bool) -> Arc<Image> {
    static SONG: OnceLock<Arc<Image>> = OnceLock::new();
    static ARTIST: OnceLock<Arc<Image>> = OnceLock::new();
    let (slot, bytes): (_, &[u8]) = if artist {
        (&ARTIST, include_bytes!("../assets/artist.jpg"))
    } else {
        (&SONG, include_bytes!("../assets/song.jpg"))
    };
    slot.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Jpeg, bytes.to_vec())))
        .clone()
}

pub fn zoomed(
    source: Option<Arc<RenderImage>>,
    artist: bool,
    edge: f32,
    radius: f32,
    scale: f32,
) -> impl IntoElement {
    canvas(
        move |_, window, cx| source.or_else(|| fallback(artist).use_render_image(window, cx)),
        move |bounds, image, window, _| {
            let Some(image) = image else {
                return;
            };
            let fitted = ObjectFit::Cover.get_bounds(bounds, image.size(0));
            let size = fitted.size.map(|value| value * scale);
            let image_bounds = Bounds {
                origin: fitted.center() - point(size.width / 2., size.height / 2.),
                size,
            };
            if let Err(error) = window.paint_image(
                bounds,
                image_bounds,
                Corners::all(px(radius)),
                image,
                0,
                false,
            ) {
                log::error!("Cannot paint cover: {error}");
            }
        },
    )
    .size(px(edge))
}
