use super::*;
use crate::modal::Presentation;
use crate::theme::tokens;
use crate::{
    assets::{Icon, icon},
    controls::{standard, tint},
    menu::ContextMenuExt,
    theme::*,
};
use gpui_kit::base::motion;

impl SearchView {
    fn section(title: &'static str, glyph: Icon, p: &Presentation, cx: &App) -> Div {
        div()
            .px(p.unit(8.))
            .flex()
            .items_center()
            .gap(p.unit(6.))
            .text_size(p.unit(14.))
            .line_height(p.unit(20.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(crate::theme::colors(cx).accent))
            .child(icon(glyph, 16. * p.scale, crate::theme::colors(cx).accent))
            .child(title)
    }
    fn option(
        &self,
        id: ElementId,
        index: usize,
        fill: (f32, f32),
        p: &Presentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let hovered = window.use_keyed_state((id.clone(), "hover"), cx, |_, _| false);
        let alpha = motion::transition(
            (id.clone(), "fill"),
            if self.selected == Some(index) || *hovered.read(cx) {
                fill.1
            } else {
                fill.0
            },
            standard(200),
            window,
            cx,
        );
        div()
            .id(id)
            .relative()
            .min_w_0()
            .px(p.unit(8.))
            .py(p.unit(6.))
            .rounded(p.unit(8.))
            .bg(tint(crate::theme::colors(cx).ink, alpha))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(p.unit(10.))
            .child(
                canvas(
                    {
                        let view = cx.entity().downgrade();
                        move |bounds, _, cx| {
                            let _ = view.update(cx, |view, _| {
                                view.option_bounds.insert(index, bounds);
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .on_hover(move |value, _, cx| {
                hovered.update(cx, |hover, cx| {
                    *hover = *value;
                    cx.notify();
                })
            })
    }
    pub(super) fn dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.scroll_selected_option_into_view();
        let p = Presentation::sample("search-dialog", self.open, window, cx);
        if !p.visible {
            return div().into_any_element();
        }

        let query = self.input.read(cx).value().trim().to_owned();
        let (body, height) = self.dialog_body(&query, &p, window, cx);
        let contents = self.dialog_contents(body, height, &p, window, cx);
        self.dialog_layer(contents, &p, window, cx)
    }

    fn scroll_selected_option_into_view(&mut self) {
        if self.scroll_selection {
            self.scroll_selection = false;
            if let Some(bounds) = self.selected.and_then(|i| self.option_bounds.get(&i)) {
                let viewport = self.body_scroll.bounds();
                let delta = if bounds.top() < viewport.top() {
                    viewport.top() - bounds.top()
                } else if bounds.bottom() > viewport.bottom() {
                    viewport.bottom() - bounds.bottom()
                } else {
                    px(0.)
                };
                let mut offset = self.body_scroll.offset();
                offset.y += delta;
                self.body_scroll.set_offset(offset);
            }
        }
    }

    fn dialog_body(
        &mut self,
        query: &str,
        p: &Presentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Div, f32) {
        let body = div()
            .flex()
            .flex_col()
            .gap(p.unit(16.))
            .px(p.unit(16.))
            .pb(p.unit(16.));
        let mut body = if query.is_empty() {
            self.append_empty_query_sections(body, p, window, cx)
        } else {
            self.append_search_sections(body, query, p, window, cx)
        };
        if let Some(error) = &self.dialog_error {
            body = body.child(
                div()
                    .px(p.unit(8.))
                    .text_size(p.unit(12.))
                    .text_color(rgb(tokens::ERROR))
                    .child(error.clone()),
            );
        }
        let scale = p.scale;
        let body_view = cx.entity().downgrade();
        body = body.relative().flex_shrink_0().child(
            canvas(
                move |bounds, _, cx| {
                    let _ = body_view.update(cx, |this, cx| {
                        let height = px((f32::from(bounds.size.height) / scale).round());
                        if this.body_height != height {
                            this.body_height = height;
                            cx.notify();
                        }
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        );
        let max_height = f32::from(window.viewport_size().height) * 0.65;
        let height = motion::transition(
            "search-body-height",
            f32::from(self.body_height).min(max_height),
            crate::controls::ease_out(300),
            window,
            cx,
        );
        (body, height)
    }

    fn append_empty_query_sections(
        &mut self,
        mut body: Div,
        p: &Presentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let history_len = cx.global::<history::HistoryStore>().values().len();
        if history_len > 0 {
            let mut chips = div().flex().flex_wrap().gap(p.unit(6.));
            for i in 0..history_len {
                let word = cx.global::<history::HistoryStore>().values()[i].clone();
                let remove = word.clone();
                chips = chips.child(
                    self.option(("search-history", i).into(), i, (0.12, 0.20), p, window, cx)
                        .h(p.unit(24.))
                        .min_h(p.unit(24.))
                        .max_w(p.unit(200.))
                        .py_0()
                        .pr(p.unit(4.))
                        .rounded_full()
                        .font_weight(FontWeight::MEDIUM)
                        .gap(p.unit(4.))
                        .child(div().truncate().child(word.clone()))
                        .child(
                            circle(
                                ("remove-history", i),
                                "account.close",
                                Icon::Close,
                                16.,
                                crate::theme::colors(cx).ink,
                            )
                            .glyph(11.)
                            .scaled(p.scale)
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.global_mut::<history::HistoryStore>().remove(&remove);
                                    this.selected = None;
                                    window.focus(&this.input.read(cx).focus_handle(cx), cx);
                                    cx.stop_propagation();
                                    cx.notify();
                                },
                            )),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.submit(word.clone(), Kind::Song, window, cx)
                        })),
                );
            }
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(p.unit(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(Self::section(
                                crate::tr!("search.recent_searches"),
                                Icon::History,
                                p,
                                cx,
                            ))
                            .child(
                                circle(
                                    "clear-search-history",
                                    "assets.clear",
                                    Icon::Trash,
                                    24.,
                                    crate::theme::colors(cx).ink,
                                )
                                .glyph(14.)
                                .scaled(p.scale)
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        cx.global_mut::<history::HistoryStore>().clear();
                                        this.selected = None;
                                        window.focus(&this.input.read(cx).focus_handle(cx), cx);
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .child(chips),
            );
        }
        if !self.hot_words().is_empty() {
            let mut grid = div()
                .grid()
                .grid_cols(2)
                .gap_x(p.unit(8.))
                .gap_y(p.unit(2.));
            for (i, word) in self.hot_words().iter().cloned().enumerate() {
                let score = crate::i18n::compact_count(word.score, crate::i18n::Locale::current());
                grid = grid.child(
                    self.option(
                        ("search-hot", i).into(),
                        history_len + i,
                        (0., 0.05),
                        p,
                        window,
                        cx,
                    )
                    .min_h(p.unit(44.))
                    .child(
                        div()
                            .w(p.unit(20.))
                            .flex_shrink_0()
                            .text_center()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                            .child((i + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(crate::typography::label(word.text.clone())),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(p.unit(12.))
                            .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                            .child(score),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.submit(word.text.clone(), Kind::Song, window, cx)
                    })),
                );
            }
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(p.unit(8.))
                    .child(Self::section(
                        crate::tr!("assets.trending_searches"),
                        Icon::Flame,
                        p,
                        cx,
                    ))
                    .child(grid),
            );
        }
        body
    }

    fn append_search_sections(
        &mut self,
        mut body: Div,
        query: &str,
        p: &Presentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let query = query.to_owned();
        let keyword = query.clone();
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(p.unit(6.))
                .child(Self::section(crate::tr!("search.quick"), Icon::Zap, p, cx))
                .child(
                    self.option("search-quick".into(), 0, (0., 0.05), p, window, cx)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(crate::tf!("search.search_for", query = query)),
                        )
                        .child(icon(
                            Icon::ChevronRight,
                            16. * p.scale,
                            crate::theme::colors(cx).muted,
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.submit(keyword.clone(), Kind::Song, window, cx)
                        })),
                ),
        );
        for kind in [Kind::Song, Kind::Artist, Kind::Album, Kind::Playlist] {
            let entries: Vec<_> = self
                .suggestions
                .iter()
                .enumerate()
                .filter(|(_, e)| e.kind() == super::catalog_kind(kind))
                .map(|(i, e)| (i, e.clone()))
                .collect();
            if entries.is_empty() {
                continue;
            }
            let mut group = div().flex().flex_col().gap(p.unit(6.)).child(Self::section(
                crate::ncm::kind_label(kind),
                crate::ncm::kind_icon(kind),
                p,
                cx,
            ));
            for (i, entry) in entries {
                let subtitle = match &entry {
                    CatalogEntry::Track(track) => crate::online_track::subtitle(track),
                    CatalogEntry::Collection(collection) => collection
                        .related_artists
                        .iter()
                        .map(|artist| artist.name.as_str())
                        .collect::<Vec<_>>()
                        .join(" / "),
                };
                group = group.child(
                    self.option(("suggestion", i).into(), i + 1, (0., 0.05), p, window, cx)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().child(crate::typography::label(
                                    match &entry {
                                        CatalogEntry::Track(track) => track.title.clone(),
                                        CatalogEntry::Collection(collection) => {
                                            collection.title.clone()
                                        }
                                    },
                                )))
                                .when(!subtitle.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .truncate()
                                            .text_size(p.unit(12.))
                                            .line_height(p.unit(16.))
                                            .text_color(rgb(crate::theme::colors(cx).muted))
                                            .child(subtitle),
                                    )
                                }),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_catalog(entry.clone(), window, cx)
                        })),
                );
            }
            body = body.child(group);
        }
        body
    }

    fn dialog_contents(
        &mut self,
        body: Div,
        height: f32,
        p: &Presentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let input = self.input.clone();
        let view = cx.entity().downgrade();
        p.surface(560., window, cx)
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, _, cx| this.move_selection(event, cx)),
            )
            .child(
                div()
                    .px(p.unit(16.))
                    .pt(p.unit(16.))
                    .pb(p.unit(12.))
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("search-input-context")
                            .h(p.unit(40.))
                            .w_full()
                            .child(
                                Styled::h(
                                    crate::text_input::TextInput::new(&self.input),
                                    p.unit(40.),
                                )
                                .appearance(false)
                                .focus_bordered(false)
                                .py_0()
                                .px(p.unit(16.))
                                .gap(p.unit(8.))
                                .text_size(p.unit(16.))
                                .rounded(p.unit(8.))
                                .bg(rgb(crate::theme::colors(cx).surface)
                                    .blend(tint(crate::theme::colors(cx).ink, 0.08).into()))
                                .border(p.unit(1.))
                                .border_color(rgb(crate::theme::colors(cx).accent))
                                .shadow(vec![BoxShadow {
                                    inset: false,
                                    color: tint(crate::theme::colors(cx).accent, 0.2),
                                    offset: point(p.unit(0.), p.unit(0.)),
                                    blur_radius: p.unit(0.),
                                    spread_radius: p.unit(2.),
                                }])
                                .prefix(
                                    icon(
                                        Icon::Search,
                                        16. * p.scale,
                                        crate::theme::colors(cx).muted,
                                    )
                                    .opacity(0.5),
                                ),
                            )
                            .context_menu(move |menu, _, cx| {
                                super::input_menu::build(input.clone(), view.clone(), menu, cx)
                            }),
                    ),
            )
            .child(
                div()
                    .relative()
                    .h(p.unit(height))
                    .min_h_0()
                    .child(
                        div()
                            .id("search-dialog-scroll")
                            .h_full()
                            .pr(p.unit(6.))
                            .overflow_y_scroll()
                            .track_scroll(&self.body_scroll)
                            .on_mouse_move(cx.listener(|this, _, _, cx| {
                                if this.selected.take().is_some() {
                                    cx.notify();
                                }
                            }))
                            .child(body),
                    )
                    .child(crate::controls::scrollbar(
                        "search-dialog-scrollbar",
                        &self.body_scroll,
                        crate::theme::colors(cx).ink,
                    )),
            )
    }

    fn move_selection(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let moving_down = match event.keystroke.key.as_str() {
            "down" => true,
            "up" => false,
            _ => return,
        };
        let count = if self.input.read(cx).value().trim().is_empty() {
            cx.global::<history::HistoryStore>().values().len() + self.hot_words().len()
        } else {
            1 + self.suggestions.len()
        };
        if count == 0 {
            cx.stop_propagation();
            return;
        }
        self.selected = Some(match (self.selected, moving_down) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(index), true) => (index + 1) % count,
            (Some(index), false) => (index + count - 1) % count,
        });
        self.scroll_selection = true;
        cx.notify();
        cx.stop_propagation();
    }

    fn dialog_layer(
        &self,
        contents: Div,
        p: &Presentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        p.dialog(cx)
            .focus_handle(self.dialog_focus.clone())
            .items_start()
            .pt(px(f32::from(window.viewport_size().height) * 0.12))
            .request_close(move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if confirmed {
                        this.submit_search(window, cx);
                    } else {
                        this.close(window, cx);
                    }
                });
            })
            .popup(contents)
            .into_any_element()
    }
}
