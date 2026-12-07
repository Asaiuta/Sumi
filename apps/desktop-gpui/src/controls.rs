//! SPlayer-Next control geometry and interaction timing, shared by native surfaces.
use crate::assets::{Icon, icon};
use crate::theme::tokens;
use gpui_kit::{
    base::{
        Button,
        motion::{self, Easing, Interpolate, Transition},
    },
    prelude::FluentBuilder,
    *,
};
use std::time::{Duration, Instant};

mod ripple;
mod tabs;

pub use tabs::BarTabs;

pub fn ease(milliseconds: u64) -> Transition {
    Transition::new(Duration::from_millis(milliseconds)).easing(Easing::CubicBezier {
        x1: 0.25,
        y1: 0.1,
        x2: 0.25,
        y2: 1.0,
    })
}

/// Tailwind's default curve, used by Next's buttons, rows and navigation.
pub fn standard(milliseconds: u64) -> Transition {
    Transition::new(Duration::from_millis(milliseconds)).easing(Easing::CubicBezier {
        x1: 0.4,
        y1: 0.,
        x2: 0.2,
        y2: 1.,
    })
}

pub fn spring_cover() -> Transition {
    Transition::new(Duration::from_millis(500)).easing(Easing::CubicBezier {
        x1: 0.34,
        y1: 1.56,
        x2: 0.64,
        y2: 1.0,
    })
}

pub fn ease_out(milliseconds: u64) -> Transition {
    Transition::new(Duration::from_millis(milliseconds)).easing(Easing::CubicBezier {
        x1: 0.,
        y1: 0.,
        x2: 0.2,
        y2: 1.,
    })
}

pub fn tint(color: u32, alpha: f32) -> Hsla {
    let mut color: Hsla = rgb(color).into();
    color.a = alpha;
    color
}

/// CSS color transitions interpolate channels rather than rotating HSL hue.
#[derive(Clone, PartialEq)]
pub struct RgbTransition(pub Rgba);
impl Interpolate for RgbTransition {
    fn interpolate(&self, target: &Self, progress: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * progress;
        Self(Rgba {
            r: mix(self.0.r, target.0.r),
            g: mix(self.0.g, target.0.g),
            b: mix(self.0.b, target.0.b),
            a: mix(self.0.a, target.0.a),
        })
    }
}

/// Installed Next's shared popup/dialog entrance and exit curves.
pub fn reveal(open: bool) -> Transition {
    Transition::new(Duration::from_millis(if open { 200 } else { 150 })).easing(if open {
        Easing::CubicBezier {
            x1: 0.16,
            y1: 1.,
            x2: 0.3,
            y2: 1.,
        }
    } else {
        Easing::CubicBezier {
            x1: 0.42,
            y1: 0.,
            x2: 1.,
            y2: 1.,
        }
    })
}

pub fn checkbox(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    checked: bool,
    partial: bool,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::base::Checkbox {
    let id = id.into();
    let colors = crate::theme::colors(cx);
    let selected = checked || partial;
    let fill = motion::transition(
        (id.clone(), "checked-fill"),
        if selected { 1. } else { 0. },
        standard(200),
        window,
        cx,
    );
    gpui_kit::base::Checkbox::new(id)
        .accessibility_label(name)
        .checked(checked)
        .indeterminate(partial)
        .size(px(16.))
        .flex_shrink_0()
        .rounded(px(5.))
        .border_1()
        .border_color(if selected {
            rgb(colors.accent).into()
        } else {
            tint(colors.ink, 0.35)
        })
        .bg(tint(colors.accent, fill))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .hover(move |s| {
            s.border_color(if selected {
                rgb(colors.accent).into()
            } else {
                tint(colors.ink, 0.55)
            })
        })
        .when(selected, |el| {
            el.child(
                svg()
                    .path(if partial {
                        Icon::Minus.path()
                    } else {
                        Icon::Check.path()
                    })
                    .size(px(12.))
                    .text_color(rgb(colors.on_accent))
                    .opacity(fill),
            )
        })
}

pub fn radio(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    scale: f32,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::base::Radio {
    let id = id.into();
    let label = label.into();
    let colors = crate::theme::colors(cx);
    let fill = motion::transition(
        (id.clone(), "radio-dot"),
        if checked { 1. } else { 0. },
        standard(200),
        window,
        cx,
    );
    gpui_kit::base::Radio::new(id)
        .accessibility_label(label.clone())
        .checked(checked)
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(8. * scale))
        .child(
            div()
                .size(px(18. * scale))
                .flex_shrink_0()
                .rounded_full()
                .border_1()
                .border_color(if checked {
                    rgb(colors.accent).into()
                } else {
                    tint(colors.ink, 0.35)
                })
                .bg(tint(colors.accent, 0.1 * fill))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(8. * scale * (0.6 + 0.4 * fill)))
                        .rounded_full()
                        .bg(tint(colors.accent, fill)),
                ),
        )
        .child(crate::typography::label(label))
}

pub fn toggle_scaled(
    id: &'static str,
    label: &'static str,
    checked: bool,
    scale: f32,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::base::Switch {
    toggle_scaled_with_off_track_opacity(id, label, checked, scale, 0.2, window, cx)
}

pub fn toggle_scaled_with_off_track_opacity(
    id: &'static str,
    label: &'static str,
    checked: bool,
    scale: f32,
    off_track_opacity: f32,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::base::Switch {
    let unit = |value| px(value * scale);
    let state = window.use_keyed_state((ElementId::from(id), "switch-state"), cx, |_, _| {
        Interaction::default()
    });
    let hovered = state.read(cx).hovered;
    let pressed = state.read(cx).pressed;
    let position = motion::transition(
        (id, "position"),
        if checked { 1. } else { 0. },
        standard(300),
        window,
        cx,
    );
    let width = motion::transition(
        (id, "width"),
        if pressed { 20. } else { 16. },
        standard(300),
        window,
        cx,
    );
    let color: Hsla = tint(
        crate::theme::colors(cx).ink,
        if hovered { 0.3 } else { off_track_opacity },
    )
    .interpolate(
        &tint(
            crate::theme::colors(cx).accent,
            if hovered { 0.7 } else { 0.8 },
        ),
        position,
    );
    let down = state.clone();
    let up = state.clone();
    let outside = state.clone();
    gpui_kit::base::Switch::new(id)
        .checked(checked)
        .accessibility_label(label)
        .w(unit(40.))
        .h(unit(22.))
        .rounded_full()
        .relative()
        .cursor_pointer()
        .bg(color)
        .child(
            div()
                .absolute()
                .left(unit(3. + (34. - width) * position))
                .top(unit(3.))
                .w(unit(width))
                .h(unit(16.))
                .rounded_full()
                .bg(rgb(tokens::WHITE)),
        )
        .on_hover(move |value, _, cx| {
            state.update(cx, |state, cx| {
                state.hovered = *value;
                cx.notify();
            })
        })
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            down.update(cx, |state, cx| {
                state.pressed = true;
                cx.notify();
            })
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            up.update(cx, |state, cx| {
                state.pressed = false;
                cx.notify();
            })
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            outside.update(cx, |state, cx| {
                state.pressed = false;
                cx.notify();
            })
        })
}

#[derive(Default)]
struct Interaction {
    hovered: bool,
    pressed: bool,
    ripple: Option<Instant>,
    bounds: Bounds<Pixels>,
    origin: Point<Pixels>,
}

#[derive(IntoElement)]
pub struct ActionButton {
    id: ElementId,
    base: Button,
    icon: Option<crate::assets::Icon>,
    icon_swap: Option<(crate::assets::Icon, crate::assets::Icon, bool)>,
    label: Option<SharedString>,
    trailing_icon: Option<crate::assets::Icon>,
    edge: f32,
    glyph: f32,
    ink: u32,
    content_opacity: f32,
    background: u32,
    radius: f32,
    fill: f32,
    hover_fill: f32,
    pressed_fill: Option<f32>,
    ripple: bool,
    disabled: bool,
    selected: bool,
    color: ActionColor,
    text_scale: f32,
}

#[derive(Clone, Copy)]
enum ActionColor {
    Custom,
    Foreground,
    Primary,
    PrimaryText,
}

fn button_padding(height: f32) -> f32 {
    if height <= 24. {
        6.
    } else if height <= 32. {
        10.
    } else {
        14.
    }
}

impl ActionButton {
    pub fn new(
        id: impl Into<ElementId>,
        label: &str,
        icon: crate::assets::Icon,
        edge: f32,
        ink: u32,
    ) -> Self {
        let accessibility_label = crate::i18n::control_label(label).into_owned().into();
        Self::with_icon(id, accessibility_label, Some(icon), edge, ink)
    }

    fn with_icon(
        id: impl Into<ElementId>,
        accessibility_label: SharedString,
        icon: Option<crate::assets::Icon>,
        edge: f32,
        ink: u32,
    ) -> Self {
        let id = id.into();
        Self {
            base: Button::new(id.clone())
                .accessibility_label(accessibility_label)
                .size(px(edge))
                .flex_shrink_0()
                .relative()
                .cursor_pointer(),
            id,
            icon,
            icon_swap: None,
            label: None,
            trailing_icon: None,
            edge,
            ink,
            content_opacity: 1.,
            background: ink,
            glyph: 20.,
            radius: edge / 2.,
            fill: 0.,
            hover_fill: 0.08,
            pressed_fill: None,
            ripple: false,
            disabled: false,
            selected: false,
            color: ActionColor::Custom,
            text_scale: 1.,
        }
    }
    /// Text and icon actions use the same pointer state, timing and ripple as
    /// circular controls. The hidden content reserves the unscaled hit box.
    pub fn labeled(id: impl Into<ElementId>, label: &str, height: f32) -> Self {
        let mut button = Self::with_icon(id, label.to_owned().into(), None, height, 0);
        button.base = button.base.w_auto().px(px(button_padding(height)));
        button.icon = None;
        button.label = Some(label.to_owned().into());
        button.glyph = 16.;
        button.radius = 6.;
        button.ripple = true;
        button.secondary()
    }
    /// Use the surface's foreground with the standard circular hover feedback.
    pub fn ghost(mut self, ink: u32) -> Self {
        self.color = ActionColor::Custom;
        self.ink = ink;
        self.background = ink;
        self.fill = 0.;
        self.hover_fill = 0.08;
        self.pressed_fill = None;
        self
    }
    pub fn secondary(mut self) -> Self {
        self.color = ActionColor::Foreground;
        self.fill = 0.12;
        self.hover_fill = 0.18;
        self.pressed_fill = None;
        self
    }
    pub fn primary(mut self) -> Self {
        self.color = ActionColor::Primary;
        self.fill = 1.;
        self.hover_fill = 0.9;
        self.pressed_fill = Some(0.8);
        self
    }
    /// Match a primary text action: no hover surface, only a color fade.
    pub fn primary_text(mut self) -> Self {
        self.color = ActionColor::PrimaryText;
        self.fill = 0.;
        self.hover_fill = 0.;
        self.pressed_fill = Some(0.);
        self
    }
    pub fn solid(mut self, background: u32, foreground: u32) -> Self {
        self.color = ActionColor::Custom;
        self.background = background;
        self.ink = foreground;
        self.fill = 1.;
        self.hover_fill = 0.9;
        self.pressed_fill = Some(0.8);
        self
    }
    /// Scale owned geometry with a containing modal. Pointer press scaling stays
    /// independent and continues to reserve its normal hit box.
    pub fn scaled(mut self, scale: f32) -> Self {
        self.base = self.base.h(px(self.edge * scale));
        if self.label.is_some() {
            self.base = self.base.px(px(button_padding(self.edge) * scale));
        } else {
            self.base = self.base.w(px(self.edge * scale));
        }
        self.edge *= scale;
        self.glyph *= scale;
        self.radius *= scale;
        self.text_scale *= scale;
        self
    }
    pub fn tonal(mut self, color: u32) -> Self {
        self.color = ActionColor::Custom;
        self.ink = color;
        self.background = color;
        self.fill = 0.16;
        self.hover_fill = 0.22;
        self.pressed_fill = Some(0.28);
        self
    }
    pub fn round(mut self) -> Self {
        self.radius = self.edge / 2.;
        self
    }
    pub fn glyph(mut self, size: f32) -> Self {
        self.glyph = size;
        self
    }
    /// Select a state-dependent glyph without changing the accessible action.
    pub fn icon(mut self, icon: crate::assets::Icon) -> Self {
        self.icon = Some(icon);
        self.icon_swap = None;
        self
    }
    pub fn swap_icons(
        mut self,
        off: crate::assets::Icon,
        on: crate::assets::Icon,
        active: bool,
    ) -> Self {
        self.icon = Some(if active { on } else { off });
        self.icon_swap = Some((off, on, active));
        self
    }
    pub fn map_icon(mut self, map: impl Fn(crate::assets::Icon) -> crate::assets::Icon) -> Self {
        if let Some((off, on, active)) = self.icon_swap {
            return self.swap_icons(map(off), map(on), active);
        }
        self.icon = self.icon.map(map);
        self
    }
    pub fn trailing_icon(mut self, icon: crate::assets::Icon) -> Self {
        self.trailing_icon = Some(icon);
        self
    }
    pub fn fill(mut self, alpha: f32) -> Self {
        self.fill = alpha;
        self
    }
    pub fn content_opacity(mut self, alpha: f32) -> Self {
        self.content_opacity = alpha;
        self
    }
    pub fn hover_fill(mut self, alpha: f32) -> Self {
        self.hover_fill = alpha;
        self
    }
    pub fn ripple(mut self, enabled: bool) -> Self {
        self.ripple = enabled;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self.base = self.base.disabled(disabled);
        self
    }
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.base = self.base.on_click(handler);
        self
    }
}
impl Styled for ActionButton {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}
impl InteractiveElement for ActionButton {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}
impl StatefulInteractiveElement for ActionButton {}
impl gpui_kit::component::Selectable for ActionButton {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
    fn is_selected(&self) -> bool {
        self.selected
    }
}

impl RenderOnce for ActionButton {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = crate::theme::colors(cx);
        match self.color {
            ActionColor::Custom => {}
            ActionColor::Foreground => {
                self.ink = colors.ink;
                self.background = colors.ink;
            }
            ActionColor::Primary => {
                self.ink = colors.on_accent;
                self.background = colors.accent;
            }
            ActionColor::PrimaryText => {
                self.ink = colors.accent;
                self.background = colors.accent;
            }
        }
        let state = window.use_keyed_state((self.id.clone(), "interaction"), cx, |_, _| {
            Interaction::default()
        });
        let hovered = (state.read(cx).hovered || self.selected) && !self.disabled;
        let pressed = state.read(cx).pressed && !self.disabled;
        let content_opacity = if matches!(self.color, ActionColor::PrimaryText) {
            motion::transition(
                (self.id.clone(), "content-opacity"),
                self.content_opacity
                    * if pressed {
                        0.5
                    } else if hovered {
                        0.7
                    } else {
                        1.
                    },
                standard(200),
                window,
                cx,
            )
        } else {
            self.content_opacity
        };
        let scale = motion::transition(
            (self.id.clone(), "press-scale"),
            if pressed { 0.96 } else { 1. },
            standard(200),
            window,
            cx,
        );
        let alpha = motion::transition(
            (self.id.clone(), "fill"),
            if pressed {
                self.pressed_fill.unwrap_or(self.hover_fill + 0.06)
            } else if hovered {
                self.hover_fill
            } else {
                self.fill
            },
            standard(200),
            window,
            cx,
        );
        let hover = state.clone();
        let down = state.clone();
        let up = state.clone();
        let bounds_state = state.clone();
        let enabled = self.ripple && !self.disabled && !cx.reduce_motion();
        if !enabled && state.read(cx).ripple.is_some() {
            state.update(cx, |state, _| state.ripple = None);
        }
        let ripple = state.read(cx).ripple.and_then(|start| {
            let progress = start.elapsed().as_secs_f32() / 0.6;
            (progress < 1.).then_some((progress, state.read(cx).origin))
        });
        if ripple.is_some() {
            window.request_animation_frame();
        }
        let swap = self.icon_swap.map(|(off, on, active)| {
            let progress = motion::transition(
                (self.id.clone(), "icon-swap"),
                if active { 1. } else { 0. },
                Transition::new(Duration::from_millis(300)).easing(Easing::CubicBezier {
                    x1: 0.2,
                    y1: 0.,
                    x2: 0.,
                    y2: 1.,
                }),
                window,
                cx,
            );
            (off, on, progress)
        });
        let content = |scale: f32| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6. * scale * self.text_scale))
                .text_size(px(if self.edge / self.text_scale <= 24. {
                    12.
                } else {
                    14.
                } * scale
                    * self.text_scale))
                .line_height(px(if self.edge / self.text_scale <= 24. {
                    16.
                } else {
                    20.
                } * scale
                    * self.text_scale))
                .text_color(rgb(self.ink))
                .opacity(content_opacity)
                .when_some(self.icon.filter(|_| swap.is_none()), |el, icon_kind| {
                    el.child(icon(icon_kind, self.glyph * scale, self.ink))
                })
                .when_some(swap, |el, (off, on, progress)| {
                    let edge = self.glyph * scale;
                    el.child(
                        div().relative().size(px(edge)).children(
                            [(off, 1. - progress), (on, progress)]
                                .into_iter()
                                .filter(|(_, opacity)| *opacity > 0.)
                                .map(|(glyph, opacity)| {
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .opacity(opacity)
                                        .child(icon(
                                            glyph,
                                            edge * (0.25 + 0.75 * opacity),
                                            self.ink,
                                        ))
                                }),
                        ),
                    )
                })
                .when_some(self.label.clone(), |el, label| {
                    el.child(crate::typography::label(label))
                })
                .when_some(self.trailing_icon, |el, name| {
                    el.child(icon(name, 12. * scale * self.text_scale, self.ink))
                })
        };
        let visible = content(scale);
        let reserved = self.label.as_ref().map(|_| content(1.).invisible());
        let ripple_edge = f32::from(state.read(cx).bounds.size.width).max(self.edge);
        let circular = self.label.is_none();
        self.base
            .overflow_hidden()
            .rounded(px(self.radius))
            .children(reserved)
            .when(self.disabled, |el| el.opacity(0.5).cursor_default())
            .on_hover(move |hovered, _, cx| {
                hover.update(cx, |state, cx| {
                    state.hovered = *hovered;
                    if !hovered {
                        state.pressed = false;
                    }
                    cx.notify();
                })
            })
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                down.update(cx, |state, cx| {
                    state.pressed = true;
                    if enabled && !cx.reduce_motion() {
                        state.ripple = Some(Instant::now());
                        state.origin = event.position - state.bounds.origin;
                    }
                    cx.notify();
                })
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                up.update(cx, |state, cx| {
                    state.pressed = false;
                    cx.notify();
                })
            })
            .when(enabled, |button| {
                button.child(
                    canvas(
                        move |bounds, _, cx| {
                            bounds_state.update(cx, |state, _| state.bounds = bounds);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(relative((1. - scale) / 2.))
                    .top(relative((1. - scale) / 2.))
                    .w(relative(scale))
                    .h(relative(scale))
                    .rounded(px(self.radius))
                    .bg(tint(self.background, alpha))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(visible),
            )
            .when_some(ripple, |el, (progress, origin)| {
                let radius = ripple_edge * (1. - (1. - progress).powi(3));
                if circular {
                    return el.child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                ripple::paint(
                                    bounds,
                                    origin,
                                    radius,
                                    scale,
                                    tint(self.ink, 0.12 * (1. - progress)),
                                    window,
                                );
                            },
                        )
                        .absolute()
                        .size_full(),
                    );
                }
                el.child(
                    div()
                        .absolute()
                        .left(origin.x - px(radius))
                        .top(origin.y - px(radius))
                        .size(px(radius * 2.))
                        .rounded_full()
                        .bg(tint(self.ink, 0.12 * (1. - progress))),
                )
            })
    }
}

pub const SCROLLBAR_WIDTH: f32 = 6.;

/// Reference scrollbars occupy six logical pixels, with a rounded thumb.
pub fn scrollbar(
    id: impl Into<ElementId>,
    handle: &(impl gpui_kit::base::ScrollbarHandle + Clone),
    ink: u32,
) -> gpui_kit::base::Scrollbar {
    gpui_kit::base::Scrollbar::vertical(handle)
        .id(id)
        .mode(gpui_kit::base::ScrollbarMode::Always)
        .styles(|style| {
            style
                .track(|s| {
                    s.width(px(SCROLLBAR_WIDTH))
                        .bg(tint(ink, 0.))
                        .border_color(tint(ink, 0.))
                })
                .thumb(|s| {
                    s.width(px(SCROLLBAR_WIDTH))
                        .inset(px(0.))
                        .min_length(px(16.))
                        .radius(px(3.))
                        .bg(tint(ink, 0.15))
                })
                .thumb_hover(|s| {
                    s.width(px(SCROLLBAR_WIDTH))
                        .inset(px(0.))
                        .min_length(px(16.))
                        .radius(px(3.))
                        .bg(tint(ink, 0.5))
                })
                .thumb_active(|s| {
                    s.width(px(SCROLLBAR_WIDTH))
                        .inset(px(0.))
                        .min_length(px(16.))
                        .radius(px(3.))
                        .bg(tint(ink, 0.5))
                })
        })
}
