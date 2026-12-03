use super::*;
use crate::theme::tokens;
use crate::{
    assets::{Icon, icon},
    controls::{ActionButton, standard, tint},
    modal::Presentation,
    typography::label,
};
use gpui_kit::{
    base::{Button, Dialog, actions::Confirm, motion},
    prelude::FluentBuilder,
};

impl PlaylistPicker {
    fn errors(&self, p: &Presentation) -> Div {
        div().when_some(self.error.clone(), |el, error| {
            el.px(p.unit(20.))
                .py(p.unit(8.))
                .text_color(rgb(tokens::ERROR))
                .child(error)
        })
    }
    fn choice_fill(id: ElementId, window: &mut Window, cx: &mut App) -> (Hsla, Entity<bool>) {
        let hover = window.use_keyed_state((id.clone(), "hover"), cx, |_, _| false);
        let fill = motion::transition(
            (id, "fill"),
            if *hover.read(cx) { 0.05 } else { 0. },
            standard(150),
            window,
            cx,
        );
        (tint(crate::theme::colors(cx).ink, fill), hover)
    }
    fn list_content(
        &mut self,
        p: &Presentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = crate::theme::colors(cx);
        let busy = self.task.is_some();
        let unit = |v| p.unit(v);
        let scale = p.scale;
        let count = self.lists.len() + 1;
        let content = uniform_list(
            "playlist-choices",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                range
                    .map(|index| this.choice(index, scale, window, cx))
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .h(unit((count as f32 * 64.).min(384.)));
        p.frame(crate::tr!("assets.add_to_playlist"), 420., busy, window, cx)
            .child(div().px(unit(20.)).min_h_0().child(content))
            .child(self.errors(p))
            .when(busy && self.lists.is_empty(), |el| {
                el.child(
                    div()
                        .px(unit(20.))
                        .py(unit(8.))
                        .text_color(rgb(colors.muted))
                        .child(crate::tr!("cloud.loading")),
                )
            })
            .child(p.footer().child(p.cancel(busy)))
    }
    fn choice(
        &self,
        index: usize,
        scale: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = crate::theme::colors(cx);
        let busy = self.task.is_some();
        let unit = |v| px(v * scale);
        if index == 0 {
            let (fill, hover) = Self::choice_fill("picker-new".into(), window, cx);
            return Button::new("picker-new")
                .disabled(busy)
                .p(unit(8.))
                .rounded(unit(8.))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_start()
                .gap(unit(12.))
                .bg(fill)
                .on_hover(move |v, _, cx| {
                    hover.update(cx, |s, cx| {
                        *s = *v;
                        cx.notify();
                    })
                })
                .child(
                    div()
                        .size(unit(48.))
                        .flex_shrink_0()
                        .rounded(unit(6.))
                        .bg(tint(colors.accent, 0.1))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(Icon::Plus, 20. * scale, colors.accent)),
                )
                .child(label(crate::tr!("playlist_picker.new_playlist")))
                .on_click(cx.listener(|this, _, window, cx| this.begin_create(window, cx)))
                .h(unit(64.))
                .w_full()
                .into_any_element();
        }
        let playlist = &self.lists[index - 1];
        let id = playlist.playlist_id.clone();
        let element_id = ElementId::from(SharedString::from(format!("playlist-choice-{id}")));
        let (fill, hover) = Self::choice_fill(element_id.clone(), window, cx);
        let artwork = playlist
            .cover_media_id
            .as_deref()
            .or(playlist.cover_url.as_deref())
            .and_then(|id| self.client.covers.get(id, 48. * scale, window));

        Button::new(element_id)
            .disabled(busy)
            .p(unit(8.))
            .rounded(unit(8.))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_start()
            .gap(unit(12.))
            .bg(fill)
            .on_hover(move |v, _, cx| {
                hover.update(cx, |s, cx| {
                    *s = *v;
                    cx.notify();
                })
            })
            .child(crate::cover_image::zoomed(
                artwork,
                false,
                48. * scale,
                6. * scale,
                1.,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(unit(2.))
                    .child(div().truncate().child(label(playlist.name.clone())))
                    .child(
                        div()
                            .text_size(unit(12.))
                            .line_height(unit(16.))
                            .text_color(tint(colors.muted, 0.6))
                            .child(crate::tf!("cloud.tracks", a0 = playlist.track_count)),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.add(id.clone(), cx)))
            .h(unit(64.))
            .w_full()
            .into_any_element()
    }
    fn create_content(&self, p: &Presentation, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let online = self.create_online;
        let busy = self.task.is_some();
        let unit = |v| p.unit(v);
        let tab = motion::transition(
            "playlist-type-tab",
            if online { 1. } else { 0. },
            standard(320),
            window,
            cx,
        );
        let height = motion::transition(
            "playlist-type-height",
            if online { 110. } else { 72. },
            standard(240),
            window,
            cx,
        );
        // Match the reference's border-box tab track, including the 4px gap.
        let inner_width =
            (f32::from(window.viewport_size().width) - 32.).min(480.) * p.scale - 42. * p.scale;
        let tab_width = (inner_width - 10. * p.scale) / 2.;
        let tabs = div()
            .h(unit(36.))
            .p(unit(2.))
            .rounded(unit(8.))
            .border(unit(1.))
            .border_color(tint(colors.ink, 0.15))
            .bg(tint(colors.ink, 0.03))
            .relative()
            .flex()
            .gap(unit(4.))
            .child(
                div()
                    .absolute()
                    .left(unit(2.) + px((tab_width + 4. * p.scale) * tab))
                    .top(unit(2.))
                    .w(px(tab_width))
                    .h(unit(30.))
                    .rounded(unit(6.))
                    .bg(tint(colors.accent, 0.12)),
            )
            .children(
                [
                    (crate::tr!("playlist_picker.local_playlists"), false),
                    (crate::tr!("playlist_picker.online_playlists"), true),
                ]
                .map(|(title, value)| {
                    Button::new(("playlist-kind-tab", usize::from(value)))
                        .role(Role::Tab)
                        .disabled(busy)
                        .flex_1()
                        .h_full()
                        .rounded(unit(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(online == value, |el| el.font_weight(FontWeight::MEDIUM))
                        .child(label(title))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.open && this.create {
                                this.create_online = value;
                                this.error = None;
                                window.focus(&this.name.focus_handle(cx), cx);
                                cx.notify();
                            }
                        }))
                }),
            );
        let input = crate::text_input::field(
            "create-playlist-name",
            crate::text_input::TextInput::new(&self.name),
            busy,
            crate::text_input::FieldSurface {
                scale: p.scale,
                background: colors.surface,
            },
            window,
            cx,
        );
        let private = crate::controls::toggle_scaled(
            "playlist-private",
            crate::tr!("playlist_picker.make_private"),
            self.private,
            p.scale,
            window,
            cx,
        )
        .disabled(busy)
        .on_change({
            let view = cx.entity().downgrade();
            move |checked, _, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.private = checked;
                    cx.notify();
                });
            }
        });
        p.frame(
            crate::tr!("playlist_picker.new_playlist"),
            480.,
            busy,
            window,
            cx,
        )
        .child(
            div().px(unit(20.)).child(tabs).child(
                div()
                    .h(unit(height))
                    .overflow_hidden()
                    .child(
                        div()
                            .pt(unit(16.))
                            .flex()
                            .flex_col()
                            .gap(unit(4.))
                            .child(
                                div()
                                    .text_size(unit(12.))
                                    .line_height(unit(16.))
                                    .text_color(rgb(colors.muted))
                                    .child(label(crate::tr!("playlist_picker.playlist_name"))),
                            )
                            .child(input),
                    )
                    .child(
                        div()
                            .pt(unit(16.))
                            .flex()
                            .items_center()
                            .gap(unit(8.))
                            .child(label(crate::tr!("playlist_picker.make_private")))
                            .child(private),
                    ),
            ),
        )
        .child(self.errors(p))
        .child(
            p.footer().child(p.cancel(busy)).child(
                ActionButton::labeled("picker-create-confirm", crate::tr!("close.confirm"), 36.)
                    .solid(colors.accent, colors.on_accent)
                    .scaled(p.scale)
                    .disabled(busy || self.name.read(cx).value().trim().is_empty())
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(Confirm { secondary: false }), cx)
                    }),
            ),
        )
    }
}
impl Render for PlaylistPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.restore_focus
            .restore_pending_if(self.owns_focus(window, cx), window, cx);
        if let Some(focus) = self.pending_focus.take()
            && self.owns_focus(window, cx)
        {
            window.focus(&focus, cx);
        }
        let p = Presentation::sample("playlist-picker", self.open, window, cx);
        let creation =
            Presentation::sample("playlist-create", self.open && self.create, window, cx);
        if !p.visible {
            return div().absolute();
        }
        let view = cx.entity().downgrade();
        let open = self.open;
        let busy = self.task.is_some();
        let dialog = Dialog::new(cx)
            .focus_handle(self.focus.clone())
            .layer(1, !creation.visible)
            .on_ok(|_, _, _| false)
            .on_cancel(move |_, _, _| open && !busy)
            .request_close(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| this.close(window, cx));
            })
            .backdrop(p.backdrop())
            .popup(
                self.list_content(&p, window, cx)
                    .when(creation.visible, |el| el.opacity(0.)),
            );
        div()
            .absolute()
            .when(!self.standalone, |el| el.child(dialog))
            .when(creation.visible, |el| {
                let view = cx.entity().downgrade();
                let active = self.open && self.create;
                el.child(
                    Dialog::new(cx)
                        .focus_handle(self.create_focus.clone())
                        .layer(2, true)
                        .on_ok(move |_, _, _| active && !busy)
                        .on_cancel(move |_, _, _| active && !busy)
                        .request_close(move |confirmed, window, cx| {
                            let _ = view.update(cx, |this, cx| {
                                if confirmed {
                                    this.submit(cx);
                                } else if this.standalone {
                                    this.close(window, cx);
                                } else {
                                    this.create = false;
                                    this.error = None;
                                    window.focus(&this.focus, cx);
                                    cx.notify();
                                }
                            });
                        })
                        .backdrop(creation.backdrop())
                        .popup(self.create_content(&creation, window, cx)),
                )
            })
    }
}
