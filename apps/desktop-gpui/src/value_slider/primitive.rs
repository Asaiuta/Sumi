//! Shared geometry, paint and GPUI hit behavior for transport and numeric sliders.
use super::SliderStyle;
use gpui_kit::{
    base::slider::{Slider, SliderIndicator, SliderState, SliderThumb, SliderTrack},
    prelude::FluentBuilder,
    *,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Fill {
    Start,
    Center,
}

pub(crate) struct Appearance {
    pub style: SliderStyle,
    pub ratio: f32,
    pub thumb: f32,
    pub fill: Fill,
    pub disabled: bool,
    pub label: SharedString,
    /// How far a vertical thumb may extend beyond the rail's ends.
    pub vertical_bleed: f32,
    pub overlay: Option<super::range_overlay::RangeOverlay>,
    /// An absolute horizontal thumb center, used when the owner has measured its rail.
    pub horizontal_thumb_x: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Geometry {
    thumb: f32,
    horizontal_thumb_x: Option<f32>,
    fill_start: f32,
    fill_length: f32,
}

impl Geometry {
    fn new(appearance: &Appearance) -> Self {
        let style = appearance.style;
        let ratio = appearance.ratio;
        let thumb = if style.vertical && style.height > 0. {
            let inset = (appearance.thumb / 2. - appearance.vertical_bleed)
                .max(0.)
                .min(style.height / 2.);
            (ratio * style.height).clamp(inset, style.height - inset) / style.height
        } else {
            ratio
        };
        let (fill_start, fill_end) = match appearance.fill {
            Fill::Start => (0., ratio),
            Fill::Center => (ratio.min(0.5), ratio.max(0.5)),
        };
        Self {
            thumb,
            horizontal_thumb_x: if style.vertical {
                None
            } else {
                appearance.horizontal_thumb_x
            },
            fill_start,
            fill_length: fill_end - fill_start,
        }
    }
}

pub(crate) fn render(
    state: &Entity<SliderState>,
    appearance: Appearance,
    on_thumb_hover: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Slider {
    let style = appearance.style;
    let geometry = Geometry::new(&appearance);
    let thumb = appearance.thumb;
    let axis = if style.vertical {
        Axis::Vertical
    } else {
        Axis::Horizontal
    };
    let indicator = SliderIndicator::new(state)
        .relative()
        .rounded_full()
        .bg(style.track)
        .when(!style.vertical, |el| el.w_full().h(px(style.rail)))
        .when(style.vertical, |el| el.h_full().w(px(style.rail)))
        .child(
            div()
                .absolute()
                .rounded_full()
                .bg(rgb(style.ink))
                .when(!style.vertical, |el| {
                    el.bottom_0()
                        .left(relative(geometry.fill_start))
                        .h_full()
                        .w(relative(geometry.fill_length))
                })
                .when(style.vertical, |el| {
                    el.left_0()
                        .bottom(relative(geometry.fill_start))
                        .w_full()
                        .h(relative(geometry.fill_length))
                }),
        )
        .when(matches!(appearance.fill, Fill::Center), |el| {
            el.child(
                div()
                    .absolute()
                    .bg(crate::controls::tint(style.ink, 0.2))
                    .when(style.vertical, |el| {
                        el.bottom(relative(0.5))
                            .mb(px(-style.rail * 0.2))
                            .left(px(-style.rail * 0.6))
                            .w(px(style.rail * 2.2))
                            .h(px(style.rail * 0.4))
                    })
                    .when(!style.vertical, |el| {
                        el.left(relative(0.5))
                            .ml(px(-style.rail * 0.2))
                            .top(px(-style.rail * 0.6))
                            .h(px(style.rail * 2.2))
                            .w(px(style.rail * 0.4))
                    }),
            )
        })
        .children(
            appearance
                .overlay
                .filter(|_| !style.vertical)
                .map(|overlay| overlay.render(style)),
        )
        .child(
            SliderThumb::new(state)
                .disabled(appearance.disabled)
                .on_hover(on_thumb_hover)
                .axis(axis)
                .absolute()
                .size(px(thumb))
                .opacity(if style.thumb > 0. {
                    (thumb / style.thumb).clamp(0., 1.)
                } else {
                    0.
                })
                .rounded_full()
                .bg(rgb(style.ink))
                .shadow_sm()
                .when(!style.vertical, |el| {
                    let el = match geometry.horizontal_thumb_x {
                        Some(x) => el.left(px(x)),
                        None => el.left(relative(geometry.thumb)),
                    };
                    el.ml(px(-thumb / 2.)).top(px((style.rail - thumb) / 2.))
                })
                .when(style.vertical, |el| {
                    el.bottom(px(geometry.thumb * style.height))
                        .mb(px(-thumb / 2.))
                        .left(px((style.rail - thumb) / 2.))
                }),
        );
    Slider::new(state)
        .axis(axis)
        .disabled(appearance.disabled)
        .w_full()
        .h(px(style.height))
        .accessibility_label(appearance.label)
        .child(
            SliderTrack::new(state)
                .axis(axis)
                .disabled(appearance.disabled)
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(indicator),
        )
}

pub(crate) fn horizontal_thumb_center_x(width: f32, ratio: f32, endpoint_inset: f32) -> f32 {
    (width * ratio).clamp(endpoint_inset, (width - endpoint_inset).max(endpoint_inset))
}

#[cfg(test)]
mod tests {
    use super::{Appearance, Fill, Geometry, SliderStyle, horizontal_thumb_center_x};
    use gpui_kit::rgb;

    fn appearance(ratio: f32, scale: f32) -> Appearance {
        Appearance {
            style: SliderStyle {
                ink: 0,
                track: rgb(0).into(),
                height: 160. * scale,
                rail: 5. * scale,
                thumb: 16. * scale,
                vertical: true,
            },
            ratio,
            thumb: 16. * scale,
            fill: Fill::Center,
            disabled: false,
            label: "EQ".into(),
            vertical_bleed: 2. * scale,
            overlay: None,
            horizontal_thumb_x: None,
        }
    }

    #[test]
    fn bipolar_fill_reaches_value_while_thumb_stays_inside_edge_inset() {
        let center = Geometry::new(&appearance(0.5, 1.));
        assert_eq!(center.thumb, 0.5);
        assert_eq!(center.fill_start, 0.5);
        assert_eq!(center.fill_length, 0.);
        let negative = Geometry::new(&appearance(0.25, 1.));
        assert_eq!(negative.thumb * 160., 40.);
        assert_eq!(negative.fill_start * 160., 40.);
        assert_eq!(negative.fill_length * 160., 40.);
        let positive = Geometry::new(&appearance(0.75, 1.));
        assert_eq!(positive.thumb * 160., 120.);
        assert_eq!(positive.fill_start * 160., 80.);
        assert_eq!(positive.fill_length * 160., 40.);
        let low = Geometry::new(&appearance(0., 1.));
        assert_eq!(low.thumb * 160., 6.);
        assert_eq!(low.fill_start, 0.);
        assert_eq!(low.fill_length, 0.5);
        let high = Geometry::new(&appearance(1., 1.));
        assert_eq!(high.thumb * 160., 154.);
        assert_eq!(high.fill_start, 0.5);
        assert_eq!(high.fill_length, 0.5);
        for ratio in [0., 0.25, 0.5, 0.75, 1.] {
            let geometry = Geometry::new(&appearance(ratio, 1.));
            assert_eq!(geometry, Geometry::new(&appearance(ratio, 1.25)));
            assert_eq!(geometry, Geometry::new(&appearance(ratio, 2.)));
            let endpoint = if ratio < 0.5 {
                geometry.fill_start
            } else {
                geometry.fill_start + geometry.fill_length
            };
            assert!((endpoint - ratio).abs() < 1e-6);
            assert!((6. / 160. ..=154. / 160.).contains(&geometry.thumb));
        }
    }

    #[test]
    fn transport_fill_and_volume_edge_inset_are_preserved() {
        let mut legacy = appearance(0., 1.);
        legacy.fill = Fill::Start;
        legacy.vertical_bleed = 2.;
        assert_eq!(Geometry::new(&legacy).thumb * 160., 6.);
        assert_eq!(Geometry::new(&legacy).fill_length, 0.);
        legacy.ratio = 1.;
        assert_eq!(Geometry::new(&legacy).thumb * 160., 154.);
        assert_eq!(Geometry::new(&legacy).fill_length, 1.);
        legacy.style.vertical = false;
        assert_eq!(Geometry::new(&legacy).thumb, 1.);
        legacy.ratio = 0.37;
        assert_eq!(Geometry::new(&legacy).fill_length, 0.37);
    }

    #[test]
    fn setting_thumb_center_keeps_scaled_endpoint_inset_and_midpoint() {
        for (width, scale) in [(100., 1.), (150., 1.5), (200., 2.)] {
            let inset = 5. * scale;
            assert_eq!(horizontal_thumb_center_x(width, 0., inset), inset);
            assert_eq!(horizontal_thumb_center_x(width, 0.5, inset), width * 0.5);
            assert_eq!(horizontal_thumb_center_x(width, 1., inset), width - inset);
        }
        assert_eq!(horizontal_thumb_center_x(6., 0.5, 5.), 5.);

        let mut setting = appearance(0.5, 1.);
        setting.style.vertical = false;
        setting.horizontal_thumb_x = Some(horizontal_thumb_center_x(100., 0., 5.));
        assert_eq!(Geometry::new(&setting).horizontal_thumb_x, Some(5.));
    }
}
