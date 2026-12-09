//! Apply blend/blur settings only to monochrome glyph sprites in a subtree.
use gpui_kit::*;

pub(super) fn apply(child: impl IntoElement, blend_mode: u8, blur_half_pixels: u8) -> GlyphEffects {
    GlyphEffects {
        child: child.into_any_element(),
        blend_mode,
        blur_half_pixels,
    }
}

pub(super) struct GlyphEffects {
    child: AnyElement,
    blend_mode: u8,
    blur_half_pixels: u8,
}

impl IntoElement for GlyphEffects {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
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
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_glyph_effects(self.blend_mode, self.blur_half_pixels, |window| {
            self.child.paint(window, cx);
        });
    }
}
