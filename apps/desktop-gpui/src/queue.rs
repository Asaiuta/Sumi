use crate::controls::{standard, tint};
use crate::{
    client::{Client, Command},
    model::{Playback, QueueEntry},
    theme::circle,
};
use gpui_kit::base::{
    VirtualListScrollHandle,
    motion::{self, Presence},
    v_virtual_list,
};
use gpui_kit::{prelude::FluentBuilder, *};
use std::{rc::Rc, sync::Arc};

const QUEUE_INK: u32 = 0x070709;

pub struct Closed;
#[derive(Default)]
struct RowInteraction {
    hovered: bool,
    pressed: bool,
}
pub struct QueueView {
    client: Arc<Client>,
    entries: Arc<Vec<QueueEntry>>,
    playback: Playback,
    scroll: VirtualListScrollHandle,
    row_sizes: Rc<Vec<Size<Pixels>>>,
    list_shape: (usize, bool),
    focus: FocusHandle,
    confirm_focus: FocusHandle,
    confirm_clear: bool,
    open: bool,
    full: bool,
    ink: u32,
    cover_revision: u64,
    _updates: Task<()>,
}
impl EventEmitter<Closed> for QueueView {}
impl Focusable for QueueView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl QueueView {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        let updates = client
            .updates
            .subscribe(crate::updates::CATALOG | crate::updates::TRACK | crate::updates::COVERS);
        let updates_task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        let entries = this.client.catalog.lock().ok().map(|c| c.queue.clone());
                        let playback = this.client.playback.lock().ok().map(|p| p.clone());
                        let revision = this.client.covers.revision();
                        let mut changed = revision != this.cover_revision;
                        this.cover_revision = revision;
                        if let Some(entries) = entries {
                            changed |= !Arc::ptr_eq(&entries, &this.entries);
                            this.entries = entries;
                        }
                        if let Some(playback) = playback {
                            changed |= playback.media_id != this.playback.media_id
                                || playback.file_path != this.playback.file_path;
                            this.playback = playback;
                        }
                        if changed {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            client,
            entries: Arc::new(Vec::new()),
            playback: Playback::default(),
            scroll: VirtualListScrollHandle::new(),
            row_sizes: Rc::new(Vec::new()),
            list_shape: (0, false),
            focus: cx.focus_handle(),
            confirm_focus: cx.focus_handle(),
            confirm_clear: false,
            open: false,
            full: false,
            ink: QUEUE_INK,
            cover_revision: 0,
            _updates: updates_task,
        }
    }
    pub fn configure(&mut self, open: bool, full: bool, ink: u32, cx: &mut Context<Self>) {
        if self.open != open || self.full != full || self.ink != ink {
            if open && !self.open {
                let current = self
                    .entries
                    .iter()
                    .position(|entry| entry.is_current(&self.playback))
                    .unwrap_or(0);
                self.scroll
                    .scroll_to_item(current + usize::from(full), ScrollStrategy::Center);
            }
            self.open = open;
            self.full = full;
            self.ink = ink;
            cx.notify();
        }
    }
    fn entry(
        &self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let entry = self.entries.get(index)?;
        let id = entry.entry_id;
        let active = entry.is_current(&self.playback);
        let colors = crate::theme::colors(cx);
        let ink = if self.full {
            self.ink
        } else if active {
            colors.accent
        } else {
            colors.ink
        };
        let interaction =
            window.use_keyed_state(("queue-hover", id), cx, |_, _| RowInteraction::default());
        let hovered = interaction.read(cx).hovered;
        let pressed = interaction.read(cx).pressed;
        let down = interaction.clone();
        let up = interaction.clone();
        let outside = interaction.clone();
        let alpha = motion::transition(
            (ElementId::from(("queue-fill", id)), "value"),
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
            (ElementId::from(("queue-remove-opacity", id)), "value"),
            if hovered { 1. } else { 0. },
            standard(200),
            window,
            cx,
        );
        let image = entry.media_id.as_ref().and_then(|id| {
            self.client
                .covers
                .get(id, if self.full { 48. } else { 36. }, window)
        });
        Some(
            div()
                .id(("queue-entry", id))
                .font(crate::theme::app_font(cx))
                .h(px(if self.full { 72. } else { 56. }))
                .pl(px(if self.full { 4. } else { 8. }))
                .pr(px(if self.full { 80. } else { 8. }))
                .py(px(if self.full { 4. } else { 2. }))
                .child(
                    div()
                        .id(("queue-card", id))
                        .h_full()
                        .rounded(px(if self.full { 12. } else { 6. }))
                        .px(px(if self.full { 10. } else { 8. }))
                        .relative()
                        .flex()
                        .items_center()
                        .gap(px(if self.full { 12. } else { 10. }))
                        .bg(tint(ink, alpha))
                        .cursor_pointer()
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
                                        .child(crate::typography::label(entry.label())),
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
                                            entry
                                                .artist
                                                .clone()
                                                .unwrap_or_else(|| "未知歌手".into()),
                                        )),
                                ),
                        )
                        .child(
                            circle(("queue-remove", id), "移除队列歌曲", 24., ink)
                                .glyph(14.)
                                .opacity(remove_opacity)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.client.send(Command::RemoveQueue(id));
                                    cx.stop_propagation();
                                })),
                        )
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
                .into_any_element(),
        )
    }
}
impl Render for QueueView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let empty = self.entries.is_empty();
        let preferences = cx.global::<crate::preferences::Preferences>();
        let cover_ratio = if preferences.fullscreen_cover {
            0.5
        } else {
            preferences.cover_ratio
        };
        if self.list_shape != (self.entries.len(), full) || self.row_sizes.is_empty() {
            let mut sizes =
                vec![size(px(0.), px(if full { 72. } else { 56. })); self.entries.len()];
            if full {
                sizes.insert(0, size(px(0.), px(32.)));
                sizes.push(size(px(0.), px(32.)));
            }
            self.row_sizes = Rc::new(sizes);
            self.list_shape = (self.entries.len(), full);
        }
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
            .child(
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
                                    .child(crate::typography::label("播放列表")),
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
                                    .child(format!("共 {} 首", self.entries.len())),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(if full { 12. } else { 2. }))
                            .child(
                                circle(
                                    "queue-locate",
                                    "定位当前",
                                    if full { 48. } else { 32. },
                                    ink,
                                )
                                .h(px(if full { 40. } else { 32. }))
                                .glyph(if full { 20. } else { 16. })
                                .fill(if full { 0.16 } else { 0. })
                                .hover_fill(if full { 0.22 } else { 0.08 })
                                .disabled(empty)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Some(index) = this
                                            .entries
                                            .iter()
                                            .position(|e| e.is_current(&this.playback))
                                        {
                                            this.scroll.scroll_to_item(
                                                index + usize::from(full),
                                                ScrollStrategy::Center,
                                            );
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                circle("queue-clear", "清空", if full { 48. } else { 32. }, ink)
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
                                    "关闭播放队列",
                                    if full { 48. } else { 32. },
                                    ink,
                                )
                                .h(px(if full { 40. } else { 32. }))
                                .glyph(if full { 20. } else { 16. })
                                .fill(if full { 0.16 } else { 0. })
                                .hover_fill(if full { 0.22 } else { 0.08 })
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed))),
                            ),
                    ),
            )
            .child(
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
                                crate::assets::icon("播放队列", if full { 40. } else { 32. }, ink)
                                    .opacity(0.14),
                            )
                            .child(crate::typography::label("播放列表为空"))
                    })
                    .when(!empty, |el| {
                        el.child(
                            v_virtual_list(
                                cx.entity(),
                                "queue-list",
                                self.row_sizes.clone(),
                                move |this, range, window, cx| {
                                    range
                                        .map(|row| {
                                            if full && (row == 0 || row == this.entries.len() + 1) {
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
                        .child(crate::controls::scrollbar(&self.scroll, ink))
                    }),
            );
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
            .map(|el| {
                let view = cx.entity().downgrade();
                el.child(crate::confirmation::Confirmation::new(
                    "queue-clear",
                    self.confirm_clear,
                    "清空播放列表",
                    "确认清空全部播放列表吗？此操作不可撤销！",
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
                ))
            })
            .into_any_element()
    }
}
