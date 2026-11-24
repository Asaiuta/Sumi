//! Gap geometry shared by queue and playlist virtual lists.
use gpui_kit::*;

/// GPUI exposes a positive scroll extent and a negative content offset.
pub fn scroll_offset(offset: Pixels, delta: Pixels, extent: Pixels) -> Pixels {
    (offset - delta).clamp(-extent.max(px(0.)), px(0.))
}

pub fn gap(
    position: Point<Pixels>,
    bounds: Bounds<Pixels>,
    offset: Pixels,
    leading: f32,
    height: f32,
    count: usize,
) -> usize {
    let y = position.y - bounds.top() - offset - px(leading);
    ((f32::from(y).max(0.) / height + 0.5).floor() as usize).min(count)
}
pub struct Preview(pub String, pub FontWeight);
impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(240.))
            .px(px(16.))
            .py(px(8.))
            .flex()
            .items_center()
            .rounded_full()
            .shadow_lg()
            .bg(rgb(crate::theme::colors(cx).bright))
            .text_color(rgb(crate::theme::colors(cx).ink))
            .text_size(px(14.))
            .font_weight(self.1)
            .truncate()
            .child(self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::scroll_offset;
    use gpui_kit::px;

    #[test]
    fn edge_drag_scrolls_both_directions_and_stops_at_extent() {
        assert_eq!(scroll_offset(px(0.), px(16.), px(400.)), px(-16.));
        assert_eq!(scroll_offset(px(-16.), px(-12.), px(400.)), px(-4.));
        assert_eq!(scroll_offset(px(-390.), px(64.), px(400.)), px(-400.));
        assert_eq!(scroll_offset(px(-4.), px(-64.), px(400.)), px(0.));
        assert_eq!(scroll_offset(px(0.), px(64.), px(0.)), px(0.));
    }
}
