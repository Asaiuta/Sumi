use super::{PaintTransform, Primitive, Scene};
use crate::{Along, Axis, Bounds, ScaledPixels};
use smallvec::SmallVec;

pub(crate) struct AlphaMask {
    axis: Axis,
    stops: SmallVec<[(f32, f32); 6]>,
}

impl AlphaMask {
    pub(crate) fn new(bounds: Bounds<ScaledPixels>, axis: Axis, stops: &[(f32, f32)]) -> Self {
        let start = bounds.origin.along(axis).0;
        let extent = bounds.size.along(axis).0;
        Self {
            axis,
            stops: stops
                .iter()
                .map(|&(p, a)| (start + p * extent, a.clamp(0., 1.)))
                .collect(),
        }
    }

    pub(crate) fn insert(
        &self,
        scene: &mut Scene,
        mut primitive: Primitive,
        transform: PaintTransform,
    ) {
        transform.transform_primitive(&mut primitive);
        let clipped = primitive.clipped_bounds();
        let axis = self.axis;
        let first = clipped.origin.along(axis).0;
        let last = first + clipped.size.along(axis).0;
        if clipped.is_empty() {
            return;
        }
        for pair in self.stops.windows(2) {
            let [(start, a), (end, b)] = [pair[0], pair[1]];
            if end <= first || start >= last || start >= end {
                continue;
            }
            if a == 1. && b == 1. && start <= first && last <= end {
                scene.try_insert_primitive(primitive);
                return;
            }
            // Share the shaped glyph and atlas tile across disjoint strips.
            // Sample at device pixel centers and keep flat regions in one draw.
            let mut lo = (first.max(start) - 0.5).ceil();
            let limit = (last.min(end) - 0.5).ceil();
            while lo < limit {
                let hi = if a == b { limit } else { lo + 1. };
                let alpha = a + (b - a) * ((lo + 0.5 - start) / (end - start));
                let mut part = primitive.clone();
                let mask = match &mut part {
                    Primitive::MonochromeSprite(s) => {
                        s.color.a *= alpha;
                        &mut s.content_mask
                    }
                    Primitive::SubpixelSprite(s) => {
                        s.color.a *= alpha;
                        &mut s.content_mask
                    }
                    Primitive::PolychromeSprite(s) => {
                        s.opacity *= alpha;
                        &mut s.content_mask
                    }
                    Primitive::Quad(q) => {
                        q.background = q.background.opacity(alpha);
                        q.border_color.a *= alpha;
                        &mut q.content_mask
                    }
                    _ => {
                        scene.try_insert_primitive(primitive);
                        return;
                    }
                };
                let mut strip = mask.bounds;
                strip.origin = strip.origin.apply_along(axis, |_| ScaledPixels(lo));
                strip.size = strip.size.apply_along(axis, |_| ScaledPixels(hi - lo));
                mask.bounds = mask.bounds.intersect(&strip);
                scene.try_insert_primitive(part);
                lo = hi;
            }
        }
    }
}
