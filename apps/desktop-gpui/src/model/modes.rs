//! Service values are parsed once for presentation. Relative transitions belong
//! to the application's ordered control lane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
    Unknown,
}
impl RepeatMode {
    pub fn parse(value: &str) -> Self {
        match value {
            "off" => Self::Off,
            "all" => Self::All,
            "one" => Self::One,
            _ => Self::Unknown,
        }
    }
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Off => "assets.repeat_off",
            Self::All => "assets.repeat_all",
            Self::One => "assets.repeat_one",
            Self::Unknown => "assets.unknown_repeat_mode",
        }
    }
    pub fn active(self) -> bool {
        matches!(self, Self::All | Self::One)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShuffleMode {
    #[default]
    Off,
    On,
    Unknown,
}
impl ShuffleMode {
    pub fn parse(value: &str) -> Self {
        match value {
            "off" => Self::Off,
            "on" => Self::On,
            _ => Self::Unknown,
        }
    }
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Off => "assets.shuffle_off",
            Self::On => "assets.shuffle_on",
            Self::Unknown => "assets.unknown_shuffle_mode",
        }
    }
    pub fn active(self) -> bool {
        matches!(self, Self::On)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeat_presentation_preserves_service_values() {
        for (wire, label, active) in [
            ("off", "不循环", false),
            ("all", "列表循环", true),
            ("one", "单曲循环", true),
        ] {
            let mode = RepeatMode::parse(wire);
            assert_eq!(
                crate::i18n::text_in(mode.label_key(), crate::i18n::Locale::Chinese),
                label
            );
            assert_eq!(mode.active(), active);
        }
        let unknown = RepeatMode::parse("future-mode");
        assert_eq!(unknown, RepeatMode::Unknown);
        assert!(!unknown.active());
    }
    #[test]
    fn shuffle_rejects_non_shuffle_values() {
        assert!(!ShuffleMode::parse("off").active());
        assert!(ShuffleMode::parse("on").active());
        let heartbeat = ShuffleMode::parse("heartbeat");
        assert!(!heartbeat.active());
        assert_eq!(heartbeat, ShuffleMode::Unknown);
        let unknown = ShuffleMode::parse("invalid");
        assert_eq!(unknown, ShuffleMode::Unknown);
        assert!(!unknown.active());
    }
}
