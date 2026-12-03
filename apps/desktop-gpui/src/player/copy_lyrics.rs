//! A frozen lyric snapshot and virtual selection list, independent of playback ticks.
use crate::theme::tokens;
use crate::{
    controls::{ActionButton, checkbox, tint},
    lyric_content::LyricLine,
    modal::{FocusRestore, Presentation},
    service_adapter::state::Playback,
    typography::label,
};
use gpui_kit::{
    base::{Dialog, VirtualListScrollHandle, v_virtual_list},
    prelude::FluentBuilder,
    *,
};
use std::{rc::Rc, sync::Arc};

mod selection;
use selection::{CopyFilter, Selection};

#[derive(Clone, Copy, Debug, PartialEq)]
struct TextMeasureProfile {
    width: Pixels,
    scale: f32,
}

fn text_measure_profile(width: Pixels, scale: f32, constrained: bool) -> TextMeasureProfile {
    if constrained {
        TextMeasureProfile {
            width: width - px(42. * scale),
            scale,
        }
    } else {
        TextMeasureProfile {
            width: px(456.),
            scale: 1.,
        }
    }
}

pub(super) struct CopyLyrics {
    open: bool,
    focus: FocusHandle,
    restore: FocusRestore,
    selection: Selection,
    scroll: VirtualListScrollHandle,
    sizes: Rc<Vec<Size<Pixels>>>,
    measured_heights: Rc<Vec<f32>>,
    layout: Option<(Pixels, f32, bool, bool)>,
    scale: f32,
}
impl CopyLyrics {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            open: false,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            selection: Selection::default(),
            scroll: VirtualListScrollHandle::new(),
            sizes: Rc::new(Vec::new()),
            measured_heights: Rc::new(Vec::new()),
            layout: None,
            scale: 1.,
        }
    }
    pub fn open(
        &mut self,
        playback: &Playback,
        lines: Arc<Vec<LyricLine>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selection.reset(playback, lines);
        self.layout = None;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.restore.capture(window, cx);
        self.focus.focus(window, cx);
        self.open = true;
        cx.notify();
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.restore.restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }
    fn copy(&self, cx: &mut App) {
        self.copy_text(self.selection.text(), cx);
    }
    fn copy_original(&self, cx: &mut App) {
        self.copy_text(self.selection.source_text(), cx);
    }
    fn copy_text(&self, text: String, cx: &mut App) {
        if self.selection.count() > 0 && !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            crate::feedback::show(crate::tm!("player.copied_to_clipboard"), false, cx);
        }
    }
    fn measure(&mut self, width: Pixels, scale: f32, constrained: bool, window: &Window, cx: &App) {
        let profile = text_measure_profile(width, scale, constrained);
        let key = (
            profile.width,
            profile.scale,
            self.selection.filters.translation,
            self.selection.filters.romanization,
        );
        if self.layout != Some(key) {
            let measure = |text: &str, font_size: f32, line_height: f32| {
                text.split('\n')
                    .map(|text| {
                        let runs = crate::typography::runs(
                            text,
                            crate::theme::app_font(cx),
                            rgb(tokens::WHITE).into(),
                        );
                        window
                            .text_system()
                            .shape_text(
                                text.to_owned().into(),
                                px(font_size * profile.scale),
                                &runs,
                                Some(profile.width),
                                None,
                            )
                            .map(|lines| {
                                lines
                                    .iter()
                                    .map(|line| line.wrap_boundaries.len() + 1)
                                    .sum::<usize>()
                            })
                            .unwrap_or(1) as f32
                            * line_height
                            * profile.scale
                    })
                    .sum::<f32>()
            };
            self.measured_heights = Rc::new(
                self.selection
                    .lines
                    .iter()
                    .map(|line| {
                        let mut height = measure(&line.text, 14., 20.).max(18. * profile.scale);
                        for (_, text) in crate::lyric_content::secondary_lines(
                            line,
                            self.selection.filters.translation,
                            self.selection.filters.romanization,
                        ) {
                            height += 2. * profile.scale + measure(text, 12., 16.);
                        }
                        height + 12. * profile.scale
                    })
                    .collect(),
            );
            self.layout = Some(key);
        }
        self.sizes = Rc::new(
            self.measured_heights
                .iter()
                .map(|height| size(width, px(height * (scale / profile.scale))))
                .collect(),
        );
    }
    fn row(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let line = &self.selection.lines[index];
        let u = |v| px(v * self.scale);
        let colors = crate::theme::colors(cx);
        let mut text = div().flex_1().min_w_0().flex().flex_col().gap(u(2.)).child(
            div()
                .text_size(u(14.))
                .line_height(u(20.))
                .child(label(line.text.clone())),
        );
        for (kind, value) in crate::lyric_content::secondary_lines(
            line,
            self.selection.filters.translation,
            self.selection.filters.romanization,
        ) {
            let italic = kind == crate::lyric_content::SecondaryKind::Romanization;
            text = text.child(
                div()
                    .text_size(u(12.))
                    .line_height(u(16.))
                    .text_color(tint(colors.ink, if italic { 0.45 } else { 0.6 }))
                    .when(italic, |el| el.italic())
                    .child(label(value.to_owned())),
            );
        }
        let picked = self.selection.picked[index];
        let view = cx.entity().downgrade();
        div()
            .id(("copy-lyric-row", index))
            .w_full()
            .h(self.sizes[index].height)
            .px(u(8.))
            .py(u(6.))
            .rounded(u(6.))
            .flex()
            .items_center()
            .gap(u(8.))
            .cursor_pointer()
            .hover(move |s| s.bg(tint(colors.ink, 0.05)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selection.toggle(index);
                cx.notify();
            }))
            .child(
                checkbox(
                    ("copy-lyric-check", index),
                    line.text.clone(),
                    picked,
                    false,
                    window,
                    cx,
                )
                .size(u(18.))
                .on_change(move |_, _, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.selection.toggle(index);
                        cx.notify();
                    });
                    cx.stop_propagation();
                }),
            )
            .child(text)
            .into_any_element()
    }
}
impl Render for CopyLyrics {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("copy-lyrics", self.open, window, cx);
        if !p.visible {
            return div().absolute();
        }
        self.scale = p.scale;
        let dialog_width = p.unit(540.);
        let available_width = window.viewport_size().width - px(32.);
        let constrained = dialog_width > available_width;
        let width = dialog_width.min(available_width) - p.unit(42.);
        self.measure(width, p.scale, constrained, window, cx);
        let total: Pixels = self.sizes.iter().map(|s| s.height).sum();
        let height = total
            .min(window.viewport_size().height * 0.46)
            .min((window.viewport_size().height * 0.85 - p.unit(218.)).max(p.unit(32.)));
        let list = v_virtual_list(
            cx.entity(),
            "copy-lyric-list",
            self.sizes.clone(),
            |this, range, window, cx| range.map(|i| this.row(i, window, cx)).collect(),
        )
        .track_scroll(&self.scroll)
        .w_full()
        .h(height);
        let colors = crate::theme::colors(cx);
        let count = self.selection.count();
        let mut filters = div().flex().items_center().gap(p.unit(12.));
        for (index, filter) in CopyFilter::ALL.into_iter().enumerate() {
            let name = filter.label();
            let selected = self.selection.filters.enabled(filter);
            let view = cx.entity().downgrade();
            filters = filters.child(
                div()
                    .id(("copy-filter-label", index))
                    .flex()
                    .items_center()
                    .gap(p.unit(8.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selection.filters.toggle(filter);
                        cx.notify();
                    }))
                    .child(
                        checkbox(("copy-filter", index), name, selected, false, window, cx)
                            .size(p.unit(16.))
                            .on_change(move |_, _, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.selection.filters.toggle(filter);
                                    cx.notify();
                                });
                                cx.stop_propagation();
                            }),
                    )
                    .child(label(name)),
            );
        }
        let suffix = self.selection.suffix();
        let body = div()
            .px(p.unit(20.))
            .flex()
            .flex_col()
            .gap(p.unit(12.))
            .min_h_0()
            .child(list)
            .child(
                div()
                    .border_t_1()
                    .border_color(tint(colors.border, 0.3))
                    .pt(p.unit(12.))
                    .flex()
                    .flex_col()
                    .gap(p.unit(8.))
                    .when(!suffix.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(p.unit(12.))
                                .line_height(p.unit(16.))
                                .text_color(tint(colors.ink, 0.5))
                                .text_right()
                                .truncate()
                                .child(label(suffix)),
                        )
                    })
                    .child(
                        div()
                            .text_size(p.unit(12.))
                            .line_height(p.unit(16.))
                            .text_color(tint(colors.ink, 0.5))
                            .child(label(crate::tr!("player.content_to_copy"))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(p.unit(8.))
                            .child(filters)
                            .child(
                                ActionButton::labeled(
                                    "copy-raw-lyrics",
                                    crate::tr!("player.copy_original"),
                                    24.,
                                )
                                .scaled(p.scale)
                                .disabled(count == 0)
                                .on_click(cx.listener(|this, _, _, cx| this.copy_original(cx))),
                            ),
                    ),
            );
        let footer = p
            .footer()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .text_size(p.unit(12.))
                    .line_height(p.unit(16.))
                    .text_color(tint(colors.ink, 0.5))
                    .child(label(crate::tf!("player.selected_lines", count = count))),
            )
            .child(
                ActionButton::labeled(
                    "copy-lyrics-select-all",
                    if count == self.selection.lines.len() {
                        crate::tr!("player.deselect_all")
                    } else {
                        crate::tr!("player.select_all")
                    },
                    36.,
                )
                .scaled(p.scale)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selection.select_all();
                    cx.notify();
                })),
            )
            .child(
                ActionButton::labeled("copy-lyrics-invert", crate::tr!("assets.invert"), 36.)
                    .scaled(p.scale)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selection.invert();
                        cx.notify();
                    })),
            )
            .child(
                ActionButton::labeled("copy-lyrics-confirm", crate::tr!("player.copy"), 36.)
                    .scaled(p.scale)
                    .primary()
                    .disabled(count == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
            );
        let view = cx.entity().downgrade();
        let open = self.open;
        div().absolute().child(
            Dialog::new(cx)
                .focus_handle(self.focus.clone())
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, _| open)
                .request_close(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.close(window, cx));
                })
                .backdrop(p.backdrop())
                .popup(
                    p.frame(crate::tr!("assets.copy_lyrics"), 540., false, window, cx)
                        .child(body)
                        .child(footer),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::text_measure_profile;
    use gpui_kit::px;

    #[test]
    fn unconstrained_animation_reuses_logical_text_layout() {
        let entering = text_measure_profile(px(498. * 0.96), 0.96, false);
        let settled = text_measure_profile(px(498.), 1., false);

        assert_eq!(entering, settled);
        assert_eq!(entering.width, px(456.));
    }

    #[test]
    fn constrained_layout_keeps_its_actual_width_and_scale() {
        let row_width = px(278.4);
        let profile = text_measure_profile(row_width, 0.96, true);

        assert_eq!(profile.width, row_width - px(42. * 0.96));
        assert_eq!(profile.scale, 0.96);
    }
}
