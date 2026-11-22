use crate::theme::tokens;
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopLyric {
    pub enabled: bool,
    pub locked: bool,
    pub font_size: f32,
    pub weight: f32,
    pub translation: bool,
    pub double_line: bool,
    pub alignment: usize,
    pub word_by_word: bool,
    pub auto_timing: bool,
    pub animation: bool,
    pub always_on_top: bool,
    pub limit_bounds: bool,
    pub placement: Option<Placement>,
    pub song_info: bool,
    pub background_mask: bool,
    pub played: u32,
    pub unplayed: u32,
    pub stroke: super::Color,
    pub mask: super::Color,
}
impl Default for DesktopLyric {
    fn default() -> Self {
        Self {
            enabled: false,
            locked: false,
            font_size: 24.,
            weight: 600.,
            translation: true,
            double_line: true,
            alignment: 1,
            word_by_word: true,
            auto_timing: true,
            animation: true,
            always_on_top: true,
            limit_bounds: false,
            placement: None,
            song_info: false,
            background_mask: false,
            played: tokens::WHITE,
            unplayed: tokens::desktop_lyrics::UNPLAYED,
            stroke: super::Color::new(tokens::BLACK, 0.5),
            mask: super::Color::new(tokens::BLACK, 0.3),
        }
    }
}
impl DesktopLyric {
    pub fn normalize(&mut self) {
        self.font_size = if self.font_size.is_finite() {
            self.font_size.round().clamp(20., 96.)
        } else {
            24.
        };
        self.weight = if self.weight.is_finite() {
            self.weight.clamp(100., 900.)
        } else {
            600.
        };
        self.alignment = self.alignment.min(3);
        self.played &= 0xffffff;
        self.unplayed &= 0xffffff;
        self.stroke.normalize();
        self.mask.normalize();
        self.placement = self
            .placement
            .filter(|p| p.x.is_finite() && p.y.is_finite() && p.width.is_finite())
            .map(|mut p| {
                p.width = p.width.round().clamp(400., 10_000.);
                p
            });
    }
    pub fn height(&self) -> f32 {
        (140. + (self.font_size - 20.) / 76. * 220.).round()
    }
}

/// Logical desktop coordinates; height is always derived from the font size.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub width: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_placement_rejects_nonfinite_coordinates_and_bounds_width() {
        let mut style = DesktopLyric {
            placement: Some(Placement {
                x: -1200.,
                y: 40.,
                width: 42.,
            }),
            ..Default::default()
        };
        style.normalize();
        assert_eq!(
            style.placement,
            Some(Placement {
                x: -1200.,
                y: 40.,
                width: 400.
            })
        );
        style.placement.as_mut().unwrap().width = 20_000.;
        style.normalize();
        assert_eq!(style.placement.unwrap().width, 10_000.);
        style.placement.as_mut().unwrap().x = f32::NAN;
        style.normalize();
        assert_eq!(style.placement, None);
        assert_eq!(style.height(), 152.);
    }
}
