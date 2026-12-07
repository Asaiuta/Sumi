//! Shared cover presentation for local and provider collections.
use crate::theme::tokens;
use crate::{
    assets::{Icon, icon},
    controls::{ease_out, standard, tint},
};
use gpui_kit::{base::motion, prelude::FluentBuilder, *};
use std::sync::Arc;

pub struct CoverCard {
    pub id: ElementId,
    pub title: String,
    pub subtitle: String,
    pub image: Option<Arc<RenderImage>>,
    pub artist: bool,
    pub edge: f32,
}
impl CoverCard {
    pub fn render_shared(
        self,
        anchor: crate::shared_cover::Anchor,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        self.render_with_anchor(Some(anchor), window, cx)
    }

    fn render_with_anchor(
        self,
        anchor: Option<crate::shared_cover::Anchor>,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let Self {
            id,
            title,
            subtitle,
            image,
            artist,
            edge,
        } = self;
        let radius = if artist { edge / 2. } else { 12. };
        let shared_hidden = anchor
            .as_ref()
            .is_some_and(crate::shared_cover::Anchor::is_hidden);
        let hover = window.use_keyed_state((id.clone(), "hover"), cx, |_, _| false);
        let amount = motion::transition(
            (id.clone(), "motion"),
            if *hover.read(cx) { 1. } else { 0. },
            standard(300),
            window,
            cx,
        );
        let image_amount = motion::transition(
            (id.clone(), "image-motion"),
            if *hover.read(cx) { 1. } else { 0. },
            ease_out(300),
            window,
            cx,
        );
        let loaded_opacity = crate::cover_image::loaded_opacity(
            (id.clone(), "cover-loaded"),
            image.is_some(),
            window,
            cx,
        );
        div()
            .id(id)
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .rounded(px(12.))
            .cursor_pointer()
            .bg(tint(
                crate::theme::colors(cx).accent,
                if artist { 0. } else { amount * 0.1 },
            ))
            .child(
                div()
                    .size(px(edge))
                    .relative()
                    .rounded(px(radius))
                    .overflow_hidden()
                    .child(crate::cover_image::zoomed_shared(
                        image,
                        artist,
                        edge,
                        radius,
                        1. + 0.08 * image_amount,
                        anchor,
                        loaded_opacity,
                    ))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(radius))
                            .opacity(if shared_hidden { 0. } else { 1. })
                            .bg(tint(tokens::BLACK, image_amount * 0.2)),
                    )
                    .child(
                        div()
                            .absolute()
                            .size(px(36.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(if shared_hidden { 0. } else { amount })
                            .when(artist, |el| {
                                el.left(px((edge - 36.) / 2.)).top(px((edge - 36.) / 2.))
                            })
                            .when(!artist, |el| {
                                el.right(px(8.))
                                    .bottom(px(8. - 6. * (1. - amount)))
                                    .bg(tint(tokens::WHITE, 0.5))
                            })
                            .child(icon(
                                if artist { Icon::User } else { Icon::Play },
                                if artist { 32. } else { 18. },
                                tokens::WHITE,
                            )),
                    ),
            )
            .child(
                div()
                    .px(px(10.))
                    .py(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .when(artist, |el| el.text_center())
                    .child(
                        div()
                            .w_full()
                            .h(px(38.5))
                            .text_size(px(14.))
                            .line_height(px(19.25))
                            .line_clamp(2)
                            .child(crate::typography::label(title)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                            .truncate()
                            .child(subtitle),
                    ),
            )
            .on_hover(move |value, _, cx| {
                hover.update(cx, |hover, cx| {
                    *hover = *value;
                    cx.notify();
                })
            })
    }
}
