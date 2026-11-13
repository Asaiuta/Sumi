use super::{StatisticsView, charts, data};
use crate::{controls::tint, surface::card, typography::label};
use chrono::Datelike;
use gpui_kit::{prelude::FluentBuilder, *};

fn heading(title: &'static str, note: String, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_size(px(16.))
                .line_height(px(24.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label(title)),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(tint(crate::theme::colors(cx).muted, 0.45))
                .child(label(note)),
        )
}
fn panel(cx: &App) -> Div {
    card(cx)
        .px(px(16.))
        .py(px(12.))
        .h(px(208.))
        .flex()
        .flex_col()
        .gap(px(12.))
}

impl StatisticsView {
    pub(super) fn heatmap(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let today = self
            .activity
            .as_ref()
            .and_then(|a| a.today.parse().ok())
            .unwrap_or_else(|| chrono::Local::now().date_naive());
        let cells = data::calendar(today);
        let columns = cells.len().div_ceil(7);
        let max = self
            .activity
            .as_ref()
            .map(|a| a.daily.iter().map(|d| d.play_count).max().unwrap_or(0))
            .unwrap_or(0) as f32;
        let mut previous_month = 0;
        let weeks = (0..columns)
            .map(|week| {
                let first = cells[week * 7..((week + 1) * 7).min(cells.len())]
                    .iter()
                    .flatten()
                    .next();
                let month = first.map_or(0, |d| d.month());
                let month_label = if month != previous_month {
                    format!("{month}月")
                } else {
                    String::new()
                };
                previous_month = month;
                div()
                    .w(px(13.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .h(px(20.))
                            .text_size(px(12.))
                            .line_height(px(12.))
                            .text_center()
                            .text_color(tint(colors.muted, 0.5))
                            .whitespace_nowrap()
                            .child(month_label),
                    )
                    .children((0..7).map(|row| {
                        let date = cells.get(week * 7 + row).copied().flatten();
                        let count = date
                            .and_then(|d| {
                                self.activity
                                    .as_ref()?
                                    .daily
                                    .iter()
                                    .find(|c| c.day == d.to_string())
                                    .map(|d| d.play_count)
                            })
                            .unwrap_or(0);
                        let cell = div()
                            .id(("stat-day", week * 7 + row))
                            .size(px(13.))
                            .rounded(px(3.))
                            .bg(tint(
                                colors.accent,
                                if count == 0 {
                                    0.06
                                } else {
                                    0.14 + count as f32 / max * 0.72
                                },
                            ))
                            .when(date.is_none(), |el| el.opacity(0.));
                        crate::tooltip::hint(
                            ("stat-day-hint", week * 7 + row),
                            cell,
                            date.map_or(String::new(), |d| format!("{d} · {count} 次播放")),
                            gpui_kit::base::Placement::Top,
                            window,
                            cx,
                        )
                    }))
            })
            .collect::<Vec<_>>();
        panel(cx)
            .w(px(300.))
            .flex_shrink_0()
            .child(heading("聆听足迹", "近 90 天".into(), cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().h(px(20.)))
                            .children((0..7).map(|i| {
                                div()
                                    .h(px(13.))
                                    .text_size(px(12.))
                                    .line_height(px(13.))
                                    .text_color(tint(colors.muted, 0.5))
                                    .child(match i {
                                        1 => "周一",
                                        3 => "周三",
                                        5 => "周五",
                                        _ => "",
                                    })
                            })),
                    )
                    .child(div().flex().gap(px(2.)).children(weeks)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(tint(colors.muted, 0.5))
                    .child("少")
                    .children((1..=5).map(|level| {
                        let count = (level as f32 / 5. * max).round();
                        let alpha = if count == 0. {
                            0.06
                        } else {
                            0.14 + count / max * 0.72
                        };
                        div()
                            .size(px(12.))
                            .rounded(px(3.))
                            .bg(tint(colors.accent, alpha))
                    }))
                    .child("多"),
            )
    }

    pub(super) fn hourly(&self, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        let mut counts = [0; 24];
        if let Some(activity) = &self.activity {
            for item in &activity.hourly {
                if item.hour < 24 {
                    counts[item.hour] = item.play_count;
                }
            }
        }
        let any = counts.iter().any(|c| *c > 0);
        let peak = counts
            .iter()
            .enumerate()
            .max_by_key(|(hour, count)| (**count, std::cmp::Reverse(*hour)))
            .map(|(hour, count)| (hour, *count));
        panel(cx)
            .gap(px(8.))
            .flex_1()
            .min_w_0()
            .child(heading("播放时段", String::new(), cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .when(any, |el| {
                        el.child(charts::hourly(counts, colors.accent, colors.panel))
                    })
                    .when(any, |el| {
                        let hour = peak.unwrap().0;
                        el.child(
                            div()
                                .absolute()
                                .left(relative((hour as f32 / 23. * 240.).clamp(28., 212.) / 240.))
                                .top(relative(20. / 128.))
                                .ml(px(-26.))
                                .mt(px(-16.5))
                                .px(px(8.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .bg(rgb(colors.accent))
                                .text_color(rgb(colors.on_accent))
                                .text_center()
                                .child(
                                    div()
                                        .text_size(px(9.))
                                        .line_height(px(9.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .opacity(0.8)
                                        .child(label("最常播放")),
                                )
                                .child(
                                    div()
                                        .mt(px(4.))
                                        .text_size(px(12.))
                                        .line_height(px(12.))
                                        .font_weight(FontWeight::BOLD)
                                        .child(format!("{hour:02}:00")),
                                ),
                        )
                    })
                    .when(!any, |el| {
                        el.flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(14.))
                            .text_color(tint(colors.muted, 0.4))
                            .child(label(if self.activity.is_some() {
                                "暂无播放时段数据"
                            } else {
                                "正在加载"
                            }))
                    }),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(px(10.))
                    .line_height(px(14.))
                    .text_color(tint(colors.muted, 0.4))
                    .children(
                        ["00", "06", "12", "18", "24"]
                            .into_iter()
                            .map(|v| div().child(v)),
                    ),
            )
            .when(any, |el| {
                let (hour, count) = peak.unwrap();
                el.child(
                    div()
                        .text_center()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(tint(colors.muted, 0.55))
                        .child(label(format!(
                            "你最喜欢在 {hour:02}:00 听歌，共计 {count} 首"
                        ))),
                )
            })
    }

    pub(super) fn formats(&self, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        let formats = &self.summary.formats;
        let total_kinds = self.summary.format_kinds;
        let shell = panel(cx).child(heading("音频格式", format!("{total_kinds} 种格式"), cx));
        if formats.is_empty() {
            return shell.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .text_color(tint(colors.muted, 0.4))
                    .child(crate::assets::icon("音乐库", 28., colors.muted).opacity(0.4))
                    .child(
                        div()
                            .text_size(px(14.))
                            .child(label("暂无数据，去听一些歌吧")),
                    ),
            );
        }
        let total = self.summary.known_formats.max(1);
        let lossless = self.summary.lossless;
        shell.child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(520.))
                        .max_w_full()
                        .flex()
                        .items_center()
                        .gap(px(16.))
                        .child(
                            div()
                                .relative()
                                .size(px(128.))
                                .flex_shrink_0()
                                .child(charts::donut(
                                    formats.iter().map(|(_, n)| *n).collect(),
                                    colors.accent,
                                ))
                                .child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(tint(colors.muted, 0.55))
                                                .child(label("无损占比")),
                                        )
                                        .child(
                                            div()
                                                .mt(px(4.))
                                                .text_size(px(20.))
                                                .line_height(px(20.))
                                                .font_weight(FontWeight::BOLD)
                                                .child(format!(
                                                    "{:.1}%",
                                                    lossless as f32 / total as f32 * 100.
                                                )),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .grid()
                                .grid_cols(2)
                                .gap(px(12.))
                                .children(formats.iter().enumerate().map(|(i, (name, count))| {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            div().size(px(8.)).flex_shrink_0().rounded_full().bg(
                                                tint(
                                                    colors.accent,
                                                    (0.92 - i as f32 * 0.14).max(0.24),
                                                ),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .text_size(px(12.))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .child(name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.))
                                                        .text_color(tint(colors.muted, 0.5))
                                                        .child(format!(
                                                            "{count} 首 · {:.1}%",
                                                            *count as f32 / total as f32 * 100.
                                                        )),
                                                ),
                                        )
                                })),
                        ),
                ),
        )
    }
}
