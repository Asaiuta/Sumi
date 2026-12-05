//! The collection hero shares geometry and continuous collapse across sources.
use crate::controls::standard;
use gpui_kit::{base::motion, prelude::FluentBuilder, *};
use std::sync::Arc;

pub struct DetailHeader {
    pub title: String,
    pub artist: bool,
    pub image: Option<Arc<RenderImage>>,
    pub collapsed: bool,
    pub description: Option<AnyElement>,
    pub metadata: AnyElement,
    pub badges: Option<AnyElement>,
    pub actions: AnyElement,
}
impl DetailHeader {
    pub fn render(self, window: &mut Window, cx: &mut App) -> Div {
        self.render_with_anchor(None, window, cx)
    }

    pub fn render_shared(
        self,
        anchor: crate::shared_cover::Anchor,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        self.render_with_anchor(Some(anchor), window, cx)
    }

    fn render_with_anchor(
        self,
        anchor: Option<crate::shared_cover::Anchor>,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let t = motion::transition(
            "detail-header-collapse",
            if self.collapsed { 1. } else { 0. },
            standard(300),
            window,
            cx,
        );
        let edge = 160. - 80. * t;
        let meta_height = if self.description.is_some() { 42. } else { 14. };
        div().flex_shrink_0().px(px(20.)).pb(px(8.)).child(
            div()
                .mt(px(8.))
                .when(self.artist, |el| el.mb(px(16. - 4. * t)))
                .flex()
                .gap(px(20. - 8. * t))
                .child(crate::cover_image::detail(
                    self.image,
                    self.artist,
                    edge,
                    anchor,
                    window,
                    cx,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(edge))
                        .flex()
                        .flex_col()
                        .when(self.artist, |el| el.py(px(4.)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8. - 6. * t))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(12.))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(30. - 10. * t))
                                                .line_height(px(45. - 15. * t))
                                                .font_weight(FontWeight::BOLD)
                                                .truncate()
                                                .child(self.title),
                                        )
                                        .when_some(self.badges, |el, badges| el.child(badges)),
                                )
                                .child(
                                    div()
                                        .h(px(meta_height * (1. - t)))
                                        .overflow_hidden()
                                        .opacity(1. - t)
                                        .flex()
                                        .flex_col()
                                        .gap(px(8.))
                                        .when_some(self.description, |el, description| {
                                            el.child(description)
                                        })
                                        .child(self.metadata),
                                ),
                        )
                        .child(div().flex_1())
                        .child(self.actions),
                ),
        )
    }
}

pub fn metadata(items: impl IntoIterator<Item = (crate::assets::Icon, String)>, cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(12.))
        .text_size(px(14.))
        .line_height(px(14.))
        .text_color(crate::controls::tint(crate::theme::colors(cx).muted, 0.5))
        .children(items.into_iter().map(|(glyph, text)| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(crate::assets::icon(glyph, 14., crate::theme::colors(cx).muted).opacity(0.5))
                .child(text)
        }))
}

pub fn badges(source: crate::assets::Icon, kind: crate::assets::Icon, cx: &App) -> Div {
    let colors = crate::theme::colors(cx);
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .child(crate::assets::icon(source, 16., colors.accent)),
        )
        .child(
            div()
                .h(px(16.))
                .w(px(1.))
                .bg(crate::controls::tint(colors.ink, 0.1)),
        )
        .child(
            div()
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.65)
                .child(crate::assets::icon(kind, 16., colors.accent)),
        )
}
