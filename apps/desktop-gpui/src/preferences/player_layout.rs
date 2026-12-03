use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayerLayout {
    #[default]
    Classic,
    FullCover,
    FullLyric,
    Apple,
}

impl PlayerLayout {
    pub const ALL: [Self; 4] = [Self::Classic, Self::FullCover, Self::FullLyric, Self::Apple];

    pub fn label(self) -> &'static str {
        match self {
            Self::Classic => crate::tr!("settings.classic_player_layout"),
            Self::FullCover => crate::tr!("settings.fullscreen_cover"),
            Self::FullLyric => crate::tr!("settings.option_full_lyric_layout"),
            Self::Apple => crate::tr!("settings.option_apple_layout"),
        }
    }

    pub fn split_ratio(self, classic_ratio: f32) -> f32 {
        match self {
            Self::Classic => classic_ratio,
            Self::FullCover | Self::FullLyric => 0.5,
            Self::Apple => 0.45,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::Preferences;

    #[test]
    fn saved_layouts_round_trip() {
        let baseline = Preferences {
            cover_ratio: 0.58,
            ..Default::default()
        };
        for layout in PlayerLayout::ALL {
            let saved = serde_json::to_value(Preferences {
                player_layout: layout,
                ..baseline.clone()
            })
            .unwrap();
            assert!(saved.get("player_layout").is_some());
            assert_eq!(
                serde_json::from_value::<Preferences>(saved)
                    .unwrap()
                    .player_layout,
                layout
            );
        }
    }
}
