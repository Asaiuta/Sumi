use super::*;
use crate::playlists::layout::navigation_height;
use gpui_kit::base::v_virtual_list;
pub(super) struct Sidebar {
    playlists: Entity<crate::playlists::PlaylistSidebar>,
    route: Route,
    expansion: motion::TransitionState<f32>,
    scroll: gpui_kit::base::VirtualListScrollHandle,
    _playlists: Subscription,
    _preferences: Subscription,
    _bounds: Subscription,
}
impl EventEmitter<Navigate> for Sidebar {}
impl Sidebar {
    pub(super) fn new(
        playlists: Entity<crate::playlists::PlaylistSidebar>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            _playlists: cx.observe(&playlists, |_, _, cx| cx.notify()),
            _preferences: crate::preferences::observe(
                crate::preferences::Scope::Shell,
                cx,
                |_, cx| cx.notify(),
            ),
            _bounds: cx.observe_window_bounds(window, |_, _, cx| cx.notify()),
            playlists,
            route: Route::default(),
            expansion: motion::TransitionState::default(),
            scroll: gpui_kit::base::VirtualListScrollHandle::new(),
        }
    }
    pub(super) fn select(&mut self, route: Route, cx: &mut Context<Self>) {
        if self.route != route {
            self.route = route;
            cx.notify();
        }
    }
    // Header and body share one retained timeline, independent of their element IDs.
    // Its owner receives the next-frame invalidation, including the terminal sample.
    pub(super) fn expansion(&self, window: &mut Window, cx: &mut Context<Self>) -> f32 {
        let collapsed = narrow_sidebar(window.viewport_size().width.into())
            || cx
                .global::<crate::preferences::Preferences>()
                .collapsed_sidebar;
        self.expansion
            .sample(if collapsed { 0. } else { 1. }, standard(300), window, cx)
            .value
    }
    fn sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let expanded = self.expansion(window, cx);
        let collapsed = narrow_sidebar(window.viewport_size().width.into())
            || cx
                .global::<crate::preferences::Preferences>()
                .collapsed_sidebar;
        let sizes = self
            .playlists
            .update(cx, |view, cx| view.sidebar_sizes(expanded, cx));
        let list = v_virtual_list(
            cx.entity(),
            "sidebar-items",
            sizes,
            |this, range, window, cx| {
                range
                    .map(|index| {
                        if index == 0 {
                            this.sidebar_navigation(window, cx).into_any_element()
                        } else {
                            let expanded = this.expansion(window, cx);
                            this.playlists.update(cx, |view, cx| {
                                view.sidebar_row(index, &this.route, expanded, window, cx)
                            })
                        }
                    })
                    .collect::<Vec<_>>()
            },
        )
        .track_scroll(&self.scroll)
        .with_sizing_behavior(ListSizingBehavior::Auto)
        .h_full();
        div()
            .size_full()
            .flex_shrink_0()
            .bg(rgb(crate::theme::colors(cx).panel))
            .border_r_1()
            .border_color(tint(crate::theme::colors(cx).accent, 0.1))
            .relative()
            .child(list)
            .when(!collapsed, |el| {
                el.child(crate::controls::scrollbar(
                    &self.scroll,
                    crate::theme::colors(cx).ink,
                ))
            })
    }
    fn sidebar_navigation(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let expanded = self.expansion(window, cx);
        let collapsed = narrow_sidebar(window.viewport_size().width.into())
            || cx
                .global::<crate::preferences::Preferences>()
                .collapsed_sidebar;
        let sources_enabled = cx
            .global::<crate::preferences::Preferences>()
            .media_sources_enabled;
        let mut items = div()
            .w_full()
            .h(px(navigation_height(sources_enabled)))
            .flex()
            .flex_col();
        for (index, label) in [
            "首页",
            "音乐库",
            "艺术家",
            "专辑",
            "文件夹",
            "统计",
            "我喜欢的音乐",
            "我的收藏",
            "我的云盘",
            "媒体源",
            "播放历史",
        ]
        .into_iter()
        .enumerate()
        {
            if index == 9 && !sources_enabled {
                continue;
            }
            let selected = self.route.sidebar_index() == index;
            if index == 6 {
                items = items.child(
                    div()
                        .mx(px(12. + 4. * expanded))
                        .mt(px(0.))
                        .mb(px(4.))
                        .h(px(1.))
                        .flex_shrink_0()
                        .bg(rgb(crate::theme::colors(cx).border)),
                );
            }
            let hover = window.use_keyed_state(("nav-hover", index), cx, |_, _| false);
            let alpha = motion::transition(
                (ElementId::from(("nav-fill", index)), "value"),
                if selected {
                    0.1
                } else if *hover.read(cx) {
                    0.05
                } else {
                    0.
                },
                standard(250),
                window,
                cx,
            );
            items = items.child(
                div()
                    .id(("nav", index))
                    .ml(px(8. + 4. * expanded))
                    .mr(px(8. + 10. * expanded))
                    .overflow_hidden()
                    .mb(px(4.))
                    .h(px(42.))
                    .flex_shrink_0()
                    .rounded(px(8.))
                    .bg(tint(crate::theme::colors(cx).accent, alpha))
                    .relative()
                    .flex()
                    .items_center()
                    .px(px(12.))
                    .gap(px(12.))
                    .cursor_pointer()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(rgb(if selected {
                        crate::theme::colors(cx).accent
                    } else {
                        crate::theme::colors(cx).ink
                    }))
                    .when(selected, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(8.))
                                .w(px(3.))
                                .h(px(26.))
                                .rounded_full()
                                .bg(rgb(crate::theme::colors(cx).accent)),
                        )
                    })
                    .child(icon(
                        label,
                        22. - 2. * expanded,
                        if selected {
                            crate::theme::colors(cx).accent
                        } else {
                            crate::theme::colors(cx).muted
                        },
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .whitespace_nowrap()
                            .opacity(expanded)
                            .child(label),
                    )
                    .when(index == 6 && !collapsed, |el| {
                        el.child(div().flex_1()).child(
                            circle("heart-mode", "心动模式", 26., crate::theme::colors(cx).ink)
                                .glyph(16.)
                                .fill(0.05),
                        )
                    })
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let route = match index {
                            0 => Some(Route::Home),
                            1 => Some(Route::Library),
                            2 => Some(Route::Artists),
                            3 => Some(Route::Albums),
                            4 => Some(Route::Folders),
                            5 => Some(Route::Statistics),
                            6 => Some(Route::Liked),
                            7 => Some(Route::Favorites),
                            8 => Some(Route::Cloud),
                            9 => Some(Route::MediaSources),
                            10 => Some(Route::Recent),
                            _ => None,
                        };
                        if let Some(route) = route {
                            cx.emit(Navigate(route));
                        }
                    }))
                    .when(!collapsed, |row| {
                        let hover = hover.clone();
                        row.on_hover(move |value, _, cx| {
                            hover.update(cx, |hover, cx| {
                                *hover = *value;
                                cx.notify();
                            })
                        })
                    })
                    .when(collapsed, |row| {
                        crate::tooltip::hint(
                            ("nav-hint", index),
                            row.child(
                                div()
                                    .id(("nav-hover-region", index))
                                    .absolute()
                                    .inset_0()
                                    .on_hover(move |value, _, cx| {
                                        hover.update(cx, |hover, cx| {
                                            *hover = *value;
                                            cx.notify();
                                        })
                                    }),
                            ),
                            label,
                            gpui_kit::base::Placement::Right,
                            window,
                            cx,
                        )
                    }),
            );
        }
        items.child(
            div()
                .mx(px(12. + 4. * expanded))
                .h(px(1.))
                .flex_shrink_0()
                .bg(rgb(crate::theme::colors(cx).border)),
        )
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::SIDEBAR);
        self.sidebar(window, cx)
    }
}
