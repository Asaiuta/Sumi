use super::*;
use crate::controls::{standard, tint};
use crate::theme::tokens;
use gpui_kit::base::motion;

impl SearchView {
    fn heading(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let selected = Kind::ALL.iter().position(|k| *k == self.kind).unwrap_or(0);
        let tab_width = Kind::ALL
            .iter()
            .map(|kind| {
                let text = kind.label();
                let runs = crate::typography::runs(
                    text,
                    window.text_style().font(),
                    rgb(tokens::BLACK).into(),
                );
                f32::from(
                    window
                        .text_system()
                        .shape_line(text.into(), px(14.), &runs, None)
                        .width,
                ) + 20.
            })
            .fold(52., f32::max);
        let left = motion::transition(
            "search-tab",
            (tab_width - 24.) / 2. + selected as f32 * (tab_width + 12.),
            standard(320),
            window,
            cx,
        );
        div()
            .px(px(20.))
            .pt(px(8.))
            .pb(px(8.))
            .flex_shrink_0()
            .child(
                div()
                    .h(px(36.))
                    .mb(px(16.))
                    .flex()
                    .items_end()
                    .justify_between()
                    .gap(px(16.))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(30.))
                                    .line_height(px(36.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(self.keyword.clone()),
                            )
                            .child(
                                div()
                                    .ml(px(8.))
                                    .flex_shrink_0()
                                    .text_size(px(18.))
                                    .line_height(px(28.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tint(crate::theme::colors(cx).muted, 0.6))
                                    .child(crate::typography::label(crate::tr!(
                                        "search.search_results"
                                    ))),
                            ),
                    )
                    .child(
                        div()
                            .w(px(160.))
                            .h(px(36.))
                            .p(px(2.))
                            .rounded_full()
                            .border_1()
                            .border_color(tint(crate::theme::colors(cx).ink, 0.15))
                            .bg(tint(crate::theme::colors(cx).ink, 0.03))
                            .flex()
                            .gap(px(4.))
                            .children(["NCM", "QM", "KG"].into_iter().enumerate().map(
                                |(i, label)| {
                                    div()
                                        .flex_1()
                                        .px(px(12.))
                                        .h_full()
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(i == 0, |el| {
                                            el.bg(tint(crate::theme::colors(cx).accent, 0.12))
                                        })
                                        .child(label)
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .relative()
                    .h(px(37.))
                    .pt(px(1.))
                    .flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .absolute()
                            .left(px(left))
                            .bottom(px(2.))
                            .w(px(24.))
                            .h(px(3.))
                            .rounded_full()
                            .bg(rgb(crate::theme::colors(cx).accent)),
                    )
                    .children(Kind::ALL.into_iter().enumerate().map(|(i, kind)| {
                        let query = self.keyword.clone();
                        div()
                            .id(("search-kind", i))
                            .w(px(tab_width))
                            .h(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(rgb(if kind == self.kind {
                                crate::theme::colors(cx).accent
                            } else {
                                crate::theme::colors(cx).muted
                            }))
                            .child(kind.label())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(Navigate(Route::Search(query.clone(), kind)))
                            }))
                    })),
            )
    }
    fn result_row(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        crate::online_track::row(
            &self.items[index],
            index,
            true,
            self.current_song,
            &self.client,
            window,
            cx,
        )
        .into_any_element()
    }
    fn result_cards(
        &self,
        range: std::ops::Range<usize>,
        columns: usize,
        edge: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        range
            .map(|row| {
                div()
                    .w_full()
                    .h(px(edge + 96.))
                    .px(px(20.))
                    .grid()
                    .grid_cols(columns as u16)
                    .items_start()
                    .gap(px(20.))
                    .children(
                        self.items
                            .iter()
                            .skip(row * columns)
                            .take(columns)
                            .map(|entry| {
                                let entry = entry.clone();
                                crate::cover_card::CoverCard {
                                    id: ("search-card", entry.key()).into(),
                                    title: entry.name.clone(),
                                    subtitle: entry.artist.clone(),
                                    image: entry.cover.as_ref().and_then(|url| {
                                        self.client.covers.get(url, edge * 1.1, window)
                                    }),
                                    artist: self.kind == Kind::Artist,
                                    edge,
                                }
                                .render(window, cx)
                                .on_click(cx.listener(
                                    move |this, _, window, cx| this.pick(entry.clone(), window, cx),
                                ))
                            }),
                    )
                    .into_any_element()
            })
            .collect()
    }
    pub(super) fn results(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let width = f32::from(window.viewport_size().width)
            - crate::theme::sidebar_width(
                window.viewport_size().width.into(),
                cx.global::<crate::preferences::Preferences>()
                    .collapsed_sidebar,
            )
            - 46.;
        let columns = ((width + 20.)
            / (if self.kind == Kind::Artist {
                140.
            } else {
                160.
            }))
        .floor()
        .clamp(1., u16::MAX as f32) as usize;
        let edge = (width - (columns - 1) as f32 * 20.) / columns as f32;
        let song = self.kind == Kind::Song;
        let content_rows = if song {
            self.items.len()
        } else {
            self.items.len().div_ceil(columns)
        };
        self.scroll.sync(
            content_rows,
            columns,
            px(if song {
                crate::track_row::row_height(cx)
            } else {
                edge + 96.
            }),
        );
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.heading(window, cx))
            .when(self.items.is_empty(), |el| {
                el.child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_col()
                        .gap(px(12.))
                        .text_color(tint(crate::theme::colors(cx).muted, 0.6))
                        .child(self.error.clone().unwrap_or_else(|| {
                            if self.loading {
                                crate::tr!("account.loading").into()
                            } else {
                                crate::tr!("search.no_matching_results").into()
                            }
                        }))
                        .when(self.error.is_some(), |el| {
                            el.child(
                                gpui_kit::base::Button::new("retry-search")
                                    .px(px(12.))
                                    .py(px(6.))
                                    .rounded_full()
                                    .bg(tint(crate::theme::colors(cx).ink, 0.08))
                                    .cursor_pointer()
                                    .child(crate::tr!("cloud.retry"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.configure(this.keyword.clone(), this.kind, cx)
                                    })),
                            )
                        }),
                )
            })
            .when(!self.items.is_empty(), |el| {
                el.when(song, |el| {
                    el.child(crate::track_row::heading(true, false, cx))
                })
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .pr(px(6.))
                        .child(
                            self.scroll
                                .render("search-list", cx, move |this, i, window, cx| {
                                    if i == content_rows {
                                        if this.more && !this.loading && this.error.is_none() {
                                            let view = cx.entity().downgrade();
                                            cx.defer(move |cx| {
                                                let _ =
                                                    view.update(cx, |this, cx| this.load_more(cx));
                                            });
                                        }
                                        crate::paged_list::footer(
                                            if this.loading {
                                                crate::tr!("account.loading")
                                            } else if this.error.is_some() {
                                                crate::tr!("cloud.could_not_load_click_to_retry")
                                            } else if this.more {
                                                crate::tr!("favorites.load_more")
                                            } else {
                                                crate::tr!("cloud.no_more")
                                            },
                                            cx,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| this.load_more(cx)))
                                        .into_any_element()
                                    } else if song {
                                        this.result_row(i, window, cx)
                                    } else {
                                        this.result_cards(i..i + 1, columns, edge, window, cx)
                                            .remove(0)
                                    }
                                })
                                .when(!song, |list| list.pt(px(8.)))
                                .h_full(),
                        )
                        .child(crate::controls::scrollbar(
                            &self.scroll.handle,
                            crate::theme::colors(cx).ink,
                        )),
                )
            })
    }
}
impl Render for SearchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.dialog(window, cx);
        if self.active {
            self.results(window, cx).child(dialog)
        } else {
            div().absolute().w_0().h_0().child(dialog)
        }
    }
}
