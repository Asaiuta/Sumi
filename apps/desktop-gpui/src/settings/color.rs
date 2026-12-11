//! Shared HSV/alpha editor. Text commits on blur or Enter; pointer edits publish live.
use super::*;
use crate::preferences::Color;
use crate::theme::tokens;
use gpui_kit::base::{Button, Popup, motion};

#[derive(Clone, Copy)]
enum Axis {
    Plane,
    Hue,
    Alpha,
}

#[derive(Clone, Copy)]
pub(super) enum Target {
    Theme,
    DesktopPlayed,
    DesktopUnplayed,
    DesktopStroke,
    DesktopMask,
    DynamicIslandPlayed,
    DynamicIslandUnplayed,
    DynamicIslandBackground,
}
impl Target {
    fn alpha(self) -> bool {
        matches!(
            self,
            Self::DesktopStroke
                | Self::DesktopMask
                | Self::DynamicIslandUnplayed
                | Self::DynamicIslandBackground
        )
    }
    fn read(self, p: &Preferences) -> Color {
        match self {
            Self::Theme => Color::new(p.custom_color, 1.),
            Self::DesktopPlayed => Color::new(p.desktop_lyric.played, 1.),
            Self::DesktopUnplayed => Color::new(p.desktop_lyric.unplayed, 1.),
            Self::DesktopStroke => p.desktop_lyric.stroke,
            Self::DesktopMask => p.desktop_lyric.mask,
            Self::DynamicIslandPlayed => p.dynamic_island.played,
            Self::DynamicIslandUnplayed => p.dynamic_island.unplayed,
            Self::DynamicIslandBackground => p.dynamic_island.background,
        }
    }
    fn write(self, p: &mut Preferences, value: Color) {
        match self {
            Self::Theme => p.custom_color = value.rgb,
            Self::DesktopPlayed => p.desktop_lyric.played = value.rgb,
            Self::DesktopUnplayed => p.desktop_lyric.unplayed = value.rgb,
            Self::DesktopStroke => p.desktop_lyric.stroke = value,
            Self::DesktopMask => p.desktop_lyric.mask = value,
            Self::DynamicIslandPlayed => p.dynamic_island.played = value,
            Self::DynamicIslandUnplayed => p.dynamic_island.unplayed = value,
            Self::DynamicIslandBackground => p.dynamic_island.background = value,
        }
    }
}

pub(super) struct ColorField {
    target: Target,
    input: Entity<InputState>,
    color: Color,
    hsv: [f32; 3],
    scale: f32,
    open: bool,
    hovered: bool,
    drag: Option<Axis>,
    bounds: [Bounds<Pixels>; 3],
    trigger_bounds: crate::popup::TriggerBounds,
    focus: FocusHandle,
    trigger_focus: FocusHandle,
    _input: Subscription,
    _blur: Subscription,
    _activation: Subscription,
}
impl ColorField {
    pub fn new(target: Target, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let color = target.read(cx.global::<Preferences>());
        let input = cx.new(|cx| InputState::new(window, cx).default_value(color.css()));
        let subscription = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                if let Some(mut color) = Color::parse(input.read(cx).value().as_str()) {
                    if !this.target.alpha() {
                        color.alpha = 1.;
                    }
                    if color != this.color {
                        this.color = color;
                        this.sync_hsv();
                        preferences::change(cx, |p| this.target.write(p, color));
                    }
                }
                this.sync_input(window, cx);
                cx.notify();
            }
        });
        let focus = cx.focus_handle();
        let blur = cx.on_blur(&focus, window, |this, _, cx| this.finish_drag(cx));
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                let dragging = this.drag.is_some();
                this.dismiss(cx);
                if dragging {
                    cx.stop_active_drag(window);
                    window.release_pointer();
                }
            }
        });
        Self {
            target,
            input,
            color,
            hsv: to_hsv(color.rgb),
            scale: 1.,
            open: false,
            hovered: false,
            drag: None,
            bounds: Default::default(),
            trigger_bounds: Default::default(),
            focus,
            trigger_focus: cx.focus_handle(),
            _input: subscription,
            _blur: blur,
            _activation: activation,
        }
    }
    pub fn configure(&mut self, scale: f32, window: &mut Window, cx: &mut Context<Self>) {
        let mut changed = self.scale != scale;
        self.scale = scale;
        let color = self.target.read(cx.global::<Preferences>());
        if color != self.color {
            changed = true;
            self.color = color;
            self.sync_hsv();
            self.sync_input(window, cx);
        }
        if changed {
            cx.notify();
        }
    }
    fn sync_hsv(&mut self) {
        let hsv = to_hsv(self.color.rgb);
        if hsv[1] > 0. {
            self.hsv[0] = hsv[0];
        }
        self.hsv[1] = hsv[1];
        self.hsv[2] = hsv[2];
    }
    fn sync_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_value(self.color.css(), window, cx)
        });
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_drag(cx);
        self.open = false;
        self.trigger_focus.focus(window, cx);
        cx.notify();
    }
    pub(super) fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.finish_drag(cx);
        if self.open {
            self.open = false;
            cx.notify();
        }
    }
    pub(super) fn finish_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            preferences::change(cx, |_| {});
        }
    }
    fn pick(
        &mut self,
        axis: Axis,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bounds = self.bounds[axis as usize];
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return;
        }
        let x = ((position.x - bounds.left()) / bounds.size.width).clamp(0., 1.);
        match axis {
            Axis::Plane => {
                self.hsv[1] = (x * 100.).round() / 100.;
                self.hsv[2] =
                    ((1. - (position.y - bounds.top()) / bounds.size.height).clamp(0., 1.) * 100.)
                        .round()
                        / 100.;
            }
            Axis::Hue => self.hsv[0] = (x * 360.).round() / 360.,
            Axis::Alpha => self.color.alpha = (x * 100.).round() / 100.,
        }
        self.color.rgb = from_hsv(self.hsv);
        self.sync_input(window, cx);
        preferences::preview(cx, |p| self.target.write(p, self.color));
        cx.notify();
    }
    fn region(&self, axis: Axis, cx: &mut Context<Self>) -> Stateful<Div> {
        let measure = cx.entity().downgrade();
        div()
            .id(("color-axis", axis as usize))
            .relative()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let _ = measure.update(cx, |this, _| this.bounds[axis as usize] = bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.drag = Some(axis);
                    this.pick(axis, event.position, window, cx);
                    cx.stop_propagation();
                }),
            )
    }
}
impl ColorField {
    fn palette_panel(
        &mut self,
        scale: f32,
        colors: crate::theme::Colors,
        progress: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let u = |value| px(value * scale);
        let hue = from_hsv([self.hsv[0], 1., 1.]);
        let thumb = |diameter: f32| {
            div()
                .absolute()
                .size(u(diameter))
                .rounded_full()
                .border(u(2.))
                .border_color(rgb(tokens::WHITE))
                .shadow_sm()
        };
        let plane = self
            .region(Axis::Plane, cx)
            .size(u(176.))
            .rounded(u(8.))
            .overflow_hidden()
            .cursor_crosshair()
            .bg(linear_gradient(
                90.,
                linear_color_stop(rgb(tokens::WHITE), 0.),
                linear_color_stop(rgb(hue), 1.),
            ))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(u(8.))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(tint(tokens::BLACK, 0.), 0.),
                        linear_color_stop(rgb(tokens::BLACK), 1.),
                    )),
            )
            .child(
                thumb(14.)
                    .left(u((176. * self.hsv[1]).clamp(7., 169.) - 7.))
                    .top(u((176. * (1. - self.hsv[2])).clamp(7., 169.) - 7.)),
            );
        let stops = [
            0xff0000, 0xffff00, 0x00ff00, 0x00ffff, 0x0000ff, 0xff00ff, 0xff0000,
        ];
        let hue_bar = self
            .region(Axis::Hue, cx)
            .w_full()
            .h(u(12.))
            .cursor_pointer()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_full()
                    .overflow_hidden()
                    .flex()
                    .children(stops.windows(2).enumerate().map(|(i, c)| {
                        div()
                            .h_full()
                            .flex_1()
                            .when(i == 0, |el| el.rounded_l(u(6.)))
                            .when(i == 5, |el| el.rounded_r(u(6.)))
                            .bg(linear_gradient(
                                90.,
                                linear_color_stop(rgb(c[0]), 0.),
                                linear_color_stop(rgb(c[1]), 1.),
                            ))
                    })),
            )
            .child(
                thumb(16.)
                    .top(u(-2.))
                    .left(u((176. * self.hsv[0]).clamp(8., 168.) - 8.))
                    .bg(rgb(hue)),
            );
        let alpha_bar = self
            .region(Axis::Alpha, cx)
            .w_full()
            .h(u(12.))
            .cursor_pointer()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_full()
                    .overflow_hidden()
                    .child(checkerboard(scale).absolute().size_full())
                    .child(div().absolute().inset_0().bg(linear_gradient(
                        90.,
                        linear_color_stop(tint(self.color.rgb, 0.), 0.),
                        linear_color_stop(rgb(self.color.rgb), 1.),
                    ))),
            )
            .child(
                thumb(16.)
                    .top(u(-2.))
                    .left(u((176. * self.color.alpha).clamp(8., 168.) - 8.))
                    .bg(tint(self.color.rgb, self.color.alpha)),
            );
        let events = cx.entity().downgrade();
        div()
            .id("theme-color-panel")
            .role(Role::Dialog)
            .track_focus(&self.focus)
            .key_context("ColorPicker")
            .w(u(200.))
            .p(u(12.))
            .rounded(u(12.))
            .bg(rgb(colors.bright))
            .shadow_lg()
            .occlude()
            .opacity(progress)
            .relative()
            .top(u(-4. * (1. - progress)))
            .flex()
            .flex_col()
            .gap(u(10.))
            .child(plane)
            .child(hue_bar)
            .when(self.target.alpha(), |el| el.child(alpha_bar))
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let moved = events.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble {
                                let _ = moved.update(cx, |this, cx| {
                                    match (this.drag, event.dragging()) {
                                        (Some(axis), true) => {
                                            this.pick(axis, event.position, window, cx)
                                        }
                                        (Some(_), false) => this.finish_drag(cx),
                                        (None, _) => {}
                                    }
                                });
                            }
                        });
                        let released = events.clone();
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                                let _ = released.update(cx, |this, cx| {
                                    if let Some(axis) = this.drag {
                                        this.pick(axis, event.position, window, cx);
                                    }
                                    this.finish_drag(cx);
                                });
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                if this.open && !this.trigger_bounds.contains(event.position) {
                    this.close(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                this.close(window, cx);
                cx.stop_propagation();
            }))
    }
}

impl Render for ColorField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = self.scale;
        let u = |v| px(v * scale);
        let colors = crate::theme::colors(cx);
        let border = motion::transition(
            "color-field-border",
            if self.hovered || self.open {
                rgb(colors.accent).into()
            } else {
                tint(colors.ink, 0.2)
            },
            crate::controls::standard(200),
            window,
            cx,
        );
        let presence = Presence::new("theme-color-popup", self.open)
            .transition(crate::controls::reveal(self.open))
            .sample(window, cx);
        let trigger = Button::new("theme-color-trigger")
            .track_focus(&self.trigger_focus)
            .accessibility_label(crate::tr!("settings.choose_a_color"))
            .size(u(34.))
            .p(u(4.))
            .rounded(u(8.))
            .border(u(1.))
            .border_color(border)
            .shadow_sm()
            .relative()
            .cursor_pointer()
            .child(
                div()
                    .size(u(24.))
                    .rounded(u(4.))
                    .overflow_hidden()
                    .relative()
                    .child(checkerboard(scale).absolute().size_full())
                    .child(
                        div()
                            .absolute()
                            .size_full()
                            .bg(tint(self.color.rgb, self.color.alpha)),
                    ),
            )
            .child(self.trigger_bounds.measure())
            .on_hover(cx.listener(|this, value, _, cx| {
                this.hovered = *value;
                cx.notify();
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                if this.open {
                    this.close(window, cx);
                } else {
                    this.open = true;
                    this.focus.focus(window, cx);
                    cx.notify();
                }
            }));
        let mut popup = Popup::new("theme-color-popup-anchor", trigger)
            .anchor(Anchor::TopRight)
            .offset(u(8.));
        if presence.should_render() {
            popup = popup.content(self.palette_panel(scale, colors, presence.progress, cx));
        }
        div().flex().items_center().gap(u(8.)).child(popup).child(
            div()
                .w(u(160.))
                .on_action(|_: &gpui_kit::base::actions::Confirm, _, cx| cx.stop_propagation())
                .child(crate::text_input::field(
                    "theme-color-hex",
                    crate::text_input::TextInput::new(&self.input),
                    false,
                    crate::text_input::FieldSurface {
                        scale: self.scale,
                        background: colors.panel,
                    },
                    window,
                    cx,
                )),
        )
    }
}

fn checkerboard(scale: f32) -> impl IntoElement + Styled {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            window.paint_quad(fill(bounds, rgb(tokens::WHITE)));
            let step = px(4. * scale);
            let rows = (bounds.size.height / step).ceil() as usize;
            let columns = (bounds.size.width / step).ceil() as usize;
            for y in 0..rows {
                for x in 0..columns {
                    if (x + y) % 2 == 0 {
                        window.paint_quad(fill(
                            Bounds::new(
                                bounds.origin + point(step * x as f32, step * y as f32),
                                size(step, step),
                            ),
                            rgb(tokens::CHECKERBOARD),
                        ));
                    }
                }
            }
        },
    )
}

fn to_hsv(color: u32) -> [f32; 3] {
    let r = (color >> 16 & 255) as f32 / 255.;
    let g = (color >> 8 & 255) as f32 / 255.;
    let b = (color & 255) as f32 / 255.;
    let max = r.max(g).max(b);
    let delta = max - r.min(g).min(b);
    let hue = if delta == 0. {
        0.
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.)
    } else if max == g {
        (b - r) / delta + 2.
    } else {
        (r - g) / delta + 4.
    } / 6.;
    [hue, if max == 0. { 0. } else { delta / max }, max]
}
fn from_hsv([h, s, v]: [f32; 3]) -> u32 {
    let c = v * s;
    let h = h.rem_euclid(1.) * 6.;
    let x = c * (1. - (h % 2. - 1.).abs());
    let (r, g, b) = match h as u8 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let channel = |n: f32| ((n + v - c) * 255.).round().clamp(0., 255.) as u32;
    (channel(r) << 16) | (channel(g) << 8) | channel(b)
}

#[cfg(test)]
mod tests {
    use super::{from_hsv, to_hsv};
    #[test]
    fn hsv_editing_retains_rgb_round_trip() {
        for color in [
            0, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0x5b8def, 0xfe7971,
        ] {
            assert_eq!(from_hsv(to_hsv(color)), color);
        }
    }
}
