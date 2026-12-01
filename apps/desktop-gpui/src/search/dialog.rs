use super::*;
use crate::theme::tokens;
use crate::{
    assets::{Icon, icon},
    controls::{standard, tint},
    theme::*,
};
use gpui_kit::base::{
    Dialog,
    motion::{self, Easing, Presence, PresenceSample, Transition},
};

impl SearchView {
    fn section(title: &'static str, glyph: Icon, cx: &App) -> Div {
        div()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(14.))
            .line_height(px(20.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(crate::theme::colors(cx).accent))
            .child(icon(glyph, 16., crate::theme::colors(cx).accent))
            .child(title)
    }
    fn option(
        &self,
        id: ElementId,
        index: usize,
        fill: (f32, f32),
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
            .px(px(8.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(tint(crate::theme::colors(cx).ink, alpha))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(10.))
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
        let presence = Presence::new("search-dialog", self.open)
            .transition(
                Transition::new(Duration::from_millis(200)).easing(Easing::CubicBezier {
                    x1: 0.16,
                    y1: 1.,
                    x2: 0.3,
                    y2: 1.,
                }),
            )
            .sample(window, cx);
        if !presence.should_render() {
            return div().into_any_element();
        }

        let query = self.input.read(cx).value().trim().to_owned();
        let (body, height) = self.dialog_body(&query, window, cx);
        let contents = self.dialog_contents(body, height, &presence, window, cx);
        self.dialog_layer(contents, presence.progress, window, cx)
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Div, f32) {
        let body = div().flex().flex_col().gap(px(16.)).px(px(16.)).pb(px(16.));
        let mut body = if query.is_empty() {
            self.append_empty_query_sections(body, window, cx)
        } else {
            self.append_search_sections(body, query, window, cx)
        };
        if let Some(error) = &self.dialog_error {
            body = body.child(
                div()
                    .px(px(8.))
                    .text_size(px(12.))
                    .text_color(rgb(tokens::ERROR))
                    .child(error.clone()),
            );
        }
        let body_view = cx.entity().downgrade();
        body = body.relative().flex_shrink_0().child(
            canvas(
                move |bounds, _, cx| {
                    let _ = body_view.update(cx, |this, cx| {
                        if this.body_height != bounds.size.height {
                            this.body_height = bounds.size.height;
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let history_len = cx.global::<history::HistoryStore>().values().len();
        if history_len > 0 {
            let mut chips = div().flex().flex_wrap().gap(px(6.));
            for i in 0..history_len {
                let word = cx.global::<history::HistoryStore>().values()[i].clone();
                let remove = word.clone();
                chips = chips.child(
                    self.option(("search-history", i).into(), i, (0.12, 0.20), window, cx)
                        .h(px(24.))
                        .min_h(px(24.))
                        .max_w(px(200.))
                        .py_0()
                        .pr(px(4.))
                        .rounded_full()
                        .font_weight(FontWeight::MEDIUM)
                        .gap(px(4.))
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
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(Self::section(
                                crate::tr!("search.recent_searches"),
                                Icon::History,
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
            let mut grid = div().grid().grid_cols(2).gap_x(px(8.)).gap_y(px(2.));
            for (i, word) in self.hot_words().iter().cloned().enumerate() {
                let score = crate::i18n::compact_count(word.score, crate::i18n::Locale::current());
                grid = grid.child(
                    self.option(
                        ("search-hot", i).into(),
                        history_len + i,
                        (0., 0.05),
                        window,
                        cx,
                    )
                    .min_h(px(44.))
                    .child(
                        div()
                            .w(px(20.))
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
                            .text_size(px(12.))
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
                    .gap(px(8.))
                    .child(Self::section(
                        crate::tr!("assets.trending_searches"),
                        Icon::Flame,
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let query = query.to_owned();
        let keyword = query.clone();
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(Self::section(crate::tr!("search.quick"), Icon::Zap, cx))
                .child(
                    self.option("search-quick".into(), 0, (0., 0.05), window, cx)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(crate::tf!("search.search_for", query = query)),
                        )
                        .child(icon(
                            Icon::ChevronRight,
                            16.,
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
            let mut group = div().flex().flex_col().gap(px(6.)).child(Self::section(
                crate::ncm::kind_label(kind),
                crate::ncm::kind_icon(kind),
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
                    self.option(("suggestion", i).into(), i + 1, (0., 0.05), window, cx)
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
                                            .text_size(px(12.))
                                            .line_height(px(16.))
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
        presence: &PresenceSample,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .font(app_font(cx))
            .w(px(
                560_f32.min(f32::from(window.viewport_size().width) - 32.)
            ))
            .max_h(px(f32::from(window.viewport_size().height) * 0.85))
            .rounded(px(12.))
            .border_1()
            .border_color(tint(crate::theme::colors(cx).border, 0.3))
            .bg(rgb(crate::theme::colors(cx).surface))
            .text_color(rgb(crate::theme::colors(cx).ink))
            .text_size(px(14.))
            .line_height(px(20.))
            .shadow_xl()
            .occlude()
            .flex()
            .flex_col()
            .overflow_hidden()
            .relative()
            .top(px(-8. * (1. - presence.progress)))
            .opacity(presence.progress)
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, _, cx| this.move_selection(event, cx)),
            )
            .child(
                div()
                    .px(px(16.))
                    .pt(px(16.))
                    .pb(px(12.))
                    .flex_shrink_0()
                    .child(
                        div().h(px(40.)).w_full().child(
                            Styled::h(crate::text_input::TextInput::new(&self.input), px(40.))
                                .appearance(false)
                                .focus_bordered(false)
                                .py_0()
                                .px(px(16.))
                                .gap(px(8.))
                                .text_size(px(16.))
                                .rounded(px(8.))
                                .bg(rgb(crate::theme::colors(cx).surface)
                                    .blend(tint(crate::theme::colors(cx).ink, 0.08).into()))
                                .border_1()
                                .border_color(rgb(crate::theme::colors(cx).accent))
                                .shadow(vec![BoxShadow {
                                    inset: false,
                                    color: tint(crate::theme::colors(cx).accent, 0.2),
                                    offset: point(px(0.), px(0.)),
                                    blur_radius: px(0.),
                                    spread_radius: px(2.),
                                }])
                                .prefix(
                                    icon(Icon::Search, 16., crate::theme::colors(cx).muted)
                                        .opacity(0.5),
                                ),
                        ),
                    ),
            )
            .child(
                div()
                    .relative()
                    .h(px(height))
                    .min_h_0()
                    .child(
                        div()
                            .id("search-dialog-scroll")
                            .h_full()
                            .pr(px(6.))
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
        progress: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        Dialog::new(cx)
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
            .backdrop(div().size_full().bg(tint(tokens::BLACK, 0.4 * progress)))
            .popup(contents)
            .into_any_element()
    }
}
