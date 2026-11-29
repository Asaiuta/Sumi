use super::*;

impl QueueView {
    fn ink(&self, cx: &App) -> u32 {
        if self.full {
            self.ink
        } else {
            crate::theme::colors(cx).ink
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> Div {
        let full = self.full;
        let ink = self.ink(cx);
        let empty = self.snapshot.catalog.queue.is_empty();
        div()
            .h(px(if full { 70. } else { 59.5 }))
            .flex_shrink_0()
            .pl(px(if full { 14. } else { 12. }))
            .pr(px(if full { 80. } else { 12. }))
            .when(!full, |el| {
                el.pt(px(14.))
                    .pb(px(10.))
                    .border_b_1()
                    .border_color(tint(ink, 0.08))
            })
            .flex()
            .items_start()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(if full { 4. } else { 2. }))
                    .child(
                        div()
                            .text_size(px(if full { 24. } else { 14. }))
                            .line_height(relative(1.25))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(crate::typography::label(crate::tr!("queue.playlist"))),
                    )
                    .child(
                        div()
                            .text_size(px(if full { 14. } else { 12. }))
                            .line_height(relative(1.25))
                            .text_color(if full {
                                tint(ink, 0.55)
                            } else {
                                rgb(crate::theme::colors(cx).muted).into()
                            })
                            .child(crate::tf!(
                                "cloud.tracks",
                                a0 = self.snapshot.catalog.queue.len()
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(if full { 12. } else { 2. }))
                    .child(
                        circle(
                            "queue-locate",
                            "assets.locate_current_track",
                            Icon::Locate,
                            if full { 48. } else { 32. },
                            ink,
                        )
                        .h(px(if full { 40. } else { 32. }))
                        .glyph(if full { 20. } else { 16. })
                        .fill(if full { 0.16 } else { 0. })
                        .hover_fill(if full { 0.22 } else { 0.08 })
                        .disabled(empty)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(index) = this
                                .snapshot
                                .catalog
                                .queue
                                .iter()
                                .position(|e| e.is_current(&this.snapshot.playback))
                            {
                                this.scroll.scroll_to_item(
                                    index + usize::from(full),
                                    ScrollStrategy::Center,
                                );
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        circle(
                            "queue-clear",
                            "assets.clear",
                            Icon::Trash,
                            if full { 48. } else { 32. },
                            ink,
                        )
                        .h(px(if full { 40. } else { 32. }))
                        .glyph(if full { 20. } else { 16. })
                        .fill(if full { 0.16 } else { 0. })
                        .hover_fill(if full { 0.22 } else { 0.08 })
                        .disabled(empty)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.confirm_clear = true;
                            window.focus(&this.confirm_focus, cx);
                            cx.notify();
                        })),
                    )
                    .child(
                        circle(
                            "queue-close",
                            "assets.close_play_queue",
                            Icon::Close,
                            if full { 48. } else { 32. },
                            ink,
                        )
                        .h(px(if full { 40. } else { 32. }))
                        .glyph(if full { 20. } else { 16. })
                        .fill(if full { 0.16 } else { 0. })
                        .hover_fill(if full { 0.22 } else { 0.08 })
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed))),
                    ),
            )
    }

    fn list(&mut self, dragging: bool, cx: &mut Context<Self>) -> Div {
        let full = self.full;
        let ink = self.ink(cx);
        let empty = self.snapshot.catalog.queue.is_empty();
        let drop_gap = self
            .drag
            .session
            .filter(|_| dragging)
            .map(|session| session.gap);
        let row_height = if full { 72. } else { 56. };
        let leading_spacer = if full { 32. } else { 0. };
        let drop_top = drop_gap
            .map(|gap| px(leading_spacer + gap as f32 * row_height) + self.scroll.offset().y);
        let drop_left = if full { 14. } else { 12. };
        let drop_right = if full { 86. } else { 12. };
        let drop_color = crate::theme::colors(cx).accent;
        if self.list_shape != (self.snapshot.catalog.queue.len(), full) || self.row_sizes.is_empty()
        {
            let mut sizes = vec![
                size(px(0.), px(if full { 72. } else { 56. }));
                self.snapshot.catalog.queue.len()
            ];
            if full {
                sizes.insert(0, size(px(0.), px(32.)));
                sizes.push(size(px(0.), px(32.)));
            }
            self.row_sizes = Rc::new(sizes);
            self.list_shape = (self.snapshot.catalog.queue.len(), full);
        }
        div()
            .flex_1()
            .min_h_0()
            .relative()
            .py(px(if full { 0. } else { 4. }))
            .when(empty, |el| {
                el.flex()
                    .items_center()
                    .justify_center()
                    .text_color(tint(ink, 0.35))
                    .flex_col()
                    .gap(px(if full { 8. } else { 6. }))
                    .child(
                        crate::assets::icon(Icon::ListMusic, if full { 40. } else { 32. }, ink)
                            .opacity(0.14),
                    )
                    .child(crate::typography::label(crate::tr!(
                        "queue.playlist_is_empty"
                    )))
            })
            .when(!empty, |el| {
                el.child(
                    div()
                        .id("queue-drop-surface")
                        .relative()
                        .w_full()
                        .h_full()
                        .on_drag_move(cx.listener(
                            |this, event: &DragMoveEvent<QueueDrag>, _, cx| {
                                this.drag_move(event, cx);
                                cx.stop_propagation();
                            },
                        ))
                        .on_drop(cx.listener(|this, drag: &QueueDrag, _, cx| {
                            this.drop_entry(drag, cx);
                            cx.stop_propagation();
                        }))
                        .capture_any_mouse_up(cx.listener(|this, _, _, _| {
                            this.drag.auto.stop();
                        }))
                        .child(
                            v_virtual_list(
                                cx.entity(),
                                "queue-list",
                                self.row_sizes.clone(),
                                move |this, range, window, cx| {
                                    range
                                        .map(|row| {
                                            if full
                                                && (row == 0
                                                    || row == this.snapshot.catalog.queue.len() + 1)
                                            {
                                                div().h(px(32.)).into_any_element()
                                            } else {
                                                this.entry(row - usize::from(full), window, cx)
                                                    .unwrap_or_else(|| div().into_any_element())
                                            }
                                        })
                                        .collect::<Vec<_>>()
                                },
                            )
                            .track_scroll(&self.scroll)
                            .with_sizing_behavior(ListSizingBehavior::Auto)
                            .h_full()
                            .pr(px(6.)),
                        )
                        .when_some(drop_top, |el, top| {
                            el.child(
                                div()
                                    .absolute()
                                    .left(px(drop_left))
                                    .right(px(drop_right))
                                    .top(top)
                                    .h(px(2.))
                                    .rounded(px(1.))
                                    .bg(rgb(drop_color))
                                    .shadow_sm(),
                            )
                        }),
                )
                .child(crate::controls::scrollbar(
                    "queue-scrollbar",
                    &self.scroll,
                    ink,
                ))
            })
    }

    fn clear_confirmation(&self, cx: &Context<Self>) -> crate::confirmation::Confirmation {
        let view = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "queue-clear",
            self.confirm_clear,
            crate::tr!("queue.clear_playlist"),
            crate::tr!("queue.are_you_sure_you_want_to_clear_the_entire_playlist_this_cannot"),
            self.confirm_focus.clone(),
            move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.confirm_clear = false;
                    if confirmed {
                        this.client.send(Command::ClearQueue);
                        if !this.full {
                            cx.emit(Closed);
                        }
                    }
                    window.focus(&this.focus, cx);
                    cx.notify();
                });
            },
        )
    }
}

impl Render for QueueView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dragging = cx.has_active_drag();
        #[cfg(feature = "native-probe")]
        if dragging && crate::render_probe::queue_frame_measure_enabled() {
            window.on_next_frame(|_, _| crate::render_probe::record_queue_frame());
        }
        if !dragging {
            self.drag.finish();
        }
        let presence = Presence::new("queue-presence", self.open)
            .transition(standard(if self.full { 600 } else { 200 }))
            .sample(window, cx);
        if !presence.should_render() {
            return div().into_any_element();
        }
        let viewport = window.viewport_size();
        let width = f32::from(viewport.width);
        let height = f32::from(viewport.height);
        let ink = if self.full {
            self.ink
        } else {
            crate::theme::colors(cx).ink
        };
        let full = self.full;
        let preferences = cx.global::<crate::preferences::Preferences>();
        let cover_ratio = if preferences.fullscreen_cover {
            0.5
        } else {
            preferences.cover_ratio
        };
        let panel = div()
            .id("queue-panel")
            .flex()
            .flex_col()
            .text_color(rgb(ink))
            .occlude()
            .track_focus(&self.focus)
            .when(full, |el| {
                el.absolute()
                    .left(px(width * cover_ratio + 16.))
                    .top(px(80.))
                    .w(px(width * (1. - cover_ratio) - 16.))
                    .h(px(height - 184.))
            })
            .when(!full, |el| {
                el.absolute()
                    .right(px(12.))
                    .bottom(px(71.))
                    .w(px(288.))
                    .h(px((height * 0.6).min(520.)))
                    .rounded(px(12.))
                    .bg(rgb(crate::theme::colors(cx).bright))
                    .shadow_lg()
                    .overflow_hidden()
            })
            .opacity(presence.progress)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(Closed);
                    cx.stop_propagation();
                }
            }))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(self.header(cx))
            .child(self.list(dragging, cx));
        div()
            .id("queue-dismiss")
            .absolute()
            .left_0()
            .bottom_0()
            .w(viewport.width)
            .h(viewport.height)
            .when(!full, |el| {
                el.on_click(cx.listener(|_, _, _, cx| cx.emit(Closed)))
            })
            .child(panel)
            .child(self.clear_confirmation(cx))
            .into_any_element()
    }
}
