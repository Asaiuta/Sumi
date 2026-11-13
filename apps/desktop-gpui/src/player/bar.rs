use super::full::SeekRail;
use super::*;

impl PlayerView {
    fn bar_track_info(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let edge = if compact { 40. } else { 56. };
        div()
            .h(px(edge))
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(if compact { 8. } else { 12. }))
            .child(
                div()
                    .id("open-player")
                    .size(px(edge))
                    .flex_shrink_0()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .cursor_pointer()
                    .child(self.artwork(edge, 8.))
                    .hover(|el| el.opacity(0.8))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.mode(true, cx);
                        window.focus(&this.focus, cx);
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(if compact { 2. } else { 4. }))
                    .child(
                        self.heading.clone().cached(
                            StyleRefinement::default().w_full().h(px(if compact {
                                17.5
                            } else {
                                24.
                            })),
                        ),
                    )
                    .child(self.subtitle.clone()),
            )
    }

    pub(super) fn bar(&self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let bar = div()
            .font(app_font(cx))
            .relative()
            .w_full()
            .h(px(80.))
            .flex_shrink_0()
            .bg(rgb(crate::theme::colors(cx).panel))
            .border_t_1()
            .border_color(tint(crate::theme::colors(cx).accent, 0.1));
        if compact_layout(width) {
            // 32px outer padding, 176px transport, 172px tools, two 16px gaps.
            let progress_width = (width - 412.).max(1.);
            bar.child(
                div()
                    .h_full()
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(self.transport(TransportLayout::Compact, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .pt(px(8.))
                            .pb(px(4.))
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(self.bar_track_info(true, cx).flex_1())
                                    .child(self.time_bar.clone()),
                            )
                            .child(self.seek_bar(
                                &self.bar_slider,
                                SeekRail {
                                    width: progress_width,
                                    height: 10.,
                                    rail: 3.,
                                    thumb: 10.,
                                    ink: crate::theme::colors(cx).accent,
                                },
                                window,
                                cx,
                            )),
                    )
                    .child(self.utility(false, cx).flex_shrink_0()),
            )
        } else {
            bar.child(
                self.bar_track_info(false, cx)
                    .absolute()
                    .left(px(12.))
                    .top(px(12.))
                    .w(px((width - 364.) / 2.)),
            )
            .child(
                div()
                    .absolute()
                    .left(px((width - 244.) / 2.))
                    .top(px(17.))
                    .child(self.transport(TransportLayout::Bar, cx)),
            )
            .child(
                div()
                    .absolute()
                    .right(px(12.))
                    .top(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.time_bar.clone())
                    .child(self.utility(false, cx)),
            )
            .child(
                self.seek_bar(
                    &self.bar_slider,
                    SeekRail {
                        width,
                        height: 16.,
                        rail: 3.,
                        thumb: 12.,
                        ink: crate::theme::colors(cx).accent,
                    },
                    window,
                    cx,
                )
                .absolute()
                .top(px(-8.))
                .left_0(),
            )
        }
    }
}
