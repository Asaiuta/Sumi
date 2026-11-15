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
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "不循环",
            Self::All => "列表循环",
            Self::One => "单曲循环",
            Self::Unknown => "未知循环模式",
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
    Heartbeat,
    Unknown,
}
impl ShuffleMode {
    pub fn parse(value: &str) -> Self {
        match value {
            "off" => Self::Off,
            "on" => Self::On,
            "heartbeat" => Self::Heartbeat,
            _ => Self::Unknown,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "随机关",
            Self::On => "随机开",
            Self::Heartbeat => "心动模式",
            Self::Unknown => "未知随机模式",
        }
    }
    pub fn active(self) -> bool {
        matches!(self, Self::On | Self::Heartbeat)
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
            assert_eq!(mode.label(), label);
            assert_eq!(mode.active(), active);
        }
        let unknown = RepeatMode::parse("future-mode");
        assert_eq!(unknown, RepeatMode::Unknown);
        assert!(!unknown.active());
    }
    #[test]
    fn shuffle_handles_heartbeat_and_unknown_without_treating_them_as_on() {
        assert!(!ShuffleMode::parse("off").active());
        assert!(ShuffleMode::parse("on").active());
        let heartbeat = ShuffleMode::parse("heartbeat");
        assert!(heartbeat.active());
        assert_eq!(heartbeat.label(), "心动模式");
        let unknown = ShuffleMode::parse("invalid");
        assert_eq!(unknown, ShuffleMode::Unknown);
        assert!(!unknown.active());
    }
}
