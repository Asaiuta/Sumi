use super::{HomeView, data};
use crate::surface::{card, hover_card};
use crate::{
    assets::icon,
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
    fn artwork(&self, key: Option<&str>, edge: f32, window: &Window) -> AnyElement {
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
                "本周时长",
            ),
            (
                self.summary
                    .as_ref()
                    .and_then(|s| s.week_favorite_adds)
                    .map(|n| n.to_string()),
                "首",
                "新增收藏",
            ),
            (
                self.summary.as_ref().map(|s| s.streak_days.to_string()),
                "天",
                "连续收听",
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
                            .child("音乐已就绪，挑一首开始吧"),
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
        let track = self
            .hero
            .first()
            .and_then(|i| self.library.tracks.get(*i))?;
        Some(
            card(cx)
                .p(px(16.))
                .flex()
                .items_center()
                .gap(px(16.))
                .child(self.artwork(Some(&track.media_id), 128., window))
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
                                    .child("本地曲库"),
                            ),
                        )
                        .child(
                            div()
                                .text_size(px(20.))
                                .line_height(px(28.))
                                .font_weight(FontWeight::BOLD)
                                .truncate()
                                .child(crate::typography::label(format!(
                                    "随机翻到了「{}」",
                                    track.label()
                                ))),
                        )
                        .child(
                            div()
                                .text_color(tint(crate::theme::colors(cx).muted, 0.7))
                                .truncate()
                                .child(format!("从本地曲库随机精选 · {} 首", self.hero.len())),
                        )
                        .child(
                            div()
                                .mt(px(2.))
                                .flex()
                                .gap(px(8.))
                                .child(
                                    ActionButton::labeled("hero-play", "立即播放", "播放", 32.)
                                        .primary()
                                        .round()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.play_hero(0, false);
                                            cx.stop_propagation()
                                        })),
                                )
                                .child(
                                    ActionButton::labeled(
                                        "hero-append",
                                        "添加到队列",
                                        "创建歌单",
                                        32.,
                                    )
                                    .round()
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.play_hero(0, true);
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
                            .children(self.hero.iter().take(4).enumerate().map(|(row, &index)| {
                                let track = &self.library.tracks[index];
                                div()
                                    .id(("home-preview", row))
                                    .h(px(32.))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .w(px(20.))
                                            .text_size(px(12.))
                                            .text_color(tint(crate::theme::colors(cx).muted, 0.35))
                                            .child(format!("{:02}", row + 1)),
                                    )
                                    .child(
                                        div().flex_1().min_w_0().truncate().child(
                                            crate::typography::label(track.label().to_owned()),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .max_w(px(96.))
                                            .truncate()
                                            .text_size(px(12.))
                                            .text_color(tint(crate::theme::colors(cx).muted, 0.45))
                                            .child(track.artist.clone().unwrap_or_default()),
                                    )
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    fn quick_actions(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        div().grid().grid_cols(4).gap(px(12.)).children(
            [
                ("试试手气", "随机播放一首", "试试手气"),
                ("每日推荐", "每天为你精选", "每日推荐"),
                ("心动模式", "根据喜好智能播放", "心动模式"),
                ("私人 FM", "为你不停推荐", "私人 FM"),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (label, sub, glyph))| {
                hover_card(("home-quick", index), window, cx)
                    .0
                    .px(px(16.))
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
                        if index == 0 {
                            this.play_random();
                        } else {
                            crate::feedback::show("请先登录网易云音乐", false, cx);
                        }
                    }))
            }),
        )
    }

    fn listening(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let repeated = self.top.first().is_some_and(|t| t.play_count >= 2);
        let subtitle = (!self.top.is_empty()).then(|| {
            if repeated {
                format!("这 {} 首歌，值得再听一次", self.top.len())
            } else {
                format!("从最近听过的 {} 首开始", self.top.len())
            }
        });
        let mut section = div().flex().flex_col().gap(px(12.)).child(heading(
            if repeated {
                "反复聆听"
            } else {
                "继续聆听"
            },
            subtitle.as_deref(),
            cx,
        ));
        if let Some(error) = &self.stats_error {
            section = section.child(
                div()
                    .text_color(rgb(crate::theme::colors(cx).muted))
                    .child(format!("暂时无法读取收听记录：{error}"))
                    .child(
                        Button::new("retry-listening")
                            .child("重试")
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
                    .child(icon("收听记录", 28., crate::theme::colors(cx).muted).opacity(0.4))
                    .child(if self.stats_task.is_some() {
                        "正在读取收听记录…"
                    } else {
                        "还没有播放记录，去听点什么吧"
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
                                        .bg(tint(0, 0.45))
                                        .opacity(hovered)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon("播放", 20., 0xffffff)),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(div().truncate().child(
                                    track.title.clone().unwrap_or_else(|| "未知歌曲".into()),
                                ))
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
                                    .child(format!("{} 次", track.play_count)),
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
        for (kind, title, subtitle, cards) in [
            (
                CollectionKind::Playlist,
                "推荐歌单",
                "大家都在听的热门歌单",
                &self.feed.recommended_playlists,
            ),
            (
                CollectionKind::Artist,
                "歌手推荐",
                "发现你可能喜欢的音乐人",
                &self.feed.featured_artists,
            ),
            (
                CollectionKind::Album,
                "新碟上架",
                "新鲜出炉的专辑",
                &self.feed.new_albums,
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
                            let route = Route::Online(DetailRoute::new(kind, item.id));
                            crate::cover_card::CoverCard {
                                id: (title, item.id).into(),
                                title: item.title.clone(),
                                subtitle: item.subtitle.clone().unwrap_or_default(),
                                image: item.cover_url.as_deref().and_then(|key| {
                                    self.client.covers.get(key, edge * 1.1, window)
                                }),
                                artist: kind == CollectionKind::Artist,
                                edge,
                            }
                            .render(window, cx)
                            .on_click(
                                cx.listener(move |_, _, _, cx| cx.emit(Navigate(route.clone()))),
                            )
                        }),
                    )),
            );
        }
        if self.feed_error.is_some() || !self.feed.errors.is_empty() {
            let messages = self.feed_error.clone().unwrap_or_else(|| {
                self.feed
                    .errors
                    .iter()
                    .map(|e| format!("{}: {}", e.section, e.message))
                    .collect::<Vec<_>>()
                    .join("；")
            });
            sections = sections.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(crate::theme::colors(cx).muted))
                    .child(format!("部分推荐暂时无法加载：{messages}"))
                    .child(
                        Button::new("home-feed-retry")
                            .child("重试")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.feed_loaded = None;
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
        let width = f32::from(window.viewport_size().width);
        let sidebar = crate::theme::sidebar_width(
            width,
            cx.global::<crate::preferences::Preferences>()
                .collapsed_sidebar,
        );
        let content_width = (width - sidebar - 6.).min(1400.) - 48.;
        div()
            .size_full()
            .min_h_0()
            .line_height(px(20.))
            .relative()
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
                &self.scroll,
                crate::theme::colors(cx).ink,
            ))
    }
}
