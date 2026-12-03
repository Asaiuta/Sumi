use crate::preferences::PlayerLayout;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Cover {
    pub center_x: f32,
    pub center_y: f32,
    pub edge: f32,
    pub radius: f32,
}

/// Sizes shared by the artwork column and its transport controls.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::player) struct AppleColumn {
    pub width: f32,
    pub cover_top: f32,
    pub cover_gap: f32,
    pub group_gap: f32,
    pub title_size: f32,
    pub time_size: f32,
    pub mode_icon: f32,
    pub skip_icon: f32,
    pub play_icon: f32,
}

impl AppleColumn {
    pub fn new(width: f32, height: f32) -> Self {
        let available = (height - 56. - 64.).max(0.);
        let cover_gap = height * 0.04;
        let group_gap = height * 0.016;
        let title_size = (height * 0.02).max(14.);
        let time_size = (height * 0.015).max(13.);
        let fixed =
            2.5 * title_size + 20. + 6. + 1.5 * time_size + 40. + 3. * group_gap + cover_gap;
        // Artwork and transport together use 118% of the fitted column width.
        let width = (width * 0.38)
            .min(height * 0.5)
            .min((available - fixed) / 1.18)
            .max(1.);
        Self {
            width,
            cover_top: 56. + (available - fixed - width * 1.18).max(0.) / 2.,
            cover_gap,
            group_gap,
            title_size,
            time_size,
            mode_icon: (height * 0.04).clamp(26., 48.),
            skip_icon: (height * 0.064).clamp(40., 80.),
            play_icon: (height * 0.044).clamp(28., 56.),
        }
    }

    pub fn button_size(self) -> f32 {
        self.width * 0.18
    }
}

#[derive(Clone, Copy)]
pub(super) struct FullLayout {
    pub width: f32,
    pub lyric_left: f32,
    pub cover: Option<Cover>,
    pub centered: bool,
    pub apple: Option<AppleColumn>,
}

pub(super) struct LyricVisibility {
    pub hidden: bool,
    pub available: bool,
    pub auto_center: bool,
    pub queue_open: bool,
}

impl FullLayout {
    pub fn new(
        mode: PlayerLayout,
        width: f32,
        height: f32,
        classic_ratio: f32,
        lyrics: LyricVisibility,
    ) -> Self {
        let split = width * mode.split_ratio(classic_ratio);
        let centered = !lyrics.queue_open
            && match mode {
                PlayerLayout::Classic => lyrics.hidden || (!lyrics.available && lyrics.auto_center),
                PlayerLayout::Apple => lyrics.hidden || !lyrics.available,
                PlayerLayout::FullCover | PlayerLayout::FullLyric => false,
            };
        let center_x = if centered { width / 2. } else { split / 2. };
        let apple = (mode == PlayerLayout::Apple).then(|| AppleColumn::new(width, height));
        let cover = match mode {
            PlayerLayout::Apple => apple.map(|column| Cover {
                center_x,
                center_y: column.cover_top + column.width / 2.,
                edge: column.width,
                radius: 12.,
            }),
            PlayerLayout::Classic => Some(Cover {
                center_x,
                center_y: 56. + (height - 136.) / 2. - height * 0.11,
                edge: ((split - 96.) * 0.85).max(200.).min(height * 0.5),
                radius: 32.,
            }),
            _ => None,
        };
        Self {
            width,
            lyric_left: if mode == PlayerLayout::FullLyric {
                80.
            } else {
                split
            },
            cover,
            centered,
            apple,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_column_matches_reference_viewports() {
        for (width, height, edge, top) in [(1200., 1000., 456., 113.7), (1280., 800., 400., 62.05)]
        {
            let column = AppleColumn::new(width, height);
            assert_eq!(column.width, edge);
            assert!((column.cover_top - top).abs() < 0.1);
        }
    }

    #[test]
    fn lyrics_and_queue_use_the_selected_layout() {
        for (w, h) in [(1280., 800.), (1600., 900.), (840., 550.)] {
            let layout = |mode, pure, lyrics, queue| {
                FullLayout::new(
                    mode,
                    w,
                    h,
                    0.6,
                    LyricVisibility {
                        hidden: pure,
                        available: lyrics,
                        auto_center: true,
                        queue_open: queue,
                    },
                )
            };
            let full = layout(PlayerLayout::FullLyric, true, true, false);
            assert!(!full.centered && full.cover.is_none());
            assert_eq!(full.lyric_left, 80.);
            assert_eq!(
                layout(PlayerLayout::Classic, false, true, false).lyric_left,
                0.6 * w
            );
            assert_eq!(
                layout(PlayerLayout::FullCover, false, true, false).lyric_left,
                0.5 * w
            );
            let apple = layout(PlayerLayout::Apple, false, false, false);
            assert_eq!(apple.cover.unwrap().center_x, w / 2.);
            assert!(apple.apple.unwrap().cover_top >= 56.);
            let queue = layout(PlayerLayout::Apple, true, false, true);
            assert_eq!(queue.cover.unwrap().center_x, 0.45 * w / 2.);
        }
    }
}
