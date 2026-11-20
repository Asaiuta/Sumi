use super::*;
use crate::controls::{RgbTransition, standard};
use gpui_kit::base::motion;

impl SettingsView {
    pub(super) fn navigation(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let colors = crate::theme::colors(cx);
        let mut nav = div()
            .id("settings-nav")
            .absolute()
            .inset_0()
            .pr(self.unit(26.))
            .overflow_y_scroll()
            .track_scroll(&self.sidebar_scroll)
            .flex()
            .flex_col()
            .gap(self.unit(4.));
        for (i, (key, label)) in CATEGORIES.into_iter().enumerate() {
            let selected = i == self.category;
            let enabled = matches!(i, 0..=5 | 8 | 10 | 13) || (cfg!(windows) && matches!(i, 6 | 7));
            let hover = window.use_keyed_state(("settings-category-hover", i), cx, |_, _| false);
            let hovered = enabled && *hover.read(cx);
            let fill = motion::transition(
                (ElementId::from(("settings-category", i)), "fill"),
                RgbTransition(
                    if selected {
                        tint(colors.accent, 0.1)
                    } else {
                        tint(colors.ink, if hovered { 0.05 } else { 0. })
                    }
                    .into(),
                ),
                standard(250),
                window,
                cx,
            )
            .0;
            let ink = motion::transition(
                (ElementId::from(("settings-category", i)), "ink"),
                RgbTransition(
                    if selected {
                        tint(colors.accent, 1.)
                    } else {
                        tint(colors.ink, 0.8)
                    }
                    .into(),
                ),
                standard(250),
                window,
                cx,
            )
            .0;
            nav = nav.child(
                gpui_kit::base::Button::new(("settings-category", i))
                    .disabled(!enabled)
                    .h(self.unit(42.))
                    .flex_shrink_0()
                    .px(self.unit(12.))
                    .rounded(self.unit(8.))
                    .flex()
                    .items_center()
                    .justify_start()
                    .relative()
                    .gap(self.unit(12.))
                    .on_hover(move |value, _, cx| {
                        hover.update(cx, |hover, cx| {
                            *hover = *value;
                            cx.notify();
                        })
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.category = i;
                        this.locate = None;
                        this.entered = Instant::now();
                        this.content_scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    }))
                    .bg(fill)
                    .text_color(ink)
                    .child(
                        svg()
                            .path(SharedString::from(format!("icons/next/settings-{key}.svg")))
                            .size(self.unit(20.))
                            .text_color(ink),
                    )
                    .child(div().flex_1().child(crate::typography::label(label)))
                    .when(selected, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left_0()
                                .top(self.unit(8.))
                                .bottom(self.unit(8.))
                                .w(self.unit(3.))
                                .rounded_full()
                                .bg(rgb(colors.accent)),
                        )
                    }),
            );
        }
        nav
    }
}
