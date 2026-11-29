use super::*;
use crate::assets::Icon;
use crate::controls::{ActionButton, standard, tint};
use crate::theme::{cover, tokens};
use gpui_kit::base::motion;
use gpui_kit::base::{Tab, Tabs};

pub(super) fn result_grid_dimensions(
    kind: Kind,
    viewport_width: f32,
    collapsed_sidebar: bool,
) -> (f32, usize) {
    let width =
        viewport_width - crate::theme::sidebar_width(viewport_width, collapsed_sidebar) - 46.;
    let target_width = if kind == Kind::Artist { 140. } else { 160. };
    let columns = ((width + 20.) / target_width)
        .floor()
        .clamp(1., u16::MAX as f32) as usize;
    (width, columns)
}

impl SearchView {
    fn heading(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let selected = Kind::ALL.iter().position(|k| *k == self.kind).unwrap_or(0);
        let tab_width = Kind::ALL
            .iter()
            .map(|kind| {
                let text = crate::ncm::kind_label(*kind);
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
                    .child(provider_tabs(self.provider, cx)),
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
                        let provider = self.provider;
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
                            .child(crate::ncm::kind_label(kind))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(Navigate(Route::Search(query.clone(), kind, provider)))
                            }))
                    })),
            )
    }
    fn result_row(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match &self.items[index] {
            CatalogEntry::Track(track) if track.id.provider() == "ncm" => {
                let entry = super::catalog_track_entry(track);
                crate::online_track::row(
                    &entry,
                    index,
                    true,
                    self.current_song,
                    &self.client,
                    window,
                    cx,
                )
                .into_any_element()
            }
            CatalogEntry::Track(track) => {
                let entry = CatalogEntry::Track(track.clone());
                let play = cx.listener(move |this, _, window, cx| {
                    this.pick_catalog(entry.clone(), window, cx)
                });
                let artists = track
                    .artists
                    .iter()
                    .map(|artist| artist.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ");
                let duration = track.duration_secs.unwrap_or_default().max(0.0) as u64;
                let artwork = track
                    .artwork_url
                    .as_deref()
                    .and_then(|url| {
                        self.client
                            .covers
                            .get(url, crate::track_row::cover_edge(cx), window)
                    })
                    .map(|image| {
                        img(image)
                            .size(px(crate::track_row::cover_edge(cx)))
                            .rounded(px(8.))
                            .into_any_element()
                    })
                    .unwrap_or_else(|| {
                        cover(crate::track_row::cover_edge(cx), 8.).into_any_element()
                    });
                crate::track_row::TrackRow {
                    like: crate::theme::circle(
                        ("catalog-like", crate::ncm::track_key(track.id)),
                        "assets.like",
                        Icon::Heart,
                        28.,
                        crate::theme::colors(cx).accent,
                    )
                    .glyph(20.)
                    .on_click(|_, _, cx| {
                        cx.stop_propagation();
                        crate::feedback::show(
                            crate::tr!("search.provider_like_unavailable"),
                            true,
                            cx,
                        );
                    })
                    .into_any_element(),
                    id: ("catalog-track", crate::ncm::track_key(track.id)).into(),
                    number: index + 1,
                    current: false,
                    title: crate::typography::label(track.title.clone()).into_any_element(),
                    subtitle: div()
                        .flex()
                        .items_center()
                        .min_w_0()
                        .gap(px(4.))
                        .when_some(track.quality_label.as_deref(), |el, quality| {
                            el.child(crate::track_row::quality_tag(
                                quality.to_owned(),
                                if matches!(quality, "Lossless" | "Hi-Res") {
                                    tokens::WARNING
                                } else {
                                    crate::theme::colors(cx).muted
                                },
                            ))
                        })
                        .child(crate::typography::label(artists))
                        .into_any_element(),
                    album: Some(
                        crate::typography::label(
                            track
                                .album
                                .as_ref()
                                .map_or_else(String::new, |album| album.name.clone()),
                        )
                        .into_any_element(),
                    ),
                    artwork,
                    duration: format!("{}:{:02}", duration / 60, duration % 60),
                    size: None,
                }
                .render(window, cx, play)
                .into_any_element()
            }
            CatalogEntry::Collection(_) => div().into_any_element(),
        }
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
                            .filter_map(|entry| {
                                let CatalogEntry::Collection(collection) = entry else {
                                    return None;
                                };
                                let entry = entry.clone();
                                Some(
                                    crate::cover_card::CoverCard {
                                        id: ("search-card", collection_key(collection)).into(),
                                        title: collection.title.clone(),
                                        subtitle: collection
                                            .related_artists
                                            .iter()
                                            .map(|artist| artist.name.as_str())
                                            .collect::<Vec<_>>()
                                            .join(" / "),
                                        image: collection.artwork_url.as_ref().and_then(|url| {
                                            self.client.covers.get(url, edge * 1.1, window)
                                        }),
                                        artist: self.kind == Kind::Artist,
                                        edge,
                                    }
                                    .render(window, cx)
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.pick_catalog(entry.clone(), window, cx)
                                        },
                                    )),
                                )
                            }),
                    )
                    .into_any_element()
            })
            .collect()
    }
    pub(super) fn results(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let (width, columns) = result_grid_dimensions(
            self.kind,
            f32::from(window.viewport_size().width),
            cx.global::<crate::preferences::Preferences>()
                .collapsed_sidebar,
        );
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
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.heading(window, cx))
            .when(self.items.is_empty(), |el| {
                if let Some(error) = self.error.clone() {
                    el.child(crate::surface::state(
                        Some(Icon::Info),
                        div().child(crate::typography::label(error)).child(
                            ActionButton::labeled("retry-search", crate::tr!("cloud.retry"), 32.)
                                .icon(Icon::Refresh)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.configure(
                                        this.keyword.clone(),
                                        this.kind,
                                        this.provider,
                                        cx,
                                    )
                                })),
                        ),
                        true,
                        cx,
                    ))
                } else {
                    el.child(crate::surface::state(
                        (!self.loading).then_some(Icon::SearchX),
                        div().child(if self.loading {
                            crate::tr!("account.loading")
                        } else {
                            crate::tr!("search.no_matching_results")
                        }),
                        false,
                        cx,
                    ))
                }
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
                                        if this.continuation.is_some()
                                            && !this.loading
                                            && this.error.is_none()
                                        {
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
                                            } else if this.continuation.is_some() {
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
                            "search-results-scrollbar",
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

fn provider_tabs(selected: Provider, cx: &mut Context<SearchView>) -> Tabs {
    let colors = crate::theme::colors(cx);
    Tabs::new("search-provider-tabs")
        .w(px(160.))
        .h(px(36.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded_full()
        .border_1()
        .border_color(tint(colors.ink, 0.15))
        .bg(tint(colors.ink, 0.03))
        .p(px(2.))
        .children(
            [Provider::Ncm, Provider::Qq, Provider::Kugou]
                .into_iter()
                .enumerate()
                .map(|(index, provider)| {
                    let active = provider == selected;
                    let label = match provider {
                        Provider::Ncm => "NCM",
                        Provider::Qq => "QM",
                        Provider::Kugou => "KG",
                    };
                    Tab::new(("search-provider", index))
                        .selected(active)
                        .set_position(index + 1, 3)
                        .flex_1()
                        .h_full()
                        .px(px(12.))
                        .rounded_full()
                        .cursor_pointer()
                        .text_size(px(13.))
                        .text_color(rgb(colors.ink))
                        .styles(|styles| {
                            styles.selected(|style| {
                                style
                                    .bg(tint(colors.accent, 0.12))
                                    .font_weight(FontWeight::MEDIUM)
                            })
                        })
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_provider(provider, cx);
                        }))
                }),
        )
}

fn collection_key(collection: &sumi_app::application::catalog::CatalogCollection) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    collection.id.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::result_grid_dimensions;
    use crate::ncm::Kind;

    #[test]
    fn collection_grid_columns_match_the_rendered_search_layout() {
        assert_eq!(result_grid_dimensions(Kind::Album, 1280., false), (994., 6));
        assert_eq!(
            result_grid_dimensions(Kind::Artist, 1280., false),
            (994., 7)
        );
    }
}
