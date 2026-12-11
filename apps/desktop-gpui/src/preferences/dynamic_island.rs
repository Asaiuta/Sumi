use super::Color;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DynamicIslandTransition {
    #[default]
    Bounce,
    Smooth,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DynamicIslandMode {
    #[default]
    Snapped,
    Floating,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DynamicIslandPlacement {
    pub x: f32,
    pub y: f32,
    pub mode: DynamicIslandMode,
}

impl DynamicIslandPlacement {
    pub(crate) fn constrained(self) -> Option<Self> {
        if !self.x.is_finite() || !self.y.is_finite() {
            return None;
        }
        Some(Self {
            x: self.x.clamp(-100_000., 100_000.),
            y: self.y.clamp(-100_000., 100_000.),
            ..self
        })
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct DynamicIslandSettings {
    pub enabled: bool,
    pub scale: f32,
    pub weight: f32,
    pub word_by_word: bool,
    pub transition: DynamicIslandTransition,
    pub double_line: bool,
    pub show_translation: bool,
    pub played: Color,
    pub unplayed: Color,
    pub background: Color,
    pub always_on_top: bool,
    pub snap_centered: bool,
    pub non_occlusive: bool,
    pub placement: Option<DynamicIslandPlacement>,
}

impl Default for DynamicIslandSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            scale: 1.,
            weight: 500.,
            word_by_word: true,
            transition: DynamicIslandTransition::Bounce,
            double_line: false,
            show_translation: false,
            played: Color::new(0xffffff, 1.),
            unplayed: Color::new(0xffffff, 0.5),
            background: Color::new(0x000000, 1.),
            always_on_top: true,
            snap_centered: true,
            non_occlusive: false,
            placement: None,
        }
    }
}

impl DynamicIslandSettings {
    pub fn normalize(&mut self) {
        self.scale = if self.scale.is_finite() {
            (self.scale * 20.).round().clamp(10., 40.) / 20.
        } else {
            1.
        };
        self.weight = if self.weight.is_finite() {
            (self.weight / 100.).round().clamp(1., 9.) * 100.
        } else {
            500.
        };
        self.played.alpha = 1.;
        self.played.normalize();
        self.unplayed.normalize();
        self.background.normalize();
        self.placement = self.placement.and_then(DynamicIslandPlacement::constrained);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_dynamic_island_reference() {
        let settings = DynamicIslandSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.scale, 1.);
        assert_eq!(settings.weight, 500.);
        assert!(settings.word_by_word);
        assert_eq!(settings.transition, DynamicIslandTransition::Bounce);
        assert!(!settings.double_line);
        assert!(!settings.show_translation);
        assert_eq!(settings.played, Color::new(0xffffff, 1.));
        assert_eq!(settings.unplayed, Color::new(0xffffff, 0.5));
        assert_eq!(settings.background, Color::new(0, 1.));
        assert!(settings.always_on_top);
        assert!(settings.snap_centered);
        assert!(!settings.non_occlusive);
        assert!(settings.placement.is_none());
    }

    #[test]
    fn scale_weight_colors_and_placement_are_normalized() {
        let mut settings = DynamicIslandSettings {
            scale: 1.233,
            weight: 644.,
            played: Color::new(0xff112233, 0.2),
            unplayed: Color::new(0xffffff, 2.),
            background: Color::new(0xff000000, f32::NAN),
            placement: Some(DynamicIslandPlacement {
                x: f32::INFINITY,
                y: 0.,
                mode: DynamicIslandMode::Snapped,
            }),
            ..Default::default()
        };
        settings.normalize();
        assert_eq!(settings.scale, 1.25);
        assert_eq!(settings.weight, 600.);
        assert_eq!(settings.played, Color::new(0x112233, 1.));
        assert_eq!(settings.unplayed.alpha, 1.);
        assert_eq!(settings.background, Color::new(0, 1.));
        assert!(settings.placement.is_none());
    }
}
