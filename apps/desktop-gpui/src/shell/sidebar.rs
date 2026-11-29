use super::*;
use crate::assets::Icon;
use crate::playlists::layout::navigation_height;
use gpui_kit::base::v_virtual_list;
pub(super) struct Sidebar {
    playlists: Entity<crate::playlists::PlaylistSidebar>,
    history: Entity<History>,
    _history: Subscription,
    expansion: motion::TransitionState<f32>,
    scroll: gpui_kit::base::VirtualListScrollHandle,
    _playlists: Subscription,
    _recommendations: Subscription,
    _downloads: Subscription,
    _preferences: Subscription,
    _bounds: Subscription,
}
impl EventEmitter<Navigate> for Sidebar {}
impl Sidebar {
    pub(super) fn new(
        playlists: Entity<crate::playlists::PlaylistSidebar>,
        history: Entity<History>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let recommendations = crate::recommendations::owner(cx);
        let downloads = crate::downloads::owner(cx);
        Self {
            _downloads: cx.observe(&downloads, |_, _, cx| cx.notify()),
            _recommendations: cx.observe(&recommendations, |_, _, cx| cx.notify()),
            _playlists: cx.observe(&playlists, |_, _, cx| cx.notify()),
            _preferences: crate::preferences::observe(
                crate::preferences::Scope::Shell,
                cx,
                |_, cx| cx.notify(),
            ),
            _bounds: cx.observe_window_bounds(window, |_, _, cx| cx.notify()),
            playlists,
            _history: cx.observe(&history, |_, _, cx| cx.notify()),
            history,
            expansion: motion::TransitionState::default(),
            scroll: gpui_kit::base::VirtualListScrollHandle::new(),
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
        let selection = self.history.read(cx).current.sidebar_selection();
        let list = v_virtual_list(
            cx.entity(),
            "sidebar-items",
            sizes,
            move |this, range, window, cx| {
                range
                    .map(|index| {
                        if index == 0 {
                            this.sidebar_navigation(window, cx).into_any_element()
                        } else {
                            let expanded = this.expansion(window, cx);
                            this.playlists.update(cx, |view, cx| {
                                view.sidebar_row(index, selection.as_ref(), expanded, window, cx)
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
                    "shell-sidebar-scrollbar",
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
            .h(px(navigation_height(
                sources_enabled,
                crate::downloads::enabled(cx),
            )))
            .flex()
            .flex_col();
        let selection = self.history.read(cx).current.sidebar_selection();
        for item in SidebarItem::ORDERED {
            let label = item.label();
            if item == SidebarItem::Downloads && !crate::downloads::enabled(cx) {
                continue;
            }
            if item == SidebarItem::MediaSources && !sources_enabled {
                continue;
            }
            let selected = selection == Some(SidebarSelection::Navigation(item));
            if item == SidebarItem::Liked {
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
            let hover_key = ElementId::from((ElementId::Name("nav-hover".into()), label));
            let fill_key = ElementId::from((ElementId::Name("nav-fill".into()), label));
            let (hover, alpha) = crate::surface::hover_progress(
                hover_key,
                (fill_key, "value").into(),
                0. ..=0.05,
                selected.then_some(0.1),
                250,
                window,
                cx,
            );
            items = items.child(
                div()
                    .id(ElementId::from((ElementId::Name("nav".into()), label)))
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
                        item.icon(),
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
                            .child(crate::i18n::text(label)),
                    )
                    .when(item == SidebarItem::Liked && !collapsed, |el| {
                        el.child(div().flex_1()).child(
                            circle(
                                "heart-mode",
                                "assets.heart_mode",
                                Icon::HeartMode,
                                26.,
                                if crate::recommendations::heartbeat_active(cx) {
                                    crate::theme::colors(cx).accent
                                } else {
                                    crate::theme::colors(cx).ink
                                },
                            )
                            .glyph(16.)
                            .fill(0.05)
                            .on_click(|_, _, cx| {
                                cx.stop_propagation();
                                crate::recommendations::run(
                                    crate::recommendations::Action::Heartbeat { toggle: true },
                                    cx,
                                );
                            }),
                        )
                    })
                    .when(
                        item == SidebarItem::Downloads
                            && !collapsed
                            && crate::downloads::owner(cx).read(cx).active > 0,
                        |el| {
                            el.child(div().flex_1()).child(
                                div()
                                    .text_size(px(11.))
                                    .child(crate::downloads::owner(cx).read(cx).active.to_string()),
                            )
                        },
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(Navigate(item.route()));
                    }))
                    .when(!collapsed, |row| {
                        let hover = hover.clone();
                        row.on_hover(move |value, _, cx| {
                            crate::surface::set_hover(&hover, *value, cx)
                        })
                    })
                    .when(collapsed, |row| {
                        crate::tooltip::hint(
                            ElementId::from((ElementId::Name("nav-hint".into()), label)),
                            row.child(
                                div()
                                    .id(ElementId::from((
                                        ElementId::Name("nav-hover-region".into()),
                                        label,
                                    )))
                                    .absolute()
                                    .inset_0()
                                    .on_hover(move |value, _, cx| {
                                        crate::surface::set_hover(&hover, *value, cx)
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
