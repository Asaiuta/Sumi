use super::*;
use gpui::{BlurredImage, ImageEffect, RenderImage, SvgRenderer, SvgSize, size};
use std::{io::Cursor, sync::Arc};
use windows::Win32::Graphics::Direct3D11::*;

fn read_tile(atlas: &DirectXAtlas, tile: AtlasTile) -> Vec<u8> {
    let lock = atlas.0.lock();
    let backend = &lock.backend;
    let texture = &backend.texture(tile.texture_id).unwrap().texture;
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        desc.Width = tile.bounds.size.width.0 as u32;
        desc.Height = tile.bounds.size.height.0 as u32;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut staging = None;
        backend
            .device
            .CreateTexture2D(&desc, None, Some(&mut staging))
            .unwrap();
        let staging = staging.unwrap();
        let area = D3D11_BOX {
            left: tile.bounds.left().0 as u32,
            top: tile.bounds.top().0 as u32,
            right: tile.bounds.right().0 as u32,
            bottom: tile.bounds.bottom().0 as u32,
            front: 0,
            back: 1,
        };
        backend
            .device_context
            .CopySubresourceRegion(&staging, 0, 0, 0, 0, texture, 0, Some(&area));
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        backend
            .device_context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))
            .unwrap();
        let mut bytes = Vec::new();
        for y in 0..desc.Height as usize {
            bytes.extend_from_slice(std::slice::from_raw_parts(
                (map.pData as *const u8).add(y * map.RowPitch as usize),
                desc.Width as usize * 4,
            ));
        }
        backend.device_context.Unmap(&staging, 0);
        bytes
    }
}

fn fixture(width: u32, height: u32, transparent: bool) -> (BlurredImage, Vec<u8>) {
    let rgba = image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([
            (x * 255 / width) as u8,
            (y * 255 / height) as u8,
            if (x / 8 + y / 8) % 2 == 0 { 25 } else { 225 },
            if transparent {
                (x * 255 / width) as u8
            } else {
                255
            },
        ])
    });
    let mut encoded = Cursor::new(Vec::new());
    rgba.write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    let mut bgra = rgba;
    for pixel in bgra.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    (
        BlurredImage {
            source: Arc::new(RenderImage::new(vec![image::Frame::new(bgra)])),
            size: size(DevicePixels(160), DevicePixels(100)),
            sigma: 67.5 / 8.,
            source_scale: 1.5,
            saturation: 1.,
            background: [20. / 255., 20. / 255., 28. / 255.],
        },
        encoded.into_inner(),
    )
}

#[test]
fn gpu_blur_matches_reference_crop_color_and_alpha() {
    let atlas = create_atlas().expect("D3D11 WARP must be available for pixel verification");
    let mut passed = true;
    for (index, (width, height, transparent)) in [
        (96, 64, false),
        (32, 128, true),
        (256, 40, false),
        (96, 64, true),
    ]
    .into_iter()
    .enumerate()
    {
        let (effect, png) = fixture(width, height, transparent);
        let key = make_image_key(1000 + index);
        let tile = atlas
            .get_or_insert_effect(key.clone(), &ImageEffect::Blur(effect.clone()))
            .unwrap();
        let actual = read_tile(&atlas, tile);
        // For extreme aspect ratios, resolve the centered cover crop first.
        // resvg clamps oversized intermediate image layers and otherwise introduces
        // a dark bottom/right strip unrelated to the requested Gaussian filter.
        // Integer crop sizes make this independent reference free of resampling.
        let png = if width > height * 3 || height > width * 3 {
            let source = image::load_from_memory(&png).unwrap();
            let crop_width = width.min(height * 8 / 5);
            let crop_height = height.min(width * 5 / 8);
            let crop = source.crop_imm(
                (width - crop_width) / 2,
                (height - crop_height) / 2,
                crop_width,
                crop_height,
            );
            let mut encoded = Cursor::new(Vec::new());
            crop.write_to(&mut encoded, image::ImageFormat::Png)
                .unwrap();
            encoded.into_inner()
        } else {
            png
        };
        let uri = format!(
            "data:image/png,{}",
            png.iter().map(|b| format!("%{b:02X}")).collect::<String>()
        );
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="1280" height="800"><defs><filter id="blur" x="-50%" y="-50%" width="200%" height="200%" color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="67.5"/><feColorMatrix type="saturate" values="1.2"/></filter></defs><rect width="100%" height="100%" fill="#14141c"/><image x="-320" y="-200" width="1920" height="1200" preserveAspectRatio="xMidYMid slice" filter="url(#blur)" xlink:href="{uri}"/></svg>"##
        );
        let renderer = SvgRenderer::new(Arc::new(()));
        let parsed = renderer.parse_svg(svg.as_bytes()).unwrap();
        let expected = renderer
            .render_parsed(&parsed, SvgSize::ExactSize(effect.size))
            .unwrap();
        let expected = expected.as_bytes(0).unwrap();
        let errors: Vec<_> = actual
            .iter()
            .zip(expected)
            .enumerate()
            .filter(|(i, _)| i % 4 != 3)
            .map(|(_, (a, b))| a.abs_diff(*b) as f64)
            .collect();
        let mean = errors.iter().sum::<f64>() / errors.len() as f64;
        let maximum = errors.iter().copied().fold(0., f64::max);
        println!("{width}x{height}, transparent={transparent}: MAE={mean:.3}, max={maximum}");
        if let Some(folder) = std::env::var_os("SUMI_BLUR_TEST_ARTIFACTS") {
            let folder = std::path::PathBuf::from(folder);
            std::fs::create_dir_all(&folder).unwrap();
            for (name, bytes) in [("gpu", actual.as_slice()), ("cpu", expected)] {
                let mut rgba = bytes.to_vec();
                for pixel in rgba.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                }
                image::save_buffer(
                    folder.join(format!("{index}-{name}.png")),
                    &rgba,
                    160,
                    100,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
        }
        passed &= mean < 3. && maximum < 20.;
        assert!(actual.chunks_exact(4).all(|p| p[3] == 255));
        atlas.remove(&key);
    }
    assert_eq!(atlas.image_effect_stats().unwrap().live_images, 0);
    assert!(
        passed,
        "Gaussian approximation changed the reference appearance"
    );
}

#[test]
fn gpu_blur_cache_release_and_device_reset() {
    let atlas = create_atlas().expect("D3D11 WARP must be available for lifecycle verification");
    let (effect, _) = fixture(64, 64, false);
    let key = make_image_key(2000);
    let first = atlas
        .get_or_insert_effect(key.clone(), &ImageEffect::Blur(effect.clone()))
        .unwrap();
    let pixels = read_tile(&atlas, first);
    let second = atlas
        .get_or_insert_effect(key.clone(), &ImageEffect::Blur(effect.clone()))
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(atlas.image_effect_stats().unwrap().generated, 1);
    let device = {
        let lock = atlas.0.lock();
        (
            lock.backend.device.clone(),
            lock.backend.device_context.clone(),
        )
    };
    atlas.handle_device_lost(&device.0, &device.1);
    assert_eq!(atlas.image_effect_stats().unwrap().live_images, 0);
    let rebuilt = atlas
        .get_or_insert_effect(key.clone(), &ImageEffect::Blur(effect.clone()))
        .unwrap();
    assert_eq!(read_tile(&atlas, rebuilt), pixels);
    assert_eq!(atlas.image_effect_stats().unwrap().generated, 2);
    atlas.remove(&key);
    assert!(!atlas.0.lock().contains(&key));
    assert_eq!(atlas.image_effect_stats().unwrap().live_output_bytes, 0);
}

#[test]
fn gpu_blur_sigma_extremes_stay_finite_and_preserve_constant_color() {
    let atlas = create_atlas().expect("D3D11 WARP must be available");
    for (index, sigma) in [0., f32::MIN_POSITIVE, 0.01, 1.99, 2., 128.]
        .into_iter()
        .enumerate()
    {
        let effect = BlurredImage {
            source: Arc::new(RenderImage::new(vec![image::Frame::new(
                image::RgbaImage::from_pixel(8, 8, image::Rgba([30, 90, 150, 255])),
            )])),
            size: size(DevicePixels(8), DevicePixels(8)),
            sigma,
            source_scale: 1.5,
            saturation: 1.,
            background: [150. / 255., 90. / 255., 30. / 255.],
        };
        let generated = RenderImage::with_effect(ImageEffect::Blur(effect)).unwrap();
        assert_eq!(generated.frame_count(), 1);
        assert!(generated.as_bytes(0).is_none());
        let key = make_image_key(3000 + index);
        let tile = atlas
            .get_or_insert_effect(key.clone(), generated.effect().unwrap())
            .unwrap();
        for pixel in read_tile(&atlas, tile).chunks_exact(4) {
            assert!(
                pixel
                    .iter()
                    .zip([30, 90, 150, 255])
                    .all(|(a, b)| a.abs_diff(b) <= 2),
                "sigma={sigma}: {pixel:?}"
            );
        }
        atlas.remove(&key);
    }
}

#[test]
fn generated_image_retains_source_but_has_no_cpu_output() {
    let source = Arc::new(RenderImage::new(vec![image::Frame::new(
        image::RgbaImage::new(8, 4),
    )]));
    let effect = BlurredImage {
        source: source.clone(),
        size: size(16.into(), 12.into()),
        sigma: 2.,
        source_scale: 1.5,
        saturation: 1.2,
        background: [0.; 3],
    };
    let output = RenderImage::with_effect(ImageEffect::Blur(effect.clone())).unwrap();
    assert_eq!(output.size(0), effect.size);
    assert_eq!(output.frame_count(), 1);
    assert_eq!(output.as_bytes(0), None);
    assert_eq!(output.size(1), gpui::Size::default());
    assert!(Arc::ptr_eq(output.effect().unwrap().source(), &source));
    for sigma in [f32::NAN, f32::INFINITY, -1., 129.] {
        assert!(
            RenderImage::with_effect(ImageEffect::Blur(BlurredImage {
                sigma,
                ..effect.clone()
            }))
            .is_err()
        );
    }
    assert!(
        RenderImage::with_effect(ImageEffect::Blur(BlurredImage {
            source: Arc::new(output),
            ..effect
        }))
        .is_err()
    );
}

#[path = "mask.rs"]
mod mask;
