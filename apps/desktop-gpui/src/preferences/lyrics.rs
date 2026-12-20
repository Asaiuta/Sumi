use serde::{Deserialize, Serialize};

pub(crate) fn lyric_source_label(
    mode: sumi_application::application::assets::LyricSourcePreference,
) -> &'static str {
    use sumi_application::application::assets::LyricSourcePreference;
    match mode {
        LyricSourcePreference::Auto => crate::tr!("settings.lyric_source_preference_auto"),
        LyricSourcePreference::Qq => crate::tr!("settings.lyric_source_preference_qq"),
        LyricSourcePreference::Kugou => crate::tr!("settings.lyric_source_preference_kugou"),
        LyricSourcePreference::Ncm => crate::tr!("settings.lyric_source_preference_ncm"),
        LyricSourcePreference::Track => crate::tr!("settings.lyric_source_preference_track"),
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricExclusion {
    pub enabled: bool,
    pub keywords: Vec<String>,
    pub regexes: Vec<String>,
}

impl Default for LyricExclusion {
    fn default() -> Self {
        Self {
            enabled: true,
            keywords: Vec::new(),
            regexes: Vec::new(),
        }
    }
}

impl LyricExclusion {
    pub const MAX_RULES: usize = 32;
    pub const MAX_RULE_BYTES: usize = 256;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LyricAlignment {
    #[default]
    Auto,
    Left,
    Center,
    Right,
}
impl LyricAlignment {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Left, Self::Center, Self::Right];

    pub fn index(self) -> usize {
        match self {
            Self::Auto => 0,
            Self::Left => 1,
            Self::Center => 2,
            Self::Right => 3,
        }
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LyricBlendMode {
    #[default]
    Normal,
    Screen,
    PlusLighter,
}

impl LyricBlendMode {
    pub const ALL: [Self; 3] = [Self::Normal, Self::Screen, Self::PlusLighter];

    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|value| *value == self)
            .unwrap_or(0)
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LyricCjkTransform {
    #[default]
    None,
    S2t,
    T2s,
    S2tw,
    Tw2s,
    S2hk,
    Hk2s,
    S2twp,
    Tw2sp,
    T2tw,
    Tw2t,
    T2hk,
    Hk2t,
    Jp2t,
    T2jp,
}

impl LyricCjkTransform {
    pub const ALL: [Self; 15] = [
        Self::None,
        Self::S2t,
        Self::T2s,
        Self::S2tw,
        Self::Tw2s,
        Self::S2hk,
        Self::Hk2s,
        Self::S2twp,
        Self::Tw2sp,
        Self::T2tw,
        Self::Tw2t,
        Self::T2hk,
        Self::Hk2t,
        Self::Jp2t,
        Self::T2jp,
    ];

    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|value| *value == self)
            .unwrap_or(0)
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::None => "settings.cjk_transform_none",
            Self::S2t => "settings.cjk_transform_s2t",
            Self::T2s => "settings.cjk_transform_t2s",
            Self::S2tw => "settings.cjk_transform_s2tw",
            Self::Tw2s => "settings.cjk_transform_tw2s",
            Self::S2hk => "settings.cjk_transform_s2hk",
            Self::Hk2s => "settings.cjk_transform_hk2s",
            Self::S2twp => "settings.cjk_transform_s2twp",
            Self::Tw2sp => "settings.cjk_transform_tw2sp",
            Self::T2tw => "settings.cjk_transform_t2tw",
            Self::Tw2t => "settings.cjk_transform_tw2t",
            Self::T2hk => "settings.cjk_transform_t2hk",
            Self::Hk2t => "settings.cjk_transform_hk2t",
            Self::Jp2t => "settings.cjk_transform_jp2t",
            Self::T2jp => "settings.cjk_transform_t2jp",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricProcessing {
    pub detect_background: bool,
    pub cjk_transform: LyricCjkTransform,
}

impl Default for LyricProcessing {
    fn default() -> Self {
        Self {
            detect_background: true,
            cjk_transform: LyricCjkTransform::None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LyricStyle {
    pub adaptive_size: bool,
    pub font_size: f32,
    pub secondary_follows: bool,
    pub secondary_size: f32,
    pub weight: f32,
    pub translation: bool,
    pub romanization: bool,
    pub show_ruby: bool,
    pub show_word_romanization: bool,
    pub blend_mode: LyricBlendMode,
    pub blur: bool,
    pub background_always_below: bool,
    pub scale: bool,
    pub word_highlight: bool,
    pub balanced_wrap: bool,
    pub float_animation: bool,
    pub emphasize_effect: bool,
    pub auto_timing: bool,
    pub word_fade_width: f32,
    pub hide_played: bool,
    pub alignment: LyricAlignment,
    pub align_position: f32,
    pub inactive_opacity: f32,
    pub spring_preset: usize,
    pub mass: f32,
    pub damping: f32,
    pub stiffness: f32,
}

impl Default for LyricStyle {
    fn default() -> Self {
        Self {
            adaptive_size: true,
            font_size: 48.,
            secondary_follows: true,
            secondary_size: 24.,
            weight: 700.,
            translation: true,
            romanization: true,
            show_ruby: true,
            show_word_romanization: true,
            blend_mode: LyricBlendMode::Normal,
            blur: false,
            background_always_below: false,
            scale: true,
            word_highlight: true,
            balanced_wrap: true,
            float_animation: false,
            emphasize_effect: false,
            auto_timing: false,
            word_fade_width: 0.5,
            hide_played: false,
            alignment: LyricAlignment::Auto,
            align_position: 0.35,
            inactive_opacity: 0.2,
            spring_preset: 0,
            mass: 0.9,
            damping: 15.,
            stiffness: 90.,
        }
    }
}

impl LyricStyle {
    pub const CUSTOM_SPRING: usize = 6;
    pub fn normalize(&mut self) {
        let default = Self::default();
        for (value, min, max, fallback) in [
            (&mut self.font_size, 12., 80., default.font_size),
            (&mut self.secondary_size, 12., 48., default.secondary_size),
            (&mut self.weight, 100., 900., default.weight),
            (&mut self.align_position, 0.1, 0.9, default.align_position),
            (&mut self.inactive_opacity, 0., 1., default.inactive_opacity),
            (&mut self.word_fade_width, 0.1, 1., default.word_fade_width),
            (&mut self.mass, 0.1, 5., default.mass),
            (&mut self.damping, 1., 50., default.damping),
            (&mut self.stiffness, 10., 300., default.stiffness),
        ] {
            *value = if value.is_finite() {
                value.clamp(min, max)
            } else {
                fallback
            };
        }
        self.spring_preset = self.spring_preset.min(Self::CUSTOM_SPRING);
    }
    pub fn set_spring_preset(&mut self, index: usize) {
        const PRESETS: [(f32, f32, f32); LyricStyle::CUSTOM_SPRING] = [
            (0.9, 15., 90.),
            (1.2, 22., 80.),
            (0.5, 18., 150.),
            (0.6, 8., 120.),
            (2., 25., 60.),
            (1., 30., 100.),
        ];
        self.spring_preset = index.min(Self::CUSTOM_SPRING);
        if let Some(&(mass, damping, stiffness)) = PRESETS.get(index) {
            self.mass = mass;
            self.damping = damping;
            self.stiffness = stiffness;
        }
    }
    pub fn sizes(self, height: f32) -> (f32, f32) {
        let primary = if self.adaptive_size {
            self.font_size * height / 1080.
        } else {
            self.font_size
        };
        let secondary = if self.secondary_follows {
            primary * 0.5
        } else if self.adaptive_size {
            self.secondary_size * height / 1080.
        } else {
            self.secondary_size
        };
        let size = |value: f32| {
            let value = value.max(12.);
            if self.adaptive_size {
                (value * 4.).round() * 0.25
            } else {
                value
            }
        };
        (size(primary), size(secondary))
    }
}

#[cfg(test)]
mod tests {
    use super::LyricStyle;

    #[test]
    fn adaptive_sizes_are_quantized_but_fixed_sizes_are_preserved() {
        let mut style = LyricStyle {
            adaptive_size: true,
            font_size: 45.13,
            secondary_follows: false,
            secondary_size: 22.11,
            ..Default::default()
        };
        assert_eq!(style.sizes(1080.), (45.25, 22.));
        style.adaptive_size = false;
        assert_eq!(style.sizes(720.), (45.13, 22.11));
    }

    #[test]
    fn lyric_style_defaults_match_reference_effect_defaults() {
        let style = LyricStyle::default();
        assert!(style.show_ruby);
        assert!(style.show_word_romanization);
        assert!(style.balanced_wrap);
        assert!(!style.float_animation);
        assert!(!style.emphasize_effect);
    }

    #[test]
    fn lyric_style_does_not_accept_preferences_missing_effect_fields() {
        let mut value = serde_json::to_value(LyricStyle::default()).unwrap();
        let fields = value.as_object_mut().unwrap();
        fields.remove("balanced_wrap");
        fields.remove("float_animation");
        fields.remove("emphasize_effect");

        assert!(serde_json::from_value::<LyricStyle>(value).is_err());
    }

    #[test]
    fn lyric_style_requires_annotation_fields() {
        let mut value = serde_json::to_value(LyricStyle::default()).unwrap();
        let fields = value.as_object_mut().unwrap();
        fields.remove("show_ruby");
        fields.remove("show_word_romanization");

        assert!(serde_json::from_value::<LyricStyle>(value).is_err());
    }

    #[test]
    fn lyric_style_round_trips_annotation_settings() {
        for show_ruby in [false, true] {
            for show_word_romanization in [false, true] {
                let style = LyricStyle {
                    show_ruby,
                    show_word_romanization,
                    ..LyricStyle::default()
                };
                let value = serde_json::to_value(style).unwrap();
                let restored: LyricStyle = serde_json::from_value(value).unwrap();
                assert!(restored == style);
            }
        }
    }
}
