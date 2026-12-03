//! Cover sampling and HCT foreground derivation used by SPlayer-Next 1.2.0.
use crate::theme::tokens;
use material_colors::{
    color::Argb,
    hct::Hct,
    quantize::{Quantizer, QuantizerCelebi},
};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;

/// Owned by the artwork decoder. Entries carry only the content digest and
/// the seed (including a neutral result), never the artwork or rendered pixels.
#[derive(Default)]
pub(crate) struct SeedCache {
    entries: VecDeque<([u8; 32], Option<u32>)>,
}

impl SeedCache {
    const CAPACITY: usize = 20;

    pub fn color(&mut self, encoded: &[u8], sample: impl FnOnce() -> Option<u32>) -> Option<u32> {
        let key = Sha256::digest(encoded).into();
        let entry = if let Some(index) = self.entries.iter().position(|(stored, _)| *stored == key)
        {
            self.entries.remove(index).expect("matched cache index")
        } else {
            if self.entries.len() == Self::CAPACITY {
                self.entries.pop_front();
            }
            (key, sample())
        };
        self.entries.push_back(entry);
        entry.1
    }
}

#[cfg(test)]
pub fn from_artwork(bytes: &[u8]) -> anyhow::Result<Option<u32>> {
    Ok(from_pixels(&image::load_from_memory(bytes)?.into_rgba8()))
}

pub fn from_pixels(pixels: &image::RgbaImage) -> Option<u32> {
    let image = image::imageops::resize(pixels, 64, 64, image::imageops::FilterType::Triangle);
    let mut pixels = Vec::with_capacity(6000);
    for y in 3..61 {
        for x in 3..61 {
            let p = image.get_pixel(x, y);
            if p[3] < 16 {
                continue;
            }
            let distance =
                (((x as f64 - 31.5) / 31.5).powi(2) + ((y as f64 - 31.5) / 31.5).powi(2)).sqrt();
            let weight = if distance < 0.34 {
                3
            } else if distance < 0.58 {
                2
            } else {
                1
            };
            pixels.extend(std::iter::repeat_n(
                Argb::new(255, p[0], p[1], p[2]),
                weight,
            ));
        }
    }
    if pixels.is_empty() {
        return None;
    }
    let quantized = QuantizerCelebi::quantize(&pixels, 128).color_to_count;
    let total = quantized.values().sum::<u32>() as f64;
    let colors: Vec<_> = quantized
        .into_iter()
        .filter_map(|(color, count)| {
            let hct = Hct::new(color);
            (hct.get_chroma() >= 8. && (10. ..=94.).contains(&hct.get_tone()))
                .then_some((hct, count))
        })
        .collect();
    let colorful = colors.iter().map(|(_, n)| *n).sum::<u32>() as f64;
    if colorful / total < 0.12 {
        return None;
    }
    let max = colors.iter().map(|(_, n)| *n).max().unwrap_or(1) as f64;
    let score = |hct: &Hct, n: u32| {
        (n as f64 / max).powf(0.72) * 0.58
            + (hct.get_chroma() / 52.).min(1.) * 0.28
            + (1. - (hct.get_tone() - 58.).abs() / 58.).max(0.) * 0.14
    };
    let (chosen, _) = colors
        .into_iter()
        .max_by(|(a, an), (b, bn)| score(a, *an).total_cmp(&score(b, *bn)))?;
    let base = Hct::from(
        chosen.get_hue(),
        chosen.get_chroma().clamp(12., 64.),
        chosen.get_tone().clamp(28., 72.),
    );
    Some(rgb_value(base.into()))
}

pub fn foreground(base: Option<u32>) -> u32 {
    let Some(base) = base else {
        return tokens::player::FALLBACK_INK;
    };
    let hct = Hct::new(Argb::new(
        255,
        (base >> 16) as u8,
        (base >> 8) as u8,
        base as u8,
    ));
    rgb_value(
        Hct::from(
            hct.get_hue(),
            (hct.get_chroma() * 0.48).clamp(14., 30.),
            88.,
        )
        .into(),
    )
}
fn rgb_value(color: Argb) -> u32 {
    (u32::from(color.red) << 16) | (u32::from(color.green) << 8) | u32::from(color.blue)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seeds_are_content_keyed_and_neutral_hits_refresh_recency() {
        let mut cache = SeedCache::default();
        for i in 0..SeedCache::CAPACITY as u8 {
            cache.color(&[i], || (i > 0).then_some(u32::from(i)));
        }
        assert_eq!(cache.color(&[0], || panic!("neutral hit resampled")), None);
        cache.color(&[20], || Some(20));
        assert_eq!(cache.color(&[0], || panic!("recent hit evicted")), None);
        assert_eq!(cache.color(&[1], || Some(101)), Some(101));
        assert_eq!(cache.entries.len(), SeedCache::CAPACITY);
    }

    #[test]
    fn monochrome_cover_uses_reference_neutral() {
        assert_eq!(
            from_artwork(include_bytes!("../assets/song.jpg")).unwrap(),
            None
        );
    }
}
