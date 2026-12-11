use super::{RankingKind, StatisticsView};
use crate::{assets::icon, controls::tint, surface::card, typography::label};
use gpui_kit::{prelude::FluentBuilder, *};

fn group_rows<'a>(
    groups: &'a [sumi_application::app_database::ListeningGroup],
    artists: bool,
) -> Vec<RankItem<'a>> {
    groups
        .iter()
        .map(|group| RankItem {
            title: &group.name,
            subtitle: if artists {
                ""
            } else {
                group.artist.as_deref().unwrap_or("")
            },
            cover: artwork_key(&group.media_id, group.external_artwork_url.as_deref()),
            plays: group.play_count,
            enabled: group.local,
        })
        .collect()
}

fn artwork_key<'a>(media_id: &'a str, external_artwork_url: Option<&'a str>) -> &'a str {
    external_artwork_url
        .filter(|url| !url.trim().is_empty())
        .unwrap_or(media_id)
}

struct RankItem<'a> {
    title: &'a str,
    subtitle: &'a str,
    cover: &'a str,
    plays: u64,
    enabled: bool,
}

fn play_count(count: u64) -> String {
    crate::i18n::compact_count(count, crate::i18n::Locale::current())
}

impl StatisticsView {
    pub(super) fn ranking(
        &self,
        kind: RankingKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = crate::theme::colors(cx);
        let glyph = kind.icon();
        let rows: Vec<_> = match kind {
            RankingKind::Tracks => self
                .snapshot
                .as_ref()
                .map(|snapshot| {
                    snapshot
                        .top_tracks
                        .iter()
                        .map(|track| RankItem {
                            title: track
                                .title
                                .as_deref()
                                .unwrap_or(crate::tr!("home.unknown_track")),
                            subtitle: track
                                .artist
                                .as_deref()
                                .unwrap_or(crate::tr!("recent.unknown_artist")),
                            cover: artwork_key(
                                &track.media_id,
                                track.external_artwork_url.as_deref(),
                            ),
                            plays: track.play_count,
                            enabled: true,
                        })
                        .collect()
                })
                .unwrap_or_default(),
            RankingKind::Albums => self
                .snapshot
                .as_ref()
                .map(|snapshot| group_rows(&snapshot.activity.albums, false))
                .unwrap_or_default(),
            RankingKind::Artists => self
                .snapshot
                .as_ref()
                .map(|snapshot| group_rows(&snapshot.activity.artists, true))
                .unwrap_or_default(),
        };
        card(cx)
            .p(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .size(px(40.))
                            .rounded(px(12.))
                            .bg(tint(colors.accent, 0.12))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(glyph, 20., colors.accent)),
                    )
                    .child(
                        div()
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .line_height(px(24.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(label(kind.title())),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tint(colors.muted, 0.45))
                                    .child(format!("TOP {}", rows.len())),
                            ),
                    ),
            )
            .child(
                div()
                    .mt(px(12.))
                    .when(rows.len() == 1, |el| el.pb(px(8.)))
                    .when(rows.is_empty(), |el| {
                        el.h(px(224.))
                            .rounded(px(16.))
                            .bg(tint(colors.ink, 0.03))
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(8.))
                            .child(icon(glyph, 28., colors.muted).opacity(0.4))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .text_color(tint(colors.muted, 0.4))
                                    .child(label(if self.snapshot.is_some() {
                                        crate::tr!("statistics.no_play_data_yet")
                                    } else {
                                        crate::tr!("cloud.loading")
                                    })),
                            )
                    })
                    .children(
                        rows.iter()
                            .enumerate()
                            .map(|(index, item)| self.rank_row(kind, index, item, window, cx))
                            .collect::<Vec<_>>(),
                    ),
            )
    }

    fn rank_row(
        &self,
        kind: RankingKind,
        index: usize,
        item: &RankItem<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let colors = crate::theme::colors(cx);
        let id = ElementId::Name(format!("statistics-{kind:?}-{index}").into());
        let (hover, amount) = crate::surface::hover_progress(
            (id.clone(), "hover").into(),
            (id.clone(), "fill").into(),
            0. ..=1.,
            None,
            200,
            window,
            cx,
        );
        let first = index == 0;
        let edge = if first { 80. } else { 44. };
        let radius = if kind == RankingKind::Artists {
            edge / 2.
        } else if first {
            12.
        } else {
            8.
        };
        let image = div()
            .size(px(edge))
            .flex_shrink_0()
            .relative()
            .child(crate::cover_image::zoomed(
                if kind == RankingKind::Artists {
                    self.client.covers.get_artist(item.cover, edge, window)
                } else {
                    self.client.covers.get(item.cover, edge, window)
                },
                kind == RankingKind::Artists,
                edge,
                radius,
                1.,
            ))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(radius))
                    .border_1()
                    .border_color(tint(colors.ink, 0.1)),
            );
        let title = div()
            .min_w_0()
            .when(first, |el| el.pr(px(48.)))
            .child(
                div()
                    .text_size(px(if first { 16. } else { 14. }))
                    .line_height(px(20.))
                    .font_weight(if first {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .truncate()
                    .child(label(item.title.to_owned())),
            )
            .when(!item.subtitle.is_empty(), |el| {
                el.child(
                    div()
                        .mt(px(if first { 4. } else { 2. }))
                        .text_size(px(12.))
                        .line_height(px(if first { 12. } else { 16. }))
                        .text_color(tint(colors.muted, if first { 0.6 } else { 0.5 }))
                        .truncate()
                        .child(label(item.subtitle.to_owned())),
                )
            });
        let count = div()
            .flex()
            .items_baseline()
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(if first { 30. } else { 20. }))
                    .line_height(px(if first { 30. } else { 20. }))
                    .font_weight(FontWeight::BOLD)
                    .child(play_count(item.plays)),
            )
            .child(
                div()
                    .text_size(px(if first { 11. } else { 10. }))
                    .line_height(px(15.))
                    .text_color(tint(colors.muted, if first { 0.55 } else { 0.45 }))
                    .child(label(crate::tr!("statistics.plays_1079"))),
            );
        let mut row = div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(if first { 12. } else { 8. }))
            .p(px(if first { 12. } else { 6. }))
            .rounded(px(if first { 16. } else { 12. }))
            .bg(tint(
                if first { colors.accent } else { colors.ink },
                if first {
                    0.08 + amount * 0.03
                } else {
                    amount * 0.06
                },
            ))
            .when(index == 1, |el| el.mt(px(8.)))
            .when(item.enabled, |el| el.cursor_pointer())
            .on_hover(move |value, _, cx| crate::surface::set_hover(&hover, *value, cx));
        if first {
            row = row.child(image).child(
                div()
                    .h(px(80.))
                    .flex_1()
                    .min_w_0()
                    .relative()
                    .child(
                        div()
                            .h_full()
                            .py(px(6.))
                            .flex()
                            .flex_col()
                            .justify_between()
                            .child(title)
                            .child(count),
                    )
                    .child(
                        div()
                            .absolute()
                            .right_0()
                            .top(px(4.))
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(colors.accent))
                            .child("TOP 1"),
                    ),
            );
        } else {
            row = row
                .min_h(px(56.))
                .child(
                    div()
                        .w(px(20.))
                        .flex_shrink_0()
                        .text_center()
                        .text_size(px(12.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(tint(colors.muted, 0.45).blend(tint(colors.accent, amount)))
                        .child(format!("{:02}", index + 1)),
                )
                .child(image)
                .child(div().flex_1().min_w_0().child(title))
                .child(count.ml(px(8.)).flex_col().items_end().gap_0());
        }
        row.when(item.enabled, |el| {
            el.on_click(cx.listener(move |this, _, _, cx| this.open_rank(kind, index, cx)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::artwork_key;

    #[test]
    fn statistics_artwork_uses_external_url_and_falls_back_to_media_id() {
        assert_eq!(
            artwork_key("media-1", Some("https://img.example.test/cover.jpg")),
            "https://img.example.test/cover.jpg"
        );
        assert_eq!(artwork_key("media-1", None), "media-1");
        assert_eq!(artwork_key("media-1", Some("  ")), "media-1");
    }
}
