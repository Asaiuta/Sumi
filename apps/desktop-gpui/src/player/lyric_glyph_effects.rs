//! Apply blend/blur settings only to monochrome glyph sprites in a subtree.
use gpui_kit::*;

pub(super) fn apply(child: impl IntoElement, blend_mode: u8, blur_half_pixels: u8) -> GlyphEffects {
    GlyphEffects {
        child: child.into_any_element(),
        effects: Some((blend_mode, blur_half_pixels)),
    }
}

pub(super) struct GlyphEffects {
    child: AnyElement,
    effects: Option<(u8, u8)>,
}

pub(super) fn panel(child: impl IntoElement) -> GlyphEffects {
    GlyphEffects {
        child: child.into_any_element(),
        effects: None,
    }
}

impl Element for GlyphEffects {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let paint = |window: &mut Window| self.child.paint(window, cx);
        if let Some((blend, blur)) = self.effects {
            window.with_glyph_effects(blend, blur, paint);
        } else {
            window.with_linear_alpha_mask(
                bounds,
                Axis::Vertical,
                &[
                    (0., 0.),
                    (0.05, 0.6),
                    (0.10, 1.),
                    (0.75, 1.),
                    (0.85, 0.6),
                    (1., 0.),
                ],
                paint,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::panel;
    use gpui_kit::{Context, IntoElement, Render, Styled, TestAppContext, Window, div, px};

    #[gpui_kit::test]
    fn panel_samples_device_pixel_centers_and_preserves_the_flat_middle(cx: &mut TestAppContext) {
        struct Panel;
        impl Render for Panel {
            fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                panel(
                    div()
                        .w(px(80. / window.scale_factor()))
                        .h(px(200. / window.scale_factor()))
                        .bg(crate::controls::tint(crate::theme::tokens::BLACK, 0.5)),
                )
            }
        }
        let (_view, cx) = cx.add_window_view(|_, _| Panel);
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            let quads = window.painted_quads();
            let sample = |y: f32| {
                let mut matches = quads.iter().filter(|q| {
                    let mask = q.content_mask.bounds;
                    q.bounds.size.width.0 == 80. && mask.top().0 <= y && y < mask.bottom().0
                });
                let alpha = matches
                    .next()
                    .expect("panel pixel")
                    .background
                    .as_solid()
                    .unwrap()
                    .a;
                assert!(matches.next().is_none(), "adjacent strips must not overlap");
                alpha
            };
            for (y, expected) in [
                (0.5, 0.015),
                (10.5, 0.31),
                (80.5, 0.5),
                (150.5, 0.495),
                (199.5, 0.005),
            ] {
                assert!((sample(y) - expected).abs() < 0.0001, "at {y}");
            }
            assert!(
                quads
                    .iter()
                    .any(|q| q.content_mask.bounds.size.height.0 == 130.)
            );
        });
    }
}
