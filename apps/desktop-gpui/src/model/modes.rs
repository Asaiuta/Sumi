use sumi_application::player::{RepeatMode, ShuffleMode};

pub fn repeat_label_key(mode: RepeatMode) -> &'static str {
    match mode {
        RepeatMode::Off => "assets.repeat_off",
        RepeatMode::All => "assets.repeat_all",
        RepeatMode::One => "assets.repeat_one",
    }
}

pub const fn repeat_icon(mode: RepeatMode) -> crate::assets::Icon {
    match mode {
        RepeatMode::Off | RepeatMode::All => crate::assets::Icon::Repeat,
        RepeatMode::One => crate::assets::Icon::Repeat1,
    }
}

pub const fn shuffle_icon(mode: ShuffleMode) -> crate::assets::Icon {
    match mode {
        ShuffleMode::Off => crate::assets::Icon::PlayOrder,
        ShuffleMode::On => crate::assets::Icon::Shuffle,
    }
}

pub fn shuffle_label_key(mode: ShuffleMode) -> &'static str {
    match mode {
        ShuffleMode::Off => "assets.shuffle_off",
        ShuffleMode::On => "assets.shuffle_on",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_service_mode_has_a_presentation_label() {
        for (label, translated) in [
            (repeat_label_key(RepeatMode::Off), "不循环"),
            (repeat_label_key(RepeatMode::All), "列表循环"),
            (repeat_label_key(RepeatMode::One), "单曲循环"),
            (shuffle_label_key(ShuffleMode::Off), "随机关"),
            (shuffle_label_key(ShuffleMode::On), "随机开"),
        ] {
            assert_eq!(
                crate::i18n::text_in(label, crate::i18n::Locale::Chinese),
                translated
            );
        }
    }

    #[test]
    fn service_mode_json_names_remain_the_playback_wire_values() {
        assert_eq!(serde_json::to_value(RepeatMode::Off).unwrap(), "off");
        assert_eq!(serde_json::to_value(RepeatMode::All).unwrap(), "all");
        assert_eq!(serde_json::to_value(RepeatMode::One).unwrap(), "one");
        assert_eq!(serde_json::to_value(ShuffleMode::Off).unwrap(), "off");
        assert_eq!(serde_json::to_value(ShuffleMode::On).unwrap(), "on");
    }
}
