use super::{ArtworkScene, BASE_COVER_EDGE, SceneArtwork, SceneKey};

pub(super) fn prepare_scene(artwork: SceneArtwork, _key: SceneKey) -> anyhow::Result<ArtworkScene> {
    let (background, owns_images) = match artwork.pixels {
        Some(pixels) => (pixels, false),
        None => (
            crate::image_decode::render_image(crate::image_decode::decode(
                include_bytes!("../../assets/song.jpg"),
                BASE_COVER_EDGE,
            )?),
            true,
        ),
    };
    Ok(ArtworkScene {
        background,
        fullscreen_cover: None,
        owns_images,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn portable_scene_uses_raw_artwork_without_claiming_a_mask() {
        let pixels = crate::image_decode::render_image(image::RgbaImage::from_pixel(
            32,
            32,
            image::Rgba([20, 40, 60, 255]),
        ));
        let scene = prepare_scene(
            SceneArtwork {
                pixels: Some(pixels.clone()),
                fullscreen_pixels: Some(pixels.clone()),
            },
            SceneKey {
                fullscreen_cover: true,
                ..SceneKey::default()
            },
        )
        .unwrap();

        assert!(Arc::ptr_eq(&scene.background, &pixels));
        assert!(scene.fullscreen_cover.is_none());
        assert!(!scene.owns_images);
    }

    #[test]
    fn generated_default_artwork_is_owned_by_the_scene() {
        let scene = prepare_scene(
            SceneArtwork {
                pixels: None,
                fullscreen_pixels: None,
            },
            SceneKey::default(),
        )
        .unwrap();

        assert!(scene.owns_images);
    }
}
