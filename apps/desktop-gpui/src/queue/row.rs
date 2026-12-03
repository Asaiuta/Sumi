use super::*;

impl QueueView {
    pub(super) fn entry(
        &self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let entry = self.snapshot.catalog.queue.get(index)?;
        let id = entry.entry_id;
        let element_key = crate::local_track::element_key(id);
        let label = super::entry_label(entry);
        let drag = QueueDrag {
            source: cx.entity_id(),
            entry_id: id,
            label: label.clone(),
        };
        let next_client = self.client.clone();
        let menu_client = next_client.clone();
        let active = super::entry_is_current(entry, &self.snapshot.playback);
        let colors = crate::theme::colors(cx);
        let ink = if self.full {
            self.ink
        } else if active {
            colors.accent
        } else {
            colors.ink
        };
        let interaction = window.use_keyed_state(("queue-hover", element_key), cx, |_, _| {
            RowInteraction::default()
        });
        let hovered = interaction.read(cx).hovered;
        let pressed = interaction.read(cx).pressed;
        let down = interaction.clone();
        let up = interaction.clone();
        let outside = interaction.clone();
        let alpha = motion::transition(
            (ElementId::from(("queue-fill", element_key)), "value"),
            if active {
                if self.full { 0.14 } else { 0.15 }
            } else if pressed {
                0.12
            } else if hovered {
                0.08
            } else {
                0.
            },
            standard(150),
            window,
            cx,
        );
        let remove_opacity = motion::transition(
            (
                ElementId::from(("queue-remove-opacity", element_key)),
                "value",
            ),
            if hovered { 1. } else { 0. },
            standard(200),
            window,
            cx,
        );
        let is_dragged = self
            .drag
            .session
            .is_some_and(|session| session.entry_id == id);
        let image = entry
            .external_artwork_url
            .as_ref()
            .or(entry.media_id.as_ref())
            .and_then(|id| {
                self.client
                    .covers
                    .get(id, if self.full { 48. } else { 36. }, window)
            });
        Some(
            div()
                .id(("queue-entry", element_key))
                .font(crate::theme::app_font(cx))
                .h(px(if self.full { 72. } else { 56. }))
                .pl(px(if self.full { 4. } else { 8. }))
                .pr(px(if self.full { 80. } else { 8. }))
                .py(px(if self.full { 4. } else { 2. }))
                .child(
                    div()
                        .id(("queue-card", element_key))
                        .h_full()
                        .rounded(px(if self.full { 12. } else { 6. }))
                        .opacity(if is_dragged { 0.3 } else { 1. })
                        .px(px(if self.full { 10. } else { 8. }))
                        .relative()
                        .flex()
                        .items_center()
                        .gap(px(if self.full { 12. } else { 10. }))
                        .bg(tint(ink, alpha))
                        .cursor_pointer()
                        .on_drag(drag, |payload, _, _, cx| {
                            cx.stop_propagation();
                            cx.new(|_| {
                                crate::list_drag::Preview(payload.label.clone(), FontWeight::MEDIUM)
                            })
                        })
                        .child(
                            div()
                                .size(px(if self.full { 48. } else { 36. }))
                                .flex_shrink_0()
                                .rounded(px(if self.full { 8. } else { 4. }))
                                .overflow_hidden()
                                .when_some(image.clone(), |el, image| {
                                    el.child(img(image).size_full().rounded(px(if self.full {
                                        8.
                                    } else {
                                        4.
                                    })))
                                })
                                .when(image.is_none(), |el| {
                                    el.child(crate::theme::cover(
                                        if self.full { 48. } else { 36. },
                                        if self.full { 8. } else { 4. },
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(if self.full { 16. } else { 12. }))
                                        .line_height(relative(if self.full { 1.375 } else { 1.25 }))
                                        .font_weight(FontWeight::MEDIUM)
                                        .truncate()
                                        .child(crate::typography::label(label)),
                                )
                                .child(
                                    div()
                                        .text_size(px(if self.full { 14. } else { 11. }))
                                        .line_height(relative(if self.full { 1.375 } else { 1.25 }))
                                        .text_color(if active {
                                            tint(ink, 0.7)
                                        } else if self.full {
                                            tint(ink, 0.55)
                                        } else {
                                            rgb(colors.muted).into()
                                        })
                                        .truncate()
                                        .child(crate::typography::label(
                                            entry.artist.clone().unwrap_or_else(|| {
                                                crate::tr!("desktop_lyrics.unknown_artist").into()
                                            }),
                                        )),
                                ),
                        )
                        .child(
                            circle(
                                ("queue-remove", element_key),
                                "assets.remove_from_queue",
                                Icon::Close,
                                24.,
                                ink,
                            )
                            .glyph(14.)
                            .opacity(remove_opacity)
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.client.send(Command::RemoveQueue(id));
                                    cx.stop_propagation();
                                },
                            )),
                        )
                        .when(active && self.full, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .left(px(12.))
                                    .top(px(12.))
                                    .bottom(px(12.))
                                    .w(px(2.))
                                    .rounded(px(1.))
                                    .bg(rgb(ink)),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.client.send(Command::PlayQueue(id));
                            if !this.full {
                                cx.emit(Closed);
                            }
                            cx.stop_propagation();
                        })),
                )
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    down.update(cx, |state, cx| {
                        state.pressed = true;
                        cx.notify();
                    });
                })
                .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                    up.update(cx, |state, cx| {
                        state.pressed = false;
                        cx.notify();
                    });
                })
                .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                    outside.update(cx, |state, cx| {
                        state.pressed = false;
                        cx.notify();
                    });
                })
                .on_hover(move |value, _, cx| {
                    interaction.update(cx, |state, cx| {
                        state.hovered = *value;
                        cx.notify();
                    })
                })
                .context_menu(move |menu, _, _| {
                    let item_client = menu_client.clone();
                    menu.item(
                        MenuItem::new(crate::tr!("daily.play_next"))
                            .disabled(active)
                            .on_click(move |_, _, cx| {
                                item_client.send(Command::MoveQueue {
                                    entry_id: id,
                                    placement:
                                        sumi_application::app_database::QueueMovePlacement::Next,
                                });
                                cx.stop_propagation();
                            }),
                    )
                })
                .into_any_element(),
        )
    }
}
