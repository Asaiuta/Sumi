use super::{HomeView, data};
use crate::local_catalog::TrackPresentation as _;
use crate::surface::{card, hover_card};
use crate::theme::tokens;
use crate::{
    assets::{Icon, icon},
    controls::{ActionButton, tint},
    navigation::{Navigate, Route},
    online::data::{CollectionKind, DetailRoute},
    theme::*,
};
use chrono::Timelike;
use gpui_kit::{base::Button, prelude::FluentBuilder, *};

fn heading(title: &str, subtitle: Option<&str>, cx: &App) -> Div {
    div()
        .child(
            div()
                .text_size(px(18.))
                .line_height(px(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(crate::typography::label(title.to_owned())),
        )
        .when_some(subtitle, |el, text| {
            el.child(
                div()
                    .mt(px(2.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                    .child(text.to_owned()),
            )
        })
}

impl HomeView {
    fn artwork(&self, key: Option<&str>, edge: f32, window: &mut Window) -> AnyElement {
        key.and_then(|key| self.client.covers.get(key, edge, window))
            .map(|image| img(image).size(px(edge)).rounded(px(8.)).into_any_element())
            .unwrap_or_else(|| cover(edge, 8.).into_any_element())
    }

    fn header(&self, cx: &App) -> Div {
        let values = [
            (
                self.summary
                    .as_ref()
                    .map(|s| format!("{:.1}", s.week_listened_ms as f64 / 3_600_000.)),
                "h",
                crate::tr!("home.this_week"),
            ),
            (
                self.summary
                    .as_ref()
                    .map(|summary| summary.week_favorite_adds.to_string()),
                crate::tr!("home.songs"),
                crate::tr!("home.new_favorites"),
            ),
            (
                self.summary.as_ref().map(|s| s.streak_days.to_string()),
                crate::tr!("home.days"),
                crate::tr!("home.streak"),
            ),
        ];
        div()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(24.))
            .child(
                div()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(30.))
                            .line_height(px(36.))
                            .font_weight(FontWeight::BOLD)
                            .child(crate::typography::label(data::greeting(
                                chrono::Local::now().hour(),
                            ))),
                    )
                    .child(
                        div()
                            .mt(px(8.))
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .text_color(tint(crate::theme::colors(cx).muted, 0.7))
                            .child(crate::tr!("home.music_s_ready_pick_a_track_to_start")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(24.))
                    .flex_shrink_0()
                    .children(values.into_iter().map(|(value, unit, label)| {
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(24.))
                                            .line_height(px(32.))
                                            .font_weight(FontWeight::BOLD)
                                            .child(value.unwrap_or_else(|| "—".into())),
                                    )
                                    .child(
                                        div()
                                            .text_color(rgb(crate::theme::colors(cx).muted))
                                            .child(unit),
                                    ),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                                    .child(label),
                            )
                    })),
            )
    }

    fn hero(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (artwork, title, tag, subtitle, previews) = if let Some(hero) = &self.online_hero {
            let first = hero.tracks.first()?;
            (
                first.artwork_url.as_deref(),
                if hero.liked {
                    crate::tr!("home.revisit_your_favorites").to_string()
                } else {
                    crate::tf!("home.start_with", a0 = first.title)
                },
                if hero.liked {
                    crate::tr!("home.favorites")
                } else {
                    crate::tr!("assets.daily_picks")
                },
                crate::tf!(
                    "home.tracks",
                    a0 = if hero.liked {
                        crate::tr!("home.all_your_favorite_music")
                    } else {
                        crate::tr!("home.selected_for_your_taste")
                    },
                    a1 = hero.total
                ),
                hero.tracks
                    .iter()
                    .take(4)
                    .map(|track| (track.title.clone(), track.artist_names()))
                    .collect::<Vec<_>>(),
            )
        } else {
            let first = self
                .hero
                .first()
                .and_then(|i| self.library.tracks.get(*i))?;
            (
                Some(first.media_id.as_str()),
                crate::tf!("home.rediscover", a0 = first.label()),
                crate::tr!("home.local"),
                crate::tf!(
                    "home.random_picks_from_your_library_tracks",
                    a0 = self.hero.len()
                ),
                self.hero
                    .iter()
                    .take(4)
                    .filter_map(|i| self.library.tracks.get(*i))
                    .map(|track| {
                        (
                            track.label().to_owned(),
                            track.artist.clone().unwrap_or_default(),
                        )
                    })
                    .collect(),
            )
        };
        Some(
            card(cx)
                .p(px(16.))
                .flex()
                .items_center()
                .gap(px(16.))
                .child(self.artwork(artwork, 128., window))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div().flex().child(
                                div()
                                    .h(px(20.))
                                    .px(px(6.))
                                    .rounded_full()
                                    .bg(tint(crate::theme::colors(cx).ink, 0.12))
                                    .text_size(px(12.))
                                    .line_height(px(20.))
                                    .child(tag),
                            ),
                        )
                        .child(
                            div()
                                .text_size(px(20.))
                                .line_height(px(28.))
                                .font_weight(FontWeight::BOLD)
                                .truncate()
                                .child(crate::typography::label(title)),
                        )
                        .child(
                            div()
                                .text_color(tint(crate::theme::colors(cx).muted, 0.7))
                                .truncate()
                                .child(subtitle),
                        )
                        .child(
                            div()
                                .mt(px(2.))
                                .flex()
                                .gap(px(8.))
                                .child(
                                    ActionButton::labeled(
                                        "hero-play",
                                        crate::tr!("daily.play_now"),
                                        32.,
                                    )
                                    .icon(Icon::Play)
                                    .primary()
                                    .round()
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.play_hero(0, false, cx);
                                            cx.stop_propagation()
                                        },
                                    )),
                                )
                                .child(
                                    ActionButton::labeled(
                                        "hero-append",
                                        crate::tr!("daily.add_to_queue"),
                                        32.,
                                    )
                                    .icon(Icon::Plus)
                                    .round()
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.play_hero(0, true, cx);
                                            cx.stop_propagation()
                                        },
                                    )),
                                ),
                        ),
                )
                .when(!narrow_sidebar(window.viewport_size().width.into()), |el| {
                    el.child(
                        div()
                            .w(px(320.))
                            .flex_shrink_0()
                            .border_l_1()
                            .border_color(tint(crate::theme::colors(cx).ink, 0.08))
                            .pl(px(16.))
                            .flex()
                            .flex_col()
                            .children(previews.into_iter().enumerate().map(
                                |(row, (title, artist))| {
                                    div()
                                        .id(("home-preview", row))
                                        .h(px(32.))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.play_hero(row, false, cx)
                                        }))
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .child(
                                            div()
                                                .w(px(20.))
                                                .text_size(px(12.))
                                                .text_color(tint(
                                                    crate::theme::colors(cx).muted,
                                                    0.35,
                                                ))
                                                .child(format!("{:02}", row + 1)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(crate::typography::label(title)),
                                        )
                                        .child(
                                            div()
                                                .max_w(px(96.))
                                                .truncate()
                                                .text_size(px(12.))
                                                .text_color(tint(
                                                    crate::theme::colors(cx).muted,
                                                    0.45,
                                                ))
                                                .child(artist),
                                        )
                                },
                            )),
                    )
                })
                .into_any_element(),
        )
    }

    fn quick_actions(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        div().grid().grid_cols(4).gap(px(12.)).children(
            [
                (
                    crate::tr!("assets.feeling_lucky"),
                    crate::tr!("home.play_a_random_track"),
                    Icon::Dices,
                ),
                (
                    crate::tr!("assets.daily_picks"),
                    crate::tr!("home.fresh_picks_every_day"),
                    Icon::CalendarDays,
                ),
                (
                    crate::tr!("assets.heart_mode"),
                    crate::tr!("home.smart_play_by_your_taste"),
                    Icon::HeartMode,
                ),
                (
                    crate::tr!("assets.personal_fm"),
                    crate::tr!("home.endless_recommendations"),
                    Icon::Radio,
                ),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (label, sub, glyph))| {
                let tile = hover_card(("home-quick", index), window, cx).0;
                tile.px(px(16.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .size(px(36.))
                            .flex_shrink_0()
                            .rounded(px(8.))
                            .bg(tint(crate::theme::colors(cx).accent, 0.1))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(glyph, 20., crate::theme::colors(cx).accent)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(crate::typography::label(label)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                                    .truncate()
                                    .child(sub),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        use crate::recommendations::{self, Action};
                        match index {
                            0 => this.play_random(),
                            1 => cx.emit(Navigate(Route::Daily)),
                            2 => {
                                recommendations::run(Action::Heartbeat { toggle: false }, cx);
                            }
                            _ => {
                                recommendations::run(Action::Fm(None), cx);
                            }
                        }
                    }))
            }),
        )
    }

    fn listening(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let repeated = self.top.first().is_some_and(|t| t.play_count >= 2);
        let subtitle = (!self.top.is_empty()).then(|| {
            if repeated {
                crate::tf!("home.tracks_worth_hearing_again", a0 = self.top.len())
            } else {
                crate::tf!(
                    "home.start_with_recently_played_tracks",
                    a0 = self.top.len()
                )
            }
        });
        let mut section = div().flex().flex_col().gap(px(12.)).child(heading(
            if repeated {
                crate::tr!("home.on_repeat")
            } else {
                crate::tr!("home.continue_listening")
            },
            subtitle.as_deref(),
            cx,
        ));
        if let Some(error) = &self.stats_error {
            section = section.child(
                div()
                    .text_color(rgb(crate::theme::colors(cx).muted))
                    .child(crate::tf!(
                        "home.listening_history_is_unavailable",
                        error = error
                    ))
                    .child(
                        Button::new("retry-listening")
                            .child(crate::tr!("cloud.retry"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.stats_lane.replace(());
                                this.load_stats(cx)
                            })),
                    ),
            );
        } else if self.top.is_empty() {
            section = section.child(
                div()
                    .rounded(px(12.))
                    .border_1()
                    .border_dashed()
                    .border_color(tint(crate::theme::colors(cx).ink, 0.12))
                    .py(px(40.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .text_color(tint(crate::theme::colors(cx).muted, 0.4))
                    .child(icon(Icon::Headphones, 28., crate::theme::colors(cx).muted).opacity(0.4))
                    .child(if self.stats_task.is_some() {
                        crate::tr!("home.reading_listening_history")
                    } else {
                        crate::tr!("home.no_play_history_yet_go_listen_to_something")
                    }),
            );
        } else {
            section = section.child(div().grid().grid_cols(3).gap(px(12.)).children(
                self.top.iter().enumerate().map(|(index, track)| {
                    let key = track
                        .external_artwork_url
                        .as_deref()
                        .or_else(|| track.has_cover_art.then_some(track.media_id.as_str()));
                    let (card, hovered) = hover_card(("home-top", index), window, cx);
                    card.p(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .w(px(20.))
                                .flex_shrink_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_center()
                                .text_color(tint(crate::theme::colors(cx).muted, 0.3))
                                .child(format!("{:02}", index + 1)),
                        )
                        .child(
                            div()
                                .size(px(48.))
                                .flex_shrink_0()
                                .relative()
                                .child(self.artwork(key, 48., window))
                                .child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .rounded(px(8.))
                                        .bg(tint(tokens::BLACK, 0.45))
                                        .opacity(hovered)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(Icon::Play, 20., tokens::WHITE)),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div().truncate().child(track.title.clone().unwrap_or_else(
                                        || crate::tr!("home.unknown_track").into(),
                                    )),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.))
                                        .line_height(px(16.))
                                        .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                                        .child(track.artist.clone().unwrap_or_default()),
                                ),
                        )
                        .when(f32::from(window.viewport_size().width) >= 1280., |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(12.))
                                    .text_color(tint(crate::theme::colors(cx).muted, 0.45))
                                    .child(crate::tf!("home.plays", a0 = track.play_count)),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, _| this.play_top(index)))
                }),
            ));
        }
        section
    }

    fn recommendations(&self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut sections = div().flex().flex_col().gap(px(24.));
        let columns = ((width + 16.) / 156.).floor().max(1.) as u16;
        let edge = (width - (columns as f32 - 1.) * 16.) / columns as f32;
        let feed = &self.feed.value;
        for (section, kind, title, subtitle, cards) in [
            (
                "home-recommended-playlists",
                CollectionKind::Playlist,
                if feed.authenticated {
                    crate::tr!("home.made_for_you")
                } else {
                    crate::tr!("home.recommended_playlists")
                },
                if feed.authenticated {
                    crate::tr!("home.playlists_handpicked_for_your_taste")
                } else {
                    crate::tr!("home.popular_playlists_everyone_s_listening_to")
                },
                &feed.recommended_playlists,
            ),
            (
                "home-radar-playlists",
                CollectionKind::Playlist,
                crate::tr!("home.radar"),
                crate::tr!("home.keeps_recommending_music_for_your_taste"),
                &feed.radar_playlists,
            ),
            (
                "home-featured-artists",
                CollectionKind::Artist,
                crate::tr!("home.artists"),
                crate::tr!("home.discover_artists_you_may_like"),
                &feed.featured_artists,
            ),
            (
                "home-new-albums",
                CollectionKind::Album,
                crate::tr!("home.new_releases"),
                crate::tr!("home.freshly_released_albums"),
                &feed.new_albums,
            ),
        ] {
            if cards.is_empty() {
                continue;
            }
            sections = sections.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(heading(title, Some(subtitle), cx))
                    .child(div().grid().grid_cols(columns).gap(px(16.)).children(
                        cards.iter().take(12).map(|item| {
                            let route = Route::ncm_collection(DetailRoute::new(kind, item.id));
                            let key = crate::shared_cover::key_for_route(&route)
                                .expect("home collection cards have an online identity");
                            let anchor = self.shared_anchors.instance_anchor(&key, section);
                            crate::cover_card::CoverCard {
                                id: (section, item.id).into(),
                                title: item.title.clone(),
                                subtitle: item.subtitle.clone().unwrap_or_default(),
                                image: item.cover_url.as_deref().and_then(|key| {
                                    if kind == CollectionKind::Artist {
                                        self.client.covers.get_artist(key, edge * 1.1, window)
                                    } else {
                                        self.client.covers.get(key, edge * 1.1, window)
                                    }
                                }),
                                artist: kind == CollectionKind::Artist,
                                edge,
                            }
                            .render_shared(anchor, window, cx)
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.shared_anchors.select_instance(&key, section);
                                    cx.emit(Navigate(route.clone()));
                                },
                            ))
                        }),
                    )),
            );
        }
        if self.feed.error.is_some() || !feed.errors.is_empty() {
            let messages = self.feed.error.clone().unwrap_or_else(|| {
                feed.errors
                    .iter()
                    .map(|e| format!("{}: {}", e.section, e.message))
                    .collect::<Vec<_>>()
                    .join("; ")
                    .into()
            });
            sections = sections.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(crate::theme::colors(cx).muted))
                    .child(crate::tf!(
                        "home.some_recommendations_could_not_load",
                        messages = messages
                    ))
                    .child(
                        Button::new("home-feed-retry")
                            .child(crate::tr!("cloud.retry"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.feed.refresh();
                                this.load_feed(cx)
                            })),
                    ),
            );
        }
        sections
    }
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::HOME);
        let width = f32::from(window.viewport_size().width);
        let sidebar = crate::theme::sidebar_width(
            width,
            cx.global::<crate::preferences::Preferences>()
                .collapsed_sidebar,
        );
        let content_width = (width - sidebar - 6.).min(1400.) - 48.;
        let frame_epoch = self.shared_anchors.frame_epoch();
        div()
            .size_full()
            .min_h_0()
            .line_height(px(20.))
            .relative()
            .child(
                canvas(
                    move |_, _, _| {
                        frame_epoch.advance();
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .id("home-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pr(px(6.))
                    .child(
                        div()
                            .max_w(px(1400.))
                            .mx_auto()
                            .px(px(24.))
                            .pt(px(24.))
                            .pb(px(40.))
                            .flex()
                            .flex_col()
                            .gap(px(24.))
                            .child(self.header(cx))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(12.))
                                    .children(self.hero(window, cx))
                                    .child(self.quick_actions(window, cx)),
                            )
                            .child(self.listening(window, cx))
                            .child(self.recommendations(content_width, window, cx)),
                    ),
            )
            .child(crate::controls::scrollbar(
                "home-scrollbar",
                &self.scroll,
                crate::theme::colors(cx).ink,
            ))
    }
}
