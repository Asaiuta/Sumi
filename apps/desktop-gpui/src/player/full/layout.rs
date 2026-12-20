use crate::preferences::PlayerLayout;
use gpui_kit::{Bounds, Pixels, Point, base::motion::Easing, point, px, size};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Cover {
    pub center_x: f32,
    pub center_y: f32,
    pub edge: f32,
    pub radius: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::player) struct CoverPresentation {
    pub bounds: Bounds<Pixels>,
    pub radius: f32,
    pub opacity: f32,
    pub mask: f32,
}

impl CoverPresentation {
    pub(super) fn square(cover: Cover) -> Self {
        Self {
            bounds: Bounds::new(
                point(
                    px(cover.center_x - cover.edge / 2.),
                    px(cover.center_y - cover.edge / 2.),
                ),
                size(px(cover.edge), px(cover.edge)),
            ),
            radius: cover.radius,
            opacity: 1.,
            mask: 0.,
        }
    }

    pub(super) fn fullscreen(width: f32, height: f32) -> Self {
        Self {
            bounds: Bounds::new(point(px(0.), px(0.)), size(px(width * 0.6), px(height))),
            radius: 0.,
            opacity: 1.,
            mask: 1.,
        }
    }

    fn hidden(self) -> Self {
        Self {
            opacity: 0.,
            ..self
        }
    }

    fn interpolate(self, target: Self, amount: f32) -> Self {
        Self {
            bounds: interpolate_bounds(self.bounds, target.bounds, amount),
            radius: mix(self.radius, target.radius, amount),
            opacity: mix(self.opacity, target.opacity, amount),
            mask: mix(self.mask, target.mask, amount),
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::player) struct LayoutPresentation {
    pub cover: Option<CoverPresentation>,
    pub lyrics: Point<Pixels>,
}

impl LayoutPresentation {
    fn interpolate(self, target: Self, amount: f32) -> Self {
        let cover = match (self.cover, target.cover) {
            (Some(from), Some(to)) => Some(from.interpolate(to, amount)),
            (Some(from), None) => Some(from.interpolate(from.hidden(), amount)),
            (None, Some(to)) => Some(to.hidden().interpolate(to, amount)),
            (None, None) => None,
        };
        Self {
            cover,
            lyrics: self.lyrics + (target.lyrics - self.lyrics) * amount,
        }
    }
}

pub(in crate::player) struct LayoutMotion {
    from: LayoutPresentation,
    started: Instant,
}

impl LayoutMotion {
    const DURATION: Duration = Duration::from_millis(500);

    pub fn new(from: LayoutPresentation) -> Self {
        Self {
            from,
            started: Instant::now(),
        }
    }

    pub fn needs_full_cover(&self) -> bool {
        self.from.cover.is_some_and(|cover| cover.mask > 0.)
    }

    pub fn progress(&self) -> f32 {
        let elapsed = self.started.elapsed().as_secs_f32() / Self::DURATION.as_secs_f32();
        Easing::CubicBezier {
            x1: 0.4,
            y1: 0.,
            x2: 0.2,
            y2: 1.,
        }
        .sample(elapsed.clamp(0., 1.))
    }

    pub fn finished(&self) -> bool {
        self.started.elapsed() >= Self::DURATION
    }

    pub(super) fn sample(&self, target: LayoutPresentation, progress: f32) -> LayoutPresentation {
        self.from.interpolate(target, progress)
    }
}

fn mix(from: f32, to: f32, amount: f32) -> f32 {
    from + (to - from) * amount
}

fn interpolate_bounds(from: Bounds<Pixels>, to: Bounds<Pixels>, amount: f32) -> Bounds<Pixels> {
    Bounds::new(
        from.origin + (to.origin - from.origin) * amount,
        size(
            from.size.width + (to.size.width - from.size.width) * amount,
            from.size.height + (to.size.height - from.size.height) * amount,
        ),
    )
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
        Self::with_metadata(width, height, false, false)
    }

    fn with_metadata(width: f32, height: f32, album: bool, alias: bool) -> Self {
        let available = (height - 56. - 64.).max(0.);
        let cover_gap = height * 0.04;
        let group_gap = height * 0.016;
        let title_size = (height * 0.02).max(14.);
        let time_size = (height * 0.015).max(13.);
        let fixed = 2.5 * title_size
            + 20.
            + 6.
            + 1.5 * time_size
            + 40.
            + 3. * group_gap
            + cover_gap
            + time_size
            + 2. * (1. + super::TrackInfoStyle::BADGE_PADDING_Y)
            + group_gap
            + if album { time_size * 1.3 } else { 0. }
            + if alias { time_size * 1.2 } else { 0. };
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
    pub(super) fn fit_apple_metadata(&mut self, height: f32, album: bool, alias: bool) {
        if let Some(cover) = self.cover.as_mut().filter(|_| self.apple.is_some()) {
            let column = AppleColumn::with_metadata(self.width, height, album, alias);
            cover.edge = column.width;
            cover.center_y = column.cover_top + column.width / 2.;
            self.apple = Some(column);
        }
    }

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
    fn apple_column_reserves_room_for_track_metadata() {
        for (width, height, edge, top) in [(1200., 1000., 456., 92.4), (1280., 800., 378.5, 56.)] {
            let column = AppleColumn::new(width, height);
            assert!((column.width - edge).abs() < 0.1);
            assert!((column.cover_top - top).abs() < 0.1);
            let detailed = AppleColumn::with_metadata(width, height, true, true);
            assert!(detailed.width <= column.width);
            assert!(detailed.cover_top <= column.cover_top);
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

    #[test]
    fn every_layout_pair_interpolates_visible_artwork_and_lyrics() {
        let layout = |mode| {
            let target = FullLayout::new(
                mode,
                1280.,
                800.,
                0.45,
                LyricVisibility {
                    hidden: false,
                    available: true,
                    auto_center: true,
                    queue_open: false,
                },
            );
            LayoutPresentation {
                cover: match mode {
                    PlayerLayout::FullCover => Some(CoverPresentation::fullscreen(1280., 800.)),
                    _ => target.cover.map(CoverPresentation::square),
                },
                lyrics: point(px(target.lyric_left), px(56.)),
            }
        };
        for from in PlayerLayout::ALL {
            for to in PlayerLayout::ALL.into_iter().filter(|to| *to != from) {
                let source = layout(from);
                let target = layout(to);
                let mid = source.interpolate(target, 0.5);
                let cover = mid.cover.unwrap();
                if let (Some(a), Some(b)) = (source.cover, target.cover) {
                    assert!(cover.bounds != a.bounds && cover.bounds != b.bounds);
                    assert_eq!(cover.opacity, 1.);
                    assert_eq!(cover.mask, (a.mask + b.mask) / 2.);
                    assert_eq!(cover.radius, (a.radius + b.radius) / 2.);
                } else {
                    assert_eq!(cover.opacity, 0.5);
                    assert_eq!(cover.radius, source.cover.or(target.cover).unwrap().radius);
                }
                assert_eq!(mid.lyrics.x, (source.lyrics.x + target.lyrics.x) / 2.);
            }
        }
    }
}
