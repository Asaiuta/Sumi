use super::*;
use gpui::{ImageEffect, MaskedImage};

fn mask(source: Arc<RenderImage>) -> ImageEffect {
    ImageEffect::Mask(MaskedImage {
        source,
        size: size(DevicePixels(160), DevicePixels(100)),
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
    })
}

#[test]
fn mask_validation_accepts_bounded_4k_output() {
    let source = Arc::new(RenderImage::new(vec![image::Frame::new(
        image::RgbaImage::new(16, 16),
    )]));
    let mut effect = mask(source);
    let ImageEffect::Mask(mask) = &mut effect else {
        unreachable!();
    };
    mask.size = size(DevicePixels(4096), DevicePixels(4096));
    assert!(effect.validate().is_ok());
    let ImageEffect::Mask(mask) = &mut effect else {
        unreachable!();
    };
    mask.size = size(DevicePixels(4097), DevicePixels(1));
    assert!(effect.validate().is_err());
}

#[test]
fn gpu_mask_matches_svg_crop_cubic_sampling_and_alpha() {
    let atlas = create_atlas().expect("D3D11 WARP required");
    for (index, (w, h, transparent, out_w, out_h)) in [
        (96, 64, false, 160, 100),
        (32, 128, true, 160, 100),
        (256, 40, false, 160, 100),
        (96, 64, true, 160, 100),
        (96, 64, false, 768, 800),
        (32, 128, true, 768, 800),
        (96, 64, false, 2304, 2160),
    ]
    .into_iter()
    .enumerate()
    {
        let (blur, png) = fixture(w, h, transparent);
        let mut effect = mask(blur.source);
        if let ImageEffect::Mask(v) = &mut effect {
            v.size = size(DevicePixels(out_w), DevicePixels(out_h));
        }
        let uri = format!(
            "data:image/png,{}",
            png.iter().map(|b| format!("%{b:02X}")).collect::<String>()
        );
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{out_w}" height="{out_h}"><defs><linearGradient id="fade"><stop offset="0" stop-color="white"/><stop offset=".1" stop-color="white" stop-opacity=".98"/><stop offset=".22" stop-color="white" stop-opacity=".92"/><stop offset=".32" stop-color="white" stop-opacity=".82"/><stop offset=".42" stop-color="white" stop-opacity=".68"/><stop offset=".52" stop-color="white" stop-opacity=".52"/><stop offset=".62" stop-color="white" stop-opacity=".36"/><stop offset=".72" stop-color="white" stop-opacity=".22"/><stop offset=".82" stop-color="white" stop-opacity=".1"/><stop offset=".92" stop-color="white" stop-opacity=".03"/><stop offset="1" stop-color="white" stop-opacity="0"/></linearGradient><mask id="mask"><rect width="100%" height="100%" fill="url(#fade)"/></mask></defs><image width="{out_w}" height="{out_h}" preserveAspectRatio="xMidYMid slice" mask="url(#mask)" xlink:href="{uri}"/></svg>"##
        );
        let renderer = SvgRenderer::new(Arc::new(()));
        let parsed = renderer.parse_svg(svg.as_bytes()).unwrap();
        let expected = renderer
            .render_parsed(&parsed, SvgSize::ExactSize(effect.size()))
            .unwrap();
        let expected = expected.as_bytes(0).unwrap();
        let key = make_image_key(4000 + index);
        let tile = atlas.get_or_insert_effect(key.clone(), &effect).unwrap();
        let actual = read_tile(&atlas, tile);
        // Compare visible composites on black and white as straight RGB is undefined at zero alpha.
        let mut sum = 0.;
        let mut maximum = 0f32;
        let mut count = 0;
        for (a, b) in actual.chunks_exact(4).zip(expected.chunks_exact(4)) {
            assert!(a[3].abs_diff(b[3]) <= 2, "alpha: {a:?} {b:?}");
            for background in [0., 255.] {
                for channel in 0..3 {
                    let composite = |p: &[u8]| {
                        p[channel] as f32 * p[3] as f32 / 255.
                            + background * (1. - p[3] as f32 / 255.)
                    };
                    let error = (composite(a) - composite(b)).abs();
                    sum += error;
                    maximum = maximum.max(error);
                    count += 1;
                }
            }
        }
        let mean = sum / count as f32;
        println!(
            "mask {w}x{h} alpha={transparent}: output={out_w}x{out_h}: composite MAE={mean:.3}, max={maximum:.3}"
        );
        if let Some(folder) = std::env::var_os("SUMI_BLUR_TEST_ARTIFACTS") {
            let folder = std::path::PathBuf::from(folder);
            std::fs::create_dir_all(&folder).unwrap();
            for (name, data) in [("gpu", actual.as_slice()), ("cpu", expected)] {
                let mut rgba = data.to_vec();
                for p in rgba.chunks_exact_mut(4) {
                    p.swap(0, 2);
                }
                image::save_buffer(
                    folder.join(format!("mask-{index}-{name}.png")),
                    &rgba,
                    out_w as u32,
                    out_h as u32,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
        }
        assert!(mean < 1. && maximum < 5., "mask changed visible color");
        atlas.remove(&key);
    }
}

#[test]
fn effect_working_set_reuses_uploads_kernel_and_textures_and_releases() {
    let atlas = create_atlas().expect("D3D11 WARP required");
    let (blur, _) = fixture(64, 64, true);
    let masked = mask(blur.source.clone());
    let blur = ImageEffect::Blur(blur);
    let mut keys = vec![];
    for (i, effect) in [&blur, &masked, &blur, &masked].into_iter().enumerate() {
        let key = make_image_key(5000 + i);
        atlas.get_or_insert_effect(key.clone(), effect).unwrap();
        keys.push(key);
    }
    let stats = atlas.image_effect_stats().unwrap();
    assert_eq!(stats.source_uploads, 1);
    assert_eq!(stats.working_allocations, 4);
    assert_eq!(stats.kernel_builds, 1);
    assert!(stats.live_working_bytes > 0);
    let (next, _) = fixture(64, 64, false);
    let next = ImageEffect::Blur(next);
    let key = make_image_key(5005);
    atlas.get_or_insert_effect(key.clone(), &next).unwrap();
    keys.push(key);
    let stats = atlas.image_effect_stats().unwrap();
    assert_eq!(stats.source_uploads, 2);
    assert_eq!(stats.working_allocations, 4);
    assert_eq!(stats.kernel_builds, 1);
    for key in keys {
        atlas.remove(&key);
    }
    let stats = atlas.image_effect_stats().unwrap();
    assert_eq!(stats.live_working_bytes, 0);
    assert_eq!(stats.live_images, 0);
    let key = make_image_key(5006);
    let tile = atlas.get_or_insert_effect(key.clone(), &masked).unwrap();
    let before = read_tile(&atlas, tile);
    let devices = {
        let lock = atlas.state.lock();
        (
            lock.backend.device.clone(),
            lock.backend.device_context.clone(),
        )
    };
    atlas.handle_device_lost(&devices.0, &devices.1);
    assert_eq!(atlas.image_effect_stats().unwrap().live_working_bytes, 0);
    let tile = atlas.get_or_insert_effect(key.clone(), &masked).unwrap();
    assert_eq!(before, read_tile(&atlas, tile));
    atlas.remove(&key);
}

#[test]
fn invalid_masks_never_allocate_device_resources() {
    let atlas = create_atlas().expect("D3D11 WARP required");
    let (blur, _) = fixture(64, 64, false);
    for stops in [
        vec![],
        vec![[0., 1.]],
        vec![[0., 1.], [0., 0.], [1., 0.]],
        vec![[0., f32::NAN], [1., 0.]],
        vec![[0., 1.], [0.8, 0.]],
    ] {
        let effect = ImageEffect::Mask(MaskedImage {
            source: blur.source.clone(),
            size: blur.size,
            stops,
        });
        assert!(RenderImage::with_effect(effect.clone()).is_err());
        assert!(
            atlas
                .get_or_insert_effect(make_image_key(6000), &effect)
                .is_err()
        );
    }
    let stats = atlas.image_effect_stats().unwrap();
    assert_eq!(stats.generated, 0);
    assert_eq!(stats.live_working_bytes, 0);
}
