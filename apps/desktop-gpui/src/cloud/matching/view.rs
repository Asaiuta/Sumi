use super::*;
use crate::theme::tokens;
use crate::{
    controls::ActionButton,
    modal::Presentation,
    text_input::{self, TextInput},
    typography::label,
};
use gpui_kit::base::Button;

impl CloudView {
    pub(in crate::cloud) fn match_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(focus) = self.matching.exit.take_focus(window, cx) {
            window.focus(&focus, cx);
        }
        let p = Presentation::sample("cloud-match", self.matching.open, window, cx);
        if !p.visible {
            self.matching.dialog = None;
            return div().into_any_element();
        }
        let Some(dialog) = &self.matching.dialog else {
            return div().into_any_element();
        };
        let colors = crate::theme::colors(cx);
        let busy = self.mutation.is_some();
        let open = self.matching.open;
        let unavailable = !open || busy || dialog.unknown;
        let selected = dialog
            .selected
            .and_then(|index| dialog.candidates.get(index));
        let input = text_input::field(
            "cloud-match-input",
            TextInput::new(&dialog.input),
            unavailable,
            text_input::FieldSurface {
                scale: p.scale,
                background: colors.surface,
            },
            window,
            cx,
        );
        let mut body = div()
            .px(p.unit(20.))
            .flex()
            .flex_col()
            .min_h_0()
            .gap(p.unit(12.))
            .child(div().text_color(rgb(colors.muted)).child(label(crate::tf!(
                "cloud.cloud_track",
                a0 = dialog.source.title,
                a1 = dialog.source.artist_names()
            ))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(p.unit(8.))
                    .child(div().flex_1().min_w_0().child(input))
                    .child(
                        ActionButton::labeled(
                            "cloud-match-search",
                            crate::tr!("assets.search"),
                            36.,
                        )
                        .scaled(p.scale)
                        .disabled(
                            unavailable
                                || dialog.searching
                                || dialog.input.read(cx).value().trim().is_empty(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.search_match(cx))),
                    ),
            );
        let count = dialog.candidates.len();
        if count > 0 {
            let scale = p.scale;
            body = body.child(
                uniform_list(
                    "cloud-match-candidates",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                        range
                            .map(|index| this.match_candidate(index, scale, window, cx))
                            .collect()
                    }),
                )
                .track_scroll(&dialog.scroll)
                .h(p.unit((count as f32 * 64.).min(256.)))
                .min_h_0(),
            );
        } else {
            body = body.child(
                div()
                    .py(p.unit(16.))
                    .text_color(rgb(colors.muted))
                    .child(label(if dialog.searching {
                        crate::tr!("cloud.searching")
                    } else if dialog.searched && dialog.error.is_none() {
                        crate::tr!("cloud.no_matching_tracks_try_another_keyword_or_track_id")
                    } else {
                        crate::tr!(
                            "cloud.find_and_select_a_track_then_confirm_to_change_the_cloud_match"
                        )
                    })),
            );
        }
        if let Some(target) = selected {
            body = body.child(div().text_color(rgb(colors.accent)).child(label(format!(
                "{} → {} · {}",
                dialog.source.title,
                target.title,
                target.artist_names()
            ))));
        }
        if let Some(error) = &dialog.error {
            body = body.child(
                div()
                    .text_color(rgb(tokens::ERROR))
                    .child(label(error.clone())),
            );
        }
        let content = p
            .frame(crate::tr!("cloud.match_track"), 560., busy, window, cx)
            .child(body)
            .child(
                p.footer().child(p.cancel(busy)).child(
                    ActionButton::labeled(
                        "cloud-match-confirm",
                        if busy {
                            crate::tr!("cloud.matching")
                        } else {
                            crate::tr!("cloud.confirm_match")
                        },
                        36.,
                    )
                    .solid(colors.accent, colors.on_accent)
                    .scaled(p.scale)
                    .disabled(unavailable || selected.is_none() || dialog.searching)
                    .on_click(cx.listener(|this, _, _, cx| this.submit_match(cx))),
                ),
            );
        let view = cx.entity().downgrade();
        p.dialog(cx)
            .focus_handle(dialog.focus.clone())
            .layer(3, true)
            .on_ok(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    let input_focused = this
                        .matching
                        .dialog
                        .as_ref()
                        .is_some_and(|d| d.input.focus_handle(cx).contains_focused(window, cx));
                    if input_focused {
                        this.search_match(cx);
                    } else {
                        this.submit_match(cx);
                    }
                });
                false
            })
            .on_cancel(move |_, _, _| open && !busy)
            .request_close({
                let view = cx.entity().downgrade();
                move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.close_match(window, cx));
                }
            })
            .popup(content)
            .into_any_element()
    }

    fn match_candidate(
        &self,
        index: usize,
        scale: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(dialog) = &self.matching.dialog else {
            return div().into_any_element();
        };
        let entry = &dialog.candidates[index];
        let colors = crate::theme::colors(cx);
        let unit = |value| px(value * scale);
        let artwork = entry
            .artwork_url
            .as_ref()
            .and_then(|url| self.client.covers.get(url, 48., window))
            .map(|image| {
                img(image)
                    .size(unit(48.))
                    .rounded(unit(6.))
                    .into_any_element()
            })
            .unwrap_or_else(|| crate::theme::cover(48. * scale, 6. * scale).into_any_element());
        Button::new(("cloud-match-candidate", crate::ncm::track_key(entry.id)))
            .disabled(!self.matching.open || self.mutation.is_some() || dialog.unknown)
            .w_full()
            .h(unit(64.))
            .p(unit(8.))
            .rounded(unit(8.))
            .flex()
            .items_center()
            .gap(unit(12.))
            .bg(crate::controls::tint(
                colors.accent,
                if dialog.selected == Some(index) {
                    0.12
                } else {
                    0.
                },
            ))
            .hover(|style| style.bg(crate::controls::tint(colors.ink, 0.05)))
            .child(artwork)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().child(label(entry.title.clone())))
                    .child(
                        div()
                            .text_size(unit(12.))
                            .text_color(rgb(colors.muted))
                            .truncate()
                            .child(label(crate::online_track::subtitle(entry))),
                    ),
            )
            .child(
                div()
                    .text_size(unit(12.))
                    .text_color(rgb(colors.muted))
                    .child(crate::formatting::timestamp(
                        entry.duration_secs.unwrap_or_default(),
                    )),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(dialog) = &mut this.matching.dialog {
                    dialog.selected = Some(index);
                    dialog.error = None;
                    window.focus(&dialog.focus, cx);
                    cx.notify();
                }
            }))
            .into_any_element()
    }
}
