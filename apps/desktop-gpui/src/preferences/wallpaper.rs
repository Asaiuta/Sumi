use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppearanceStyle {
    #[default]
    Solid,
    Image,
}

impl AppearanceStyle {
    pub const ALL: [Self; 2] = [Self::Solid, Self::Image];

    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|value| *value == self)
            .unwrap_or(0)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImageBackground {
    pub path: Option<PathBuf>,
    pub blur: f32,
    pub dim: f32,
    pub scale: f32,
}

impl Default for ImageBackground {
    fn default() -> Self {
        Self {
            path: None,
            blur: 0.,
            dim: 0.4,
            scale: 1.2,
        }
    }
}

impl ImageBackground {
    pub const BLUR: [f32; 3] = [0., 80., 1.];
    pub const DIM: [f32; 3] = [0.3, 0.9, 0.05];
    pub const SCALE: [f32; 3] = [1., 2., 0.05];

    pub fn normalize(&mut self) {
        fn bounded(value: f32, [min, max, step]: [f32; 3], fallback: f32) -> f32 {
            if value.is_finite() {
                let value = value.clamp(min, max);
                (min + ((value - min) / step).round() * step).clamp(min, max)
            } else {
                fallback
            }
        }

        let defaults = Self::default();
        self.blur = bounded(self.blur, Self::BLUR, defaults.blur);
        self.dim = bounded(self.dim, Self::DIM, defaults.dim);
        self.scale = bounded(self.scale, Self::SCALE, defaults.scale);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_slider_ranges_match_reference() {
        let background = ImageBackground::default();
        assert_eq!(background.path, None);
        assert_eq!(background.blur, 0.);
        assert_eq!(background.dim, 0.4);
        assert_eq!(background.scale, 1.2);
        assert_eq!(ImageBackground::BLUR, [0., 80., 1.]);
        assert_eq!(ImageBackground::DIM, [0.3, 0.9, 0.05]);
        assert_eq!(ImageBackground::SCALE, [1., 2., 0.05]);
    }

    #[test]
    fn normalization_rejects_non_finite_values_and_snaps_steps() {
        let mut background = ImageBackground {
            path: None,
            blur: f32::NAN,
            dim: f32::INFINITY,
            scale: 1.223,
        };
        background.normalize();
        assert_eq!(background.blur, 0.);
        assert_eq!(background.dim, 0.4);
        assert_eq!(background.scale, 1.2);

        background.blur = 90.;
        background.dim = 0.31;
        background.scale = 0.1;
        background.normalize();
        assert_eq!(background.blur, 80.);
        assert_eq!(background.dim, 0.3);
        assert_eq!(background.scale, 1.);
    }
}
