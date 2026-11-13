//! Service values are parsed once. Presentation and keyboard/click transitions
//! share these modes; an unknown value explicitly resets to off on activation.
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
    pub fn next_wire(self) -> &'static str {
        match self {
            Self::Off => "all",
            Self::All => "one",
            Self::One | Self::Unknown => "off",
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
    pub fn next_wire(self) -> &'static str {
        match self {
            Self::Off => "on",
            Self::On | Self::Heartbeat | Self::Unknown => "off",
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
    fn repeat_cycle_and_unknown_recovery_preserve_service_values() {
        let mut mode = RepeatMode::parse("off");
        for (label, next) in [("不循环", "all"), ("列表循环", "one"), ("单曲循环", "off")]
        {
            assert_eq!(mode.label(), label);
            assert_eq!(mode.next_wire(), next);
            mode = RepeatMode::parse(mode.next_wire());
        }
        assert_eq!(mode, RepeatMode::Off);
        let unknown = RepeatMode::parse("future-mode");
        assert_eq!(unknown, RepeatMode::Unknown);
        assert!(!unknown.active());
        assert_eq!(unknown.next_wire(), "off");
    }
    #[test]
    fn shuffle_handles_heartbeat_and_unknown_without_treating_them_as_on() {
        assert_eq!(ShuffleMode::parse("off").next_wire(), "on");
        assert_eq!(ShuffleMode::parse("on").next_wire(), "off");
        let heartbeat = ShuffleMode::parse("heartbeat");
        assert!(heartbeat.active());
        assert_eq!(heartbeat.label(), "心动模式");
        assert_eq!(heartbeat.next_wire(), "off");
        let unknown = ShuffleMode::parse("invalid");
        assert_eq!(unknown, ShuffleMode::Unknown);
        assert!(!unknown.active());
        assert_eq!(unknown.next_wire(), "off");
    }
}
