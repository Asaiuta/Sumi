use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskbarLyricPosition {
    #[default]
    Auto,
    Left,
    Right,
}

impl TaskbarLyricPosition {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Left, Self::Right];

    pub fn index(self) -> usize {
        match self {
            Self::Auto => 0,
            Self::Left => 1,
            Self::Right => 2,
        }
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskbarLyricColorMode {
    #[default]
    Taskbar,
    TaskbarInverse,
    Light,
    Dark,
}

impl TaskbarLyricColorMode {
    pub const ALL: [Self; 4] = [Self::Taskbar, Self::TaskbarInverse, Self::Light, Self::Dark];

    pub fn index(self) -> usize {
        match self {
            Self::Taskbar => 0,
            Self::TaskbarInverse => 1,
            Self::Light => 2,
            Self::Dark => 3,
        }
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskbarLyricSettings {
    pub enabled: bool,
    pub position: TaskbarLyricPosition,
    pub auto_max_width: bool,
    pub auto_adjust_occupied_space: bool,
    pub max_width: f32,
    pub left_margin: f32,
    pub right_margin: f32,
    pub color_mode: TaskbarLyricColorMode,
    pub show_background: bool,
    pub font_size: f32,
    pub font_weight: f32,
    pub show_cover: bool,
    pub word_by_word: bool,
    pub double_line: bool,
    pub show_translation: bool,
}

impl Default for TaskbarLyricSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            position: TaskbarLyricPosition::Auto,
            auto_max_width: true,
            auto_adjust_occupied_space: false,
            max_width: 400.,
            left_margin: 0.,
            right_margin: 0.,
            color_mode: TaskbarLyricColorMode::Taskbar,
            show_background: false,
            font_size: 14.,
            font_weight: 400.,
            show_cover: true,
            word_by_word: true,
            double_line: true,
            show_translation: true,
        }
    }
}

impl TaskbarLyricSettings {
    pub fn normalize(&mut self) {
        self.max_width = finite_clamp(self.max_width, 400., 200., 800., 20.);
        self.left_margin = finite_clamp(self.left_margin, 0., 0., 500., 1.);
        self.right_margin = finite_clamp(self.right_margin, 0., 0., 500., 1.);
        self.font_size = finite_clamp(self.font_size, 14., 12., 20., 1.);
        self.font_weight = finite_clamp(self.font_weight, 400., 100., 900., 100.);
    }
}

fn finite_clamp(value: f32, default: f32, min: f32, max: f32, step: f32) -> f32 {
    if value.is_finite() {
        ((value / step).round() * step).clamp(min, max)
    } else {
        default
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_splayer_taskbar_lyric_settings() {
        let settings = TaskbarLyricSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.position, TaskbarLyricPosition::Auto);
        assert!(settings.auto_max_width);
        assert!(!settings.auto_adjust_occupied_space);
        assert_eq!(settings.max_width, 400.);
        assert_eq!(settings.left_margin, 0.);
        assert_eq!(settings.right_margin, 0.);
        assert_eq!(settings.color_mode, TaskbarLyricColorMode::Taskbar);
        assert!(!settings.show_background);
        assert_eq!(settings.font_size, 14.);
        assert_eq!(settings.font_weight, 400.);
        assert!(settings.show_cover && settings.word_by_word && settings.double_line);
        assert!(settings.show_translation);
    }

    #[test]
    fn numeric_settings_are_bounded_and_finite() {
        let mut settings = TaskbarLyricSettings {
            max_width: f32::NAN,
            left_margin: -4.,
            right_margin: 999.,
            font_size: 22.,
            font_weight: f32::INFINITY,
            ..Default::default()
        };
        settings.normalize();
        assert_eq!(settings.max_width, 400.);
        assert_eq!(settings.left_margin, 0.);
        assert_eq!(settings.right_margin, 500.);
        assert_eq!(settings.font_size, 20.);
        assert_eq!(settings.font_weight, 400.);
    }
}
