//! Shared track-selection actions; each collection owns the operation itself.
use crate::{
    controls::{ActionButton, tint},
    typography::label,
};
use gpui_kit::{prelude::FluentBuilder, *};

#[derive(Clone, Copy)]
pub enum Action {
    SelectAll,
    Invert,
    Enqueue,
    AddToPlaylist,
    Delete,
    Exit,
}

pub struct BatchToolbar {
    pub count: usize,
    pub all: bool,
    pub busy: bool,
    pub delete: Option<(&'static str, &'static str)>,
}
impl BatchToolbar {
    pub fn render<T: 'static>(
        self,
        window: &mut Window,
        cx: &mut Context<T>,
        handle: fn(&mut T, Action, &mut Window, &mut Context<T>),
    ) -> Div {
        let colors = crate::theme::colors(cx);
        let view = cx.entity().downgrade();
        let disabled = self.count == 0 || self.busy;
        let separator = || {
            div()
                .w(px(1.))
                .h(px(16.))
                .flex_shrink_0()
                .bg(tint(colors.ink, 0.1))
        };
        let select_all = crate::controls::checkbox(
            "batch-select-all",
            "全选歌曲",
            self.all,
            self.count > 0 && !self.all,
            window,
            cx,
        )
        .on_change(move |_, _, window, cx| {
            let _ = view.update(cx, |this, cx| handle(this, Action::SelectAll, window, cx));
            cx.stop_propagation();
        });
        let button = |id, text, glyph, action| {
            ActionButton::labeled(id, text, glyph, 32.)
                .glyph(16.)
                .fill(0.)
                .hover_fill(0.08)
                .on_click(cx.listener(move |this, _, window, cx| handle(this, action, window, cx)))
        };
        div()
            .h(px(40.))
            .flex_shrink_0()
            .mx(px(12.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(14.))
            .child(
                div()
                    .w(px(32.))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .child(select_all),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(rgb(colors.muted))
                    .child(label(format!("已选 {} 首", self.count))),
            )
            .child(separator())
            .child(button("batch-invert", "反选", "反选", Action::Invert).disabled(disabled))
            .child(
                button(
                    "batch-enqueue",
                    "添加到播放列表",
                    "添加到播放列表",
                    Action::Enqueue,
                )
                .disabled(disabled),
            )
            .child(
                button(
                    "batch-playlist",
                    "添加到歌单",
                    "添加到歌单",
                    Action::AddToPlaylist,
                )
                .disabled(disabled),
            )
            .when_some(self.delete, |el, (text, glyph)| {
                el.child(
                    button("batch-delete", text, glyph, Action::Delete)
                        .tonal(0xef4444)
                        .fill(0.)
                        .hover_fill(0.1)
                        .disabled(disabled),
                )
            })
            .child(separator())
            .child(button("batch-exit", "退出", "关闭", Action::Exit))
    }
}
