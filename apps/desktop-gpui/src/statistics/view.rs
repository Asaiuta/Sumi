use super::{RankingKind, StatisticsView};
use crate::theme::tokens;
use gpui_kit::{prelude::FluentBuilder, *};
impl Render for StatisticsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::STATISTICS);
        let width = f32::from(window.viewport_size().width);
        let wide = width >= 1280.;
        let heatmap = self.heatmap(window, cx);
        let hourly = self.hourly(cx);
        div()
            .size_full()
            .relative()
            .child(
                div()
                    .id("statistics-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pr(px(6.))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(1400.))
                            .mx_auto()
                            .px(px(20.))
                            .pt(px(8.))
                            .pb(px(40.))
                            .flex()
                            .flex_col()
                            .gap(px(20.))
                            .when_some(self.error.clone(), |el, error| {
                                el.child(div().text_color(rgb(tokens::ERROR)).child(error))
                            })
                            .child(self.overview(width, window, cx))
                            .child(div().flex().gap(px(20.)).child(heatmap).child(hourly).when(
                                wide,
                                |el| {
                                    el.child(
                                        div().w(px(400.)).flex_shrink_0().child(self.formats(cx)),
                                    )
                                },
                            ))
                            .when(!wide, |el| el.child(self.formats(cx)))
                            .child(
                                div()
                                    .grid()
                                    .items_start()
                                    .grid_cols(if wide {
                                        3
                                    } else if width >= 768. {
                                        2
                                    } else {
                                        1
                                    })
                                    .gap(px(20.))
                                    .children(
                                        RankingKind::ALL
                                            .into_iter()
                                            .map(|kind| self.ranking(kind, window, cx))
                                            .collect::<Vec<_>>(),
                                    ),
                            ),
                    ),
            )
            .child(crate::controls::scrollbar(
                "statistics-scrollbar",
                &self.scroll,
                crate::theme::colors(cx).ink,
            ))
    }
}
