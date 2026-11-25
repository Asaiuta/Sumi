use super::{StatisticsView, charts, data};
use crate::assets::Icon;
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
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.activity.today.parse().ok())
            .unwrap_or_else(|| chrono::Local::now().date_naive());
        let cells = data::calendar(today);
        let columns = cells.len().div_ceil(7);
        let max = self
            .snapshot
            .as_ref()
            .map(|snapshot| {
                snapshot
                    .activity
                    .daily
                    .iter()
                    .map(|day| day.play_count)
                    .max()
                    .unwrap_or(0)
            })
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
                    crate::i18n::month_label(month, crate::i18n::Locale::current())
                } else {
                    ""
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
                            .and_then(|date| {
                                self.snapshot.as_ref()?.daily_counts.get(&date).copied()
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
                        if let Some(date) = date {
                            crate::tooltip::hint_lazy(
                                ("stat-day-hint", date.num_days_from_ce().unsigned_abs()),
                                cell,
                                move || {
                                    crate::tf!("statistics.plays", d = date, count = count).into()
                                },
                                gpui_kit::base::Placement::Top,
                                window,
                                cx,
                            )
                        } else {
                            cell
                        }
                    }))
            })
            .collect::<Vec<_>>();
        panel(cx)
            .w(px(300.))
            .flex_shrink_0()
            .child(heading(
                crate::tr!("statistics.listening_activity"),
                crate::tr!("statistics.last_90_days").into(),
                cx,
            ))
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
                                        1 => crate::tr!("daily.mon"),
                                        3 => crate::tr!("daily.wed"),
                                        5 => crate::tr!("daily.fri"),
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
                    .child(crate::tr!("statistics.less"))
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
                    .child(crate::tr!("statistics.more")),
            )
    }

    pub(super) fn hourly(&self, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        let mut counts = [0; 24];
        if let Some(snapshot) = &self.snapshot {
            for item in &snapshot.activity.hourly {
                let hour = item.hour as usize;
                if hour < counts.len() {
                    counts[hour] = item.play_count;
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
            .child(heading(
                crate::tr!("statistics.listening_hours"),
                String::new(),
                cx,
            ))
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
                                        .child(label(crate::tr!("statistics.most_played"))),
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
                            .child(label(if self.snapshot.is_some() {
                                crate::tr!("statistics.no_listening_hour_data_yet")
                            } else {
                                crate::tr!("cloud.loading")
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
                        .child(label(crate::tf!(
                            "statistics.your_favorite_listening_hour_is_00_with_tracks_played",
                            hour = format!("{:02}", hour),
                            count = count
                        ))),
                )
            })
    }

    pub(super) fn formats(&self, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        let formats = &self.summary.formats;
        let total_kinds = self.summary.format_kinds;
        let shell = panel(cx).child(heading(
            crate::tr!("statistics.audio_formats"),
            crate::tf!("statistics.formats", total_kinds = total_kinds),
            cx,
        ));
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
                    .child(crate::assets::icon(Icon::Music, 28., colors.muted).opacity(0.4))
                    .child(div().text_size(px(14.)).child(label(crate::tr!(
                        "statistics.no_data_yet_go_listen_to_some_songs"
                    )))),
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
                                                .child(label(crate::tr!("statistics.lossless"))),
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
                                                        .child(crate::tf!(
                                                            "statistics.tracks",
                                                            count = count,
                                                            a0 = format!(
                                                                "{:.1}",
                                                                *count as f32 / total as f32 * 100.
                                                            )
                                                        )),
                                                ),
                                        )
                                })),
                        ),
                ),
        )
    }
}
