use super::*;
use crate::theme::tokens;
use crate::{
    controls::tint,
    text_input::{FieldSurface, TextInput, field},
};
use gpui_kit::base::{
    actions::Confirm,
    input::{InputEditorStyle, Textarea},
};

fn field_key(field: Field) -> &'static str {
    match field {
        Field::Title => "metadata_editor.title",
        Field::Artist => "metadata_editor.artist",
        Field::Album => "metadata_editor.album",
        Field::AlbumArtist => "metadata_editor.album_artist",
        Field::Genre => "metadata_editor.genre",
        Field::Year => "metadata_editor.year",
        Field::Track => "metadata_editor.track",
        Field::Disc => "metadata_editor.disc",
        Field::Lyrics => "metadata_editor.lyrics",
    }
}
fn field_label(field: Field) -> &'static str {
    crate::i18n::text(field_key(field))
}

impl MetadataEditor {
    fn field(
        &self,
        kind: Field,
        p: &Presentation,
        busy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = crate::theme::colors(cx);
        let index = kind.index();
        let label = field_label(kind);
        let input = field(
            field_key(kind),
            TextInput::new(&self.inputs[index]),
            busy,
            FieldSurface {
                scale: p.scale,
                background: colors.surface,
            },
            window,
            cx,
        );
        let input = if let Some(maximum) = kind.number_limit() {
            let step = |increase: bool, cx: &mut Context<Self>| {
                gpui_kit::base::Button::new((
                    if increase { "tag-plus" } else { "tag-minus" },
                    index,
                ))
                .accessibility_label(if increase {
                    crate::tf!("metadata_editor.increase_field", field = label)
                } else {
                    crate::tf!("metadata_editor.decrease_field", field = label)
                })
                .size(p.unit(24.))
                .rounded(p.unit(4.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(tint(colors.ink, 0.5))
                .cursor_pointer()
                .hover(|s| s.bg(tint(colors.ink, 0.08)))
                .child(if increase { "+" } else { "−" })
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let value = this.inputs[index]
                        .read(cx)
                        .value()
                        .parse::<u32>()
                        .unwrap_or(0);
                    let next = if increase {
                        value.saturating_add(1).min(maximum)
                    } else {
                        value.saturating_sub(1)
                    };
                    this.inputs[index].update(cx, |s, cx| {
                        s.set_value(
                            if next == 0 {
                                String::new()
                            } else {
                                next.to_string()
                            },
                            window,
                            cx,
                        )
                    });
                    this.touched[index] = true;
                    this.diff_open = false;
                    cx.notify();
                }))
            };
            div()
                .relative()
                .child(input.pl(p.unit(24.)).pr(p.unit(24.)).text_center())
                .child(
                    div()
                        .absolute()
                        .left(p.unit(2.))
                        .top(p.unit(5.))
                        .child(step(false, cx)),
                )
                .child(
                    div()
                        .absolute()
                        .right(p.unit(2.))
                        .top(p.unit(5.))
                        .child(step(true, cx)),
                )
                .into_any_element()
        } else {
            input.into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(p.unit(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .text_size(p.unit(12.))
                    .text_color(tint(colors.ink, 0.5))
                    .gap(p.unit(6.))
                    .when(self.bulk, |el| {
                        el.child(
                            crate::controls::checkbox(
                                ("tag-apply", index),
                                label,
                                self.touched[index],
                                false,
                                window,
                                cx,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.toggle_field(kind, cx);
                                },
                            )),
                        )
                    })
                    .child(label),
            )
            .child(input)
    }
}

impl MetadataEditor {
    fn draft_header(
        &self,
        mut body: Stateful<Div>,
        p: &Presentation,
        disabled: bool,
        colors: crate::theme::Colors,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if let Some(draft) = self.drafts.get(self.current) {
            let cover = crate::cover_image::zoomed(
                self.preview.clone(),
                false,
                96. * p.scale,
                8. * p.scale,
                1.,
            );
            let file_name = std::path::Path::new(&draft.path)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            body = body.child(
                div()
                    .flex()
                    .gap(p.unit(16.))
                    .items_center()
                    .child(cover)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(p.unit(6.))
                            .child(div().font_weight(FontWeight::MEDIUM).truncate().child(
                                if self.bulk {
                                    crate::tf!(
                                        "metadata_editor.edit_tracks",
                                        a0 = self.drafts.len()
                                    )
                                } else {
                                    file_name
                                },
                            ))
                            .child(
                                div()
                                    .text_size(p.unit(12.))
                                    .text_color(tint(colors.ink, 0.5))
                                    .truncate()
                                    .child(draft.path.clone()),
                            )
                            .child(
                                div()
                                    .text_size(p.unit(12.))
                                    .text_color(tint(colors.ink, 0.5))
                                    .child(format!(
                                        "{} · {:.1} MiB",
                                        draft.format,
                                        draft.version.size as f64 / 1048576.
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(p.unit(8.))
                                    .child(
                                        ActionButton::labeled(
                                            "tag-cover-replace",
                                            crate::tr!("metadata_editor.replace_cover"),
                                            28.,
                                        )
                                        .scaled(p.scale)
                                        .disabled(disabled)
                                        .on_click(cx.listener(Self::choose_cover_click)),
                                    )
                                    .child(
                                        ActionButton::labeled(
                                            "tag-cover-remove",
                                            crate::tr!("metadata_editor.remove_artwork"),
                                            28.,
                                        )
                                        .scaled(p.scale)
                                        .disabled(disabled)
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.cover = CoverChange::Remove;
                                                this.diff_open = false;
                                                this.set_preview(None, window, cx);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    ),
            );
        }
        body
    }

    fn draft_navigation(
        &self,
        mut body: Stateful<Div>,
        p: &Presentation,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.drafts.len() > 1 {
            let count = self.drafts.len();
            let current = self.current;
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(p.unit(8.))
                    .child(
                        ActionButton::labeled("tag-prev", crate::tr!("assets.previous"), 28.)
                            .scaled(p.scale)
                            .disabled(busy || current == 0)
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.select(current.saturating_sub(1), w, cx)
                            })),
                    )
                    .child(div().flex_1().text_size(p.unit(12.)).child(if self.bulk {
                        crate::tr!("metadata_editor.mixed_values_are_kept_by_default_select_a_field_to_clear_or_re").to_owned()
                    } else {
                        crate::tf!("metadata_editor.edit_this_track_only", a0 = current + 1, count = count)
                    }))
                    .child(
                        ActionButton::labeled("tag-next", crate::tr!("assets.next"), 28.)
                            .scaled(p.scale)
                            .disabled(busy || current + 1 == count)
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.select(current + 1, w, cx)
                            })),
                    ),
            );
        }
        body
    }

    fn editor_fields(
        &mut self,
        mut body: Stateful<Div>,
        p: &Presentation,
        disabled: bool,
        colors: crate::theme::Colors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        body = body.child(self.match_panel(p, disabled, window, cx));
        body = body.child(self.field(Field::Title, p, disabled, window, cx));
        for (a, b) in [
            (Field::Artist, Field::AlbumArtist),
            (Field::Album, Field::Genre),
        ] {
            body = body.child(
                div()
                    .flex()
                    .gap(p.unit(16.))
                    .child(self.field(a, p, disabled, window, cx))
                    .child(self.field(b, p, disabled, window, cx)),
            );
        }
        body = body.child(
            div()
                .flex()
                .gap(p.unit(16.))
                .child(self.field(Field::Year, p, disabled, window, cx))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .gap(p.unit(8.))
                        .child(self.field(Field::Track, p, disabled, window, cx))
                        .child(self.field(Field::Disc, p, disabled, window, cx)),
                ),
        );
        self.lyrics.update(cx, |state, cx| {
            state.set_disabled(disabled, cx);
            state.set_editor_style(InputEditorStyle {
                foreground: rgb(colors.ink).into(),
                background: rgb(colors.surface).into(),
                caret: rgb(colors.accent).into(),
                selection: tint(colors.accent, 0.25),
                ..Default::default()
            });
        });
        body.child(
            div()
                .flex()
                .flex_col()
                .gap(p.unit(6.))
                .child(
                    div()
                        .flex()
                        .gap(p.unit(6.))
                        .when(self.bulk, |el| {
                            el.child(
                                crate::controls::checkbox(
                                    "tag-lyrics-apply",
                                    crate::tr!("metadata_editor.lyrics"),
                                    self.touched[Field::Lyrics.index()],
                                    false,
                                    window,
                                    cx,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.toggle_field(Field::Lyrics, cx);
                                    },
                                )),
                            )
                        })
                        .child(crate::tr!("metadata_editor.lyrics")),
                )
                .child(
                    div()
                        .h(p.unit(132.))
                        .p(p.unit(8.))
                        .rounded(p.unit(6.))
                        .border_1()
                        .border_color(tint(colors.ink, 0.15))
                        .bg(tint(colors.ink, 0.03))
                        .child(Textarea::new(&self.lyrics)),
                ),
        )
    }

    fn editor_actions(
        &self,
        mut body: Stateful<Div>,
        busy: bool,
        disabled: bool,
        p: &Presentation,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        body = body.child(
            div()
                .flex()
                .gap(p.unit(8.))
                .child(
                    ActionButton::labeled(
                        "tag-reset",
                        crate::tr!("metadata_editor.discard_draft_changes"),
                        28.,
                    )
                    .disabled(disabled)
                    .on_click(cx.listener(|this, _, window, cx| this.reset_drafts(window, cx))),
                )
                .when(self.drafts.iter().any(|d| d.index_pending), |el| {
                    el.child(
                        ActionButton::labeled(
                            "tag-repair",
                            crate::tr!("metadata_editor.retry_index_refresh"),
                            28.,
                        )
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.repair_index(window, cx))),
                    )
                }),
        );
        body.child(
            ActionButton::labeled(
                "tag-differences",
                if self.diff_open {
                    crate::tr!("metadata_editor.hide_changes")
                } else {
                    crate::tr!("metadata_editor.preview_changes")
                },
                28.,
            )
            .disabled(busy)
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.flush(cx) {
                    return;
                }
                this.diff_open = !this.diff_open;
                cx.notify();
            })),
        )
    }

    fn difference_preview(&self, mut body: Stateful<Div>, p: &Presentation) -> Stateful<Div> {
        if self.diff_open {
            let mut diffs = div()
                .flex()
                .flex_col()
                .gap(p.unit(8.))
                .text_size(p.unit(12.));
            for draft in self.drafts.iter().filter(|d| !d.patch.is_empty()) {
                let mut lines = div().flex().flex_col().gap(p.unit(4.)).child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(draft.original.title.clone()),
                );
                for (i, value) in draft.patch.fields.iter().enumerate() {
                    if let Some(value) = value {
                        let short =
                            |s: &str| s.chars().take(100).collect::<String>().replace('\n', " ");
                        lines = lines.child(format!(
                            "{}：{} → {}",
                            field_label(Field::ALL[i]),
                            short(draft.original.values()[i]),
                            if value.is_empty() {
                                crate::tr!("metadata_editor.clear").into()
                            } else {
                                short(value)
                            }
                        ));
                    }
                }
                if !matches!(draft.patch.cover, CoverChange::Keep) {
                    lines = lines.child(if matches!(draft.patch.cover, CoverChange::Remove) {
                        crate::tr!("metadata_editor.artwork_remove")
                    } else {
                        crate::tr!("metadata_editor.artwork_replace")
                    });
                }
                diffs = diffs.child(lines);
            }
            body = body.child(diffs);
        }
        if let Some(error) = &self.error {
            body = body.child(div().text_color(rgb(tokens::ERROR)).child(error.clone()));
        }
        body
    }
}

impl Render for MetadataEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("metadata-editor", self.open, window, cx);
        if !p.visible {
            self.set_preview(None, window, cx);
            self.drafts.clear();
            return div().into_any_element();
        }
        let colors = crate::theme::colors(cx);
        let busy = self.task.is_some();
        let disabled = busy || self.drafts.get(self.current).is_none_or(|d| d.saved);
        let body = div()
            .id("tag-editor-body")
            .min_h_0()
            .overflow_y_scroll()
            .px(p.unit(20.))
            .flex()
            .flex_col()
            .gap(p.unit(16.));
        let body = self.draft_header(body, &p, disabled, colors, cx);
        let body = self.draft_navigation(body, &p, busy, cx);
        let body = self.editor_fields(body, &p, disabled, colors, window, cx);
        let body = self.editor_actions(body, busy, disabled, &p, cx);
        let body = self.difference_preview(body, &p);
        let active = self.open;
        let saving = self.saving;
        let view = cx.entity().downgrade();
        let title = if self.bulk {
            crate::tr!("metadata_editor.batch_edit_metadata")
        } else {
            crate::tr!("batch_toolbar.edit_metadata")
        };
        div()
            .absolute()
            .child(
                p.dialog(cx)
                    .layer(4, true)
                    .focus_handle(self.focus.clone())
                    .on_ok(move |_, _, _| active && !busy)
                    .on_cancel(move |_, _, _| active && !saving)
                    .request_close(move |confirmed, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if confirmed {
                                this.save(window, cx)
                            } else {
                                this.close(window, cx)
                            }
                        });
                    })
                    .popup(
                        p.frame(title, 560., saving, window, cx).child(body).child(
                            p.footer().child(p.cancel(saving)).child(
                                ActionButton::labeled(
                                    "tag-save",
                                    if busy {
                                        crate::tr!("metadata_editor.working")
                                    } else if self.drafts.len() > 1 && !self.diff_open {
                                        crate::tr!("metadata_editor.preview_batch_changes")
                                    } else if self.drafts.len() > 1 {
                                        crate::tr!("metadata_editor.confirm_batch_save")
                                    } else {
                                        crate::tr!("media_sources.save")
                                    },
                                    36.,
                                )
                                .solid(colors.accent, colors.on_accent)
                                .scaled(p.scale)
                                .disabled(busy || self.drafts.is_empty())
                                .on_click(|_, window, cx| {
                                    window
                                        .dispatch_action(Box::new(Confirm { secondary: false }), cx)
                                }),
                            ),
                        ),
                    ),
            )
            .into_any_element()
    }
}

impl MetadataEditor {
    fn choose_cover_click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_cover(window, cx);
    }
}
