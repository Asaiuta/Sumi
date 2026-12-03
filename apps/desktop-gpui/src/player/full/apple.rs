use super::*;

impl PlayerView {
    pub(super) fn collapse_handle(&self, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("apple-collapse")
            .role(Role::Button)
            .aria_label(crate::tr!("assets.close_full_player"))
            .absolute()
            .top(px(16.))
            .left(px(width / 2. - 44.))
            .w(px(88.))
            .h(px(29.))
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(
                div()
                    .w(px(56.))
                    .h(px(5.))
                    .rounded_full()
                    .bg(tint(self.ink, 0.4)),
            )
            .on_click(cx.listener(|this, _, window, cx| this.mode(false, window, cx)))
    }

    pub(super) fn apple_controls(
        &self,
        column: AppleColumn,
        cover: Cover,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let ink = self.ink;
        let playback = &self.snapshot.playback;
        let title = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .text_size(px(column.title_size))
                    .line_height(px(column.title_size * 1.25))
                    .child(
                        div()
                            .truncate()
                            .text_color(tint(ink, 0.9))
                            .font_weight(FontWeight::MEDIUM)
                            .child(playback.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(tint(ink, 0.45))
                            .child(playback.artist.clone()),
                    ),
            )
            .child(
                crate::likes::for_track(
                    "apple-like",
                    &self.client,
                    crate::likes::playback_id(playback),
                    32.,
                    16.,
                    ink,
                )
                .map_icon(|icon| {
                    if icon == Icon::HeartFilled {
                        Icon::AmStarFilled
                    } else {
                        Icon::AmStar
                    }
                })
                .fill(0.16)
                .hover_fill(0.22),
            )
            .child(
                self.track_menu_button(
                    circle(
                        "apple-more",
                        "assets.more_77",
                        Icon::MoreHorizontal,
                        32.,
                        ink,
                    )
                    .glyph(16.)
                    .fill(0.16)
                    .hover_fill(0.22),
                    false,
                    cx,
                ),
            );
        let controls = div()
            .absolute()
            .left(px(cover.center_x - cover.edge / 2.))
            .top(px(column.cover_top + cover.edge + column.cover_gap))
            .w(px(cover.edge))
            .flex()
            .flex_col()
            .gap(px(column.group_gap))
            .child(title)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(self.seek_bar(
                        &self.full_slider,
                        SeekRail {
                            width: cover.edge,
                            height: 20.,
                            rail: 8.,
                            thumb: 0.,
                            ink,
                        },
                        window,
                        cx,
                    ))
                    .child(
                        div()
                            .relative()
                            .h(px(column.time_size * 1.5))
                            .w_full()
                            .flex()
                            .justify_center()
                            .items_center()
                            .child(div().absolute().inset_0().child(self.time_full.clone()))
                            .when_some(self.full_quality(), |el, quality| {
                                el.child(
                                    div()
                                        .id("apple-quality")
                                        .role(Role::Button)
                                        .aria_label(crate::tr!("assets.output_information"))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .bg(tint(ink, 0.15))
                                        .text_size(px(column.time_size))
                                        .line_height(px(column.time_size))
                                        .text_color(tint(ink, 0.8))
                                        .when(matches!(quality, "Lossless" | "Hi-Res"), |el| {
                                            el.child(
                                                icon(Icon::Lossless, column.time_size * 1.2, ink)
                                                    .opacity(0.8),
                                            )
                                        })
                                        .child(quality)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toolbox.open(toolbox::Tool::Output, window, cx)
                                        })),
                                )
                            }),
                    ),
            )
            .child(self.transport(TransportLayout::Apple(column), cx))
            .child(self.volume.clone());

        // Only the two control regions participate in immersive hover, leaving the lyric pane interactive.
        div()
            .absolute()
            .inset_0()
            .child(self.immersive_controls(controls, "apple-column", cx))
            .child(
                self.immersive_controls(
                    div()
                        .absolute()
                        .right(px(24.))
                        .bottom(px(16.))
                        .h(px(64.))
                        .flex()
                        .items_center()
                        .gap(px(16.))
                        .child(self.lyric_toggle(PlayerLayout::Apple, cx))
                        .child(
                            self.queue_button(
                                circle(
                                    "apple-queue",
                                    "account.play_queue",
                                    if self.queue {
                                        Icon::AmPlaylistActive
                                    } else {
                                        Icon::AmPlaylist
                                    },
                                    36.,
                                    ink,
                                )
                                .glyph(36.)
                                .content_opacity(0.45),
                                cx,
                            ),
                        ),
                    "apple-utilities",
                    cx,
                ),
            )
    }
}
