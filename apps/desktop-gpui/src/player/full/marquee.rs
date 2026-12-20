//! Full-player titles share the measured SMarquee loop across layouts.
use super::*;

const DELAY: Duration = Duration::from_secs(2);
const GAP: f32 = 50.;
const SPEED: f32 = 30.;
const EDGE: f32 = 8.;

struct Scroll {
    title: SharedString,
    width: Pixels,
    start: Instant,
    _wake: Task<()>,
}

fn distance(width: f32, elapsed: f32) -> f32 {
    // The reference duration excludes the gap, but the translation includes it.
    (elapsed * SPEED / width).fract() * (width + GAP)
}

#[derive(IntoElement)]
pub(super) struct Title {
    pub text: String,
    pub size: f32,
    pub height: f32,
    pub weight: FontWeight,
    pub color: Hsla,
    pub centered: bool,
}

impl RenderOnce for Title {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let title: SharedString = self.text.replace(['\r', '\n'], " ").into();
        let height = px(self.height);
        let viewport = div()
            .id("full-track-title")
            .role(Role::Label)
            .aria_label(title.clone())
            .w_full()
            .min_w_0()
            .h(height)
            .overflow_hidden();
        if cx.reduce_motion() {
            return viewport
                .text_size(px(self.size))
                .line_height(height)
                .font_weight(self.weight)
                .text_color(self.color)
                .truncate()
                .child(crate::typography::label(title));
        }
        let mut font = app_font(cx);
        font.weight = self.weight;
        let runs = crate::typography::runs(&title, font, self.color);
        let line = window
            .text_system()
            .shape_line(title.clone(), px(self.size), &runs, None);
        let width = line.width();
        let state = window.use_keyed_state("full-title-scroll", cx, |_, _| None::<Scroll>);
        viewport.child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    let available = bounds.size.width;
                    if width <= available || available <= px(0.) {
                        state.update(cx, |s, _| {
                            s.take();
                        });
                        let x = if self.centered {
                            (available - width) / 2.
                        } else {
                            px(0.)
                        };
                        let _ = line.paint(
                            bounds.origin + point(x, px(0.)),
                            height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                        return;
                    }
                    let now = Instant::now();
                    let start = state.update(cx, |state, cx| {
                        if state
                            .as_ref()
                            .is_some_and(|s| s.title != title || s.width != width)
                        {
                            state.take();
                        }
                        state
                            .get_or_insert_with(|| Scroll {
                                title,
                                width,
                                start: now + DELAY,
                                _wake: cx.spawn(async move |this, cx| {
                                    cx.background_executor().timer(DELAY).await;
                                    let _ = this.update(cx, |_, cx| cx.notify());
                                }),
                            })
                            .start
                    });
                    let scrolling = now >= start;
                    let offset = if scrolling {
                        window.request_animation_frame();
                        px(distance(width.into(), (now - start).as_secs_f32()))
                    } else {
                        px(0.)
                    };
                    let edge = (EDGE / f32::from(available)).min(0.5);
                    let stops = [
                        (0., if scrolling { 0. } else { 1. }),
                        (edge, 1.),
                        (1. - edge, 1.),
                        (1., 0.),
                    ];
                    window.with_linear_alpha_mask(bounds, Axis::Horizontal, &stops, |window| {
                        let origin = bounds.origin - point(offset, px(0.));
                        let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
                        let cycle = width + px(GAP);
                        if offset + available > cycle {
                            let _ = line.paint(
                                origin + point(cycle, px(0.)),
                                height,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                        }
                    });
                },
            )
            .size_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_cycle_covers_text_plus_gap_in_text_only_duration() {
        assert_eq!(super::distance(300., 0.), 0.);
        assert_eq!(super::distance(300., 5.), 175.);
        assert_eq!(super::distance(300., 10.), 0.);
    }
}
