use super::Scene;
use crate::preferences::FluidRenderer;
use gpui_kit::{RenderImage, rgb};
use image::{Rgb, RgbImage, RgbaImage, imageops};
use std::sync::Arc;

const TEXTURE_EDGE: u32 = 24;
const BASE_RENDER_EDGE: f32 = 192.;
const ISOLATION_CENTERS: [(f32, f32); 4] =
    [(-0.38, -0.32), (0.38, -0.32), (-0.38, 0.32), (0.38, 0.32)];

#[derive(Default)]
pub(super) struct Texture {
    source: Option<Arc<RenderImage>>,
    prepared: Option<RgbImage>,
}

impl Texture {
    pub(super) fn draw(&mut self, scene: &Scene, phase: f32, bass: f32) -> Arc<RenderImage> {
        if self.source != scene.artwork || self.prepared.is_none() {
            self.source = scene.artwork.clone();
            self.prepared = Some(prepare(scene.artwork.as_deref()));
        }
        let texture = self.prepared.as_ref().expect("prepared artwork");
        let width = f32::from(scene.viewport.width).max(1.);
        let height = f32::from(scene.viewport.height).max(1.);
        let scale = BASE_RENDER_EDGE * scene.options.scale / width.max(height);
        let width = (width * scale).round().max(1.) as u32;
        let height = (height * scale).round().max(1.) as u32;
        let (sine, cosine) = (phase * 0.16).sin_cos();
        let sample = |x, y| bilinear(texture, x, y);
        let pigments = ISOLATION_CENTERS.map(|(x, y)| sample(x + 0.5, y + 0.5));
        let inv_w = 1. / width as f32;
        let inv_h = 1. / height as f32;
        let xs: Vec<f32> = (0..width).map(|x| x as f32 * inv_w - 0.5).collect();
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        match scene.options.renderer {
            FluidRenderer::Mesh => {
                let stretch = 1. - 0.16 * bass;
                let brightness = (1. + bass * 0.28) * 0.47;
                let x_terms: Vec<(f32, f32)> = xs
                    .iter()
                    .map(|&x| {
                        (
                            x * stretch + 0.13 * sine,
                            0.2 * (x * 4. + cosine * 2.).cos(),
                        )
                    })
                    .collect();
                for y_idx in 0..height as usize {
                    let y = y_idx as f32 * inv_h - 0.5;
                    let y_wave = 0.2 * (y * 4. + sine * 2.).sin();
                    let v_base = y * stretch + 0.13 * cosine;
                    let row =
                        &mut pixels[y_idx * width as usize * 4..(y_idx + 1) * width as usize * 4];
                    for (x_idx, &(u_base, x_wave)) in x_terms.iter().enumerate() {
                        let color = sample(
                            (u_base + y_wave) * 0.78 + 0.5,
                            (v_base + x_wave) * 0.78 + 0.5,
                        );
                        write_bgra(
                            &mut row[x_idx * 4..x_idx * 4 + 4],
                            color.map(|c| c * brightness),
                        );
                    }
                }
            }
            FluidRenderer::Isolation => {
                for y_idx in 0..height as usize {
                    let y = y_idx as f32 * inv_h - 0.5;
                    let row =
                        &mut pixels[y_idx * width as usize * 4..(y_idx + 1) * width as usize * 4];
                    for (x_idx, &x) in xs.iter().enumerate() {
                        let color = isolation_color(x, y, sine, cosine, pigments);
                        write_bgra(&mut row[x_idx * 4..x_idx * 4 + 4], color.map(|c| c * 0.47));
                    }
                }
            }
            FluidRenderer::RotatingTexture => {
                for y_idx in 0..height as usize {
                    let y = y_idx as f32 * inv_h - 0.5;
                    let y_sine = y * sine;
                    let y_cosine = y * cosine;
                    let row =
                        &mut pixels[y_idx * width as usize * 4..(y_idx + 1) * width as usize * 4];
                    for (x_idx, &x) in xs.iter().enumerate() {
                        let u = x * cosine - y_sine;
                        let v = x * sine + y_cosine;
                        let a = sample(0.5 + u * 0.67, 0.5 + v * 0.67);
                        let b = sample(0.5 + v * 0.70, 0.5 - u * 0.70);
                        let color =
                            std::array::from_fn(|index| (a[index] * 0.68 + b[index] * 0.32) * 0.47);
                        write_bgra(&mut row[x_idx * 4..x_idx * 4 + 4], color);
                    }
                }
            }
        }
        let image = RgbaImage::from_raw(width, height, pixels).expect("fluid pixel buffer");
        Arc::new(RenderImage::new(vec![image::Frame::new(image)]))
    }
}

#[inline]
fn write_bgra(dst: &mut [u8], rgb: [f32; 3]) {
    dst[0] = rgb[2].clamp(0., 255.) as u8;
    dst[1] = rgb[1].clamp(0., 255.) as u8;
    dst[2] = rgb[0].clamp(0., 255.) as u8;
    dst[3] = 255;
}

fn isolation_color(x: f32, y: f32, sine: f32, cosine: f32, pigments: [[f32; 3]; 4]) -> [f32; 3] {
    let mut color = [0.; 3];
    let mut total = 0.;
    for (index, ((cx, cy), pigment)) in ISOLATION_CENTERS.into_iter().zip(pigments).enumerate() {
        let direction = if index % 2 == 0 { 1. } else { -1. };
        let dx = x - cx + direction * 0.28 * sine;
        let dy = y - cy + direction * 0.24 * cosine;
        let weight = 1. / (0.055 + dx * dx + dy * dy).powi(2);
        for (channel, pigment) in color.iter_mut().zip(pigment) {
            *channel += pigment * weight;
        }
        total += weight;
    }
    color.map(|channel| channel / total)
}

fn prepare(source: Option<&RenderImage>) -> RgbImage {
    let Some((data, size)) = source.and_then(|image| Some((image.as_bytes(0)?, image.size(0))))
    else {
        let background = rgb(crate::theme::tokens::player::FALLBACK_BACKGROUND);
        return RgbImage::from_fn(TEXTURE_EDGE, TEXTURE_EDGE, |x, y| {
            let shade = 1. + (x + y) as f32 / TEXTURE_EDGE as f32;
            Rgb([background.r, background.g, background.b]
                .map(|value| (value * 255. * shade) as u8))
        });
    };
    let width = u32::from(size.width);
    let height = u32::from(size.height);
    let edge = width.min(height);
    let origin_x = (width - edge) / 2;
    let origin_y = (height - edge) / 2;
    let sample_edge = edge.min(96);
    let sampled = RgbImage::from_fn(sample_edge, sample_edge, |x, y| {
        let x = origin_x + x * edge / sample_edge;
        let y = origin_y + y * edge / sample_edge;
        let index = ((y * width + x) * 4) as usize;
        let alpha = data[index + 3] as f32 / 255.;
        Rgb([data[index + 2], data[index + 1], data[index]]
            .map(|value| (value as f32 * alpha + 30. * (1. - alpha)) as u8))
    });
    let resized = imageops::resize(
        &sampled,
        TEXTURE_EDGE,
        TEXTURE_EDGE,
        imageops::FilterType::Triangle,
    );
    imageops::blur(&resized, 2.4)
}

fn bilinear(texture: &RgbImage, u: f32, v: f32) -> [f32; 3] {
    let x = u.clamp(0., 1.) * (TEXTURE_EDGE - 1) as f32;
    let y = v.clamp(0., 1.) * (TEXTURE_EDGE - 1) as f32;
    let left = x as u32;
    let top = y as u32;
    let right = (left + 1).min(TEXTURE_EDGE - 1);
    let bottom = (top + 1).min(TEXTURE_EDGE - 1);
    let blend = |a: f32, b: f32, ratio: f32| a + (b - a) * ratio;
    std::array::from_fn(|index| {
        let upper = blend(
            texture[(left, top)][index] as f32,
            texture[(right, top)][index] as f32,
            x.fract(),
        );
        let lower = blend(
            texture[(left, bottom)][index] as f32,
            texture[(right, bottom)][index] as f32,
            x.fract(),
        );
        blend(upper, lower, y.fract())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{px, size};
    use image::Rgba;

    #[test]
    fn fluid_modes_move_and_scale_while_only_mesh_responds_to_bass() {
        let cover = RgbaImage::from_fn(32, 24, |x, y| {
            Rgba([(x * 7) as u8, (y * 9) as u8, 120, 255])
        });
        let mut scene = Scene {
            viewport: size(px(1280.), px(800.)),
            artwork: Some(crate::image_decode::render_image(cover)),
            options: Default::default(),
        };
        let mut texture = Texture::default();
        let mut distinct_modes = Vec::new();
        for renderer in FluidRenderer::ALL {
            scene.options.renderer = renderer;
            let initial = texture.draw(&scene, 0., 0.);
            let moving = texture.draw(&scene, 5., 0.);
            let pulse = texture.draw(&scene, 0., 1.);
            assert_ne!(initial.as_bytes(0), moving.as_bytes(0));
            assert_eq!(
                initial.as_bytes(0) != pulse.as_bytes(0),
                renderer == FluidRenderer::Mesh
            );
            assert!(
                distinct_modes
                    .iter()
                    .all(|other: &Arc<RenderImage>| { other.as_bytes(0) != initial.as_bytes(0) })
            );
            distinct_modes.push(initial);
        }
        scene.options.scale = 2.;
        let output = texture.draw(&scene, 0., 0.).size(0);
        assert_eq!(u32::from(output.width), BASE_RENDER_EDGE as u32 * 2);
        assert_eq!(u32::from(output.height), 240);
    }
}
