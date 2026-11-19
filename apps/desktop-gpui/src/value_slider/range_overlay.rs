//! Passive normalized range paint; the native slider retains all input handling.
use super::SliderStyle;
use gpui_kit::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RangeOverlay {
    start: Option<f32>,
    end: Option<f32>,
    active: bool,
}
impl RangeOverlay {
    pub fn from_seconds(
        start: Option<f64>,
        end: Option<f64>,
        duration: f64,
        active: bool,
    ) -> Option<Self> {
        if !duration.is_finite() || duration <= 0. {
            return None;
        }
        let ratio = |point: Option<f64>| {
            point
                .filter(|point| point.is_finite())
                .map(|point| (point / duration).clamp(0., 1.) as f32)
        };
        let start = ratio(start);
        let end = ratio(end);
        (start.is_some() || end.is_some()).then_some(Self { start, end, active })
    }
    pub fn render(self, style: SliderStyle) -> Div {
        let mut overlay = div().absolute().size_full();
        if self.active
            && let (Some(start), Some(end)) = (self.start, self.end)
            && end > start
        {
            overlay = overlay.child(
                div()
                    .absolute()
                    .left(relative(start))
                    .w(relative(end - start))
                    .top(px(-2.))
                    .h(px(style.rail + 4.))
                    .rounded(px(2.))
                    .bg(crate::controls::tint(style.ink, 0.25)),
            );
        }
        for point in [self.start, self.end].into_iter().flatten() {
            overlay = overlay.child(
                div()
                    .absolute()
                    .left(relative(point))
                    .ml(px(-1.))
                    .top(px(-3.))
                    .w(px(2.))
                    .h(px(style.rail + 6.))
                    .rounded(px(1.))
                    .bg(rgb(style.ink)),
            );
        }
        overlay
    }
}

#[cfg(test)]
mod tests {
    use super::RangeOverlay;
    #[test]
    fn points_normalize_independently_and_invalid_duration_hides_overlay() {
        let range = RangeOverlay::from_seconds(Some(-1.), Some(120.), 100., true).unwrap();
        assert_eq!(range.start, Some(0.));
        assert_eq!(range.end, Some(1.));
        let a_only = RangeOverlay::from_seconds(Some(25.), Some(f64::NAN), 100., false).unwrap();
        assert_eq!(a_only.start, Some(0.25));
        assert_eq!(a_only.end, None);
        for duration in [0., -1., f64::NAN, f64::INFINITY] {
            assert!(RangeOverlay::from_seconds(Some(1.), Some(2.), duration, true).is_none());
        }
        assert!(RangeOverlay::from_seconds(None, None, 100., false).is_none());
    }
}
