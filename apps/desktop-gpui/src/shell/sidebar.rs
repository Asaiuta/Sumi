use super::*;
use crate::assets::Icon;
use crate::menu::ContextMenuExt;
use gpui_kit::base::v_virtual_list;
pub(super) struct Sidebar {
    playlists: Entity<crate::playlists::PlaylistSidebar>,
    config: Entity<crate::sidebar_config::Config>,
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
        config: Entity<crate::sidebar_config::Config>,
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
            config,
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
    fn sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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
                            let config = this.config.clone();
                            this.playlists.update(cx, |view, cx| {
                                view.sidebar_row(
                                    index,
                                    selection.as_ref(),
                                    expanded,
                                    config,
                                    window,
                                    cx,
                                )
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
            .id("shell-sidebar")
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
            .context_menu({
                let config = self.config.downgrade();
                move |menu, _, _| crate::sidebar_config::menu(menu, config.clone(), None)
            })
            .into_any_element()
    }
    fn sidebar_navigation(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let expanded = self.expansion(window, cx);
        let collapsed = narrow_sidebar(window.viewport_size().width.into())
            || cx
                .global::<crate::preferences::Preferences>()
                .collapsed_sidebar;
        let preferences = cx.global::<crate::preferences::Preferences>().clone();
        let sources_enabled = preferences.media_sources_enabled;
        let downloads_enabled = crate::downloads::enabled(cx);
        let sections = preferences
            .sidebar
            .navigation_sections(sources_enabled, downloads_enabled);
        let navigation_height = crate::sidebar_preferences::navigation_height(&sections, expanded);
        let mut items = div()
            .id("sidebar-navigation")
            .w_full()
            .h(px(navigation_height))
            .flex()
            .flex_col();
        let selection = self.history.read(cx).current.sidebar_selection();
        for section in sections {
            if section.divider_before {
                items = items.child(
                    div()
                        .mx(px(12. + 4. * expanded))
                        .h(px(1.))
                        .mb(px(5.))
                        .flex_shrink_0()
                        .bg(rgb(crate::theme::colors(cx).border)),
                );
            }
            if let Some(title) = section.title {
                items = items.child(
                    div()
                        .h(px(40. * expanded))
                        .overflow_hidden()
                        .flex_shrink_0()
                        .opacity(expanded)
                        .px(px(20. + 4. * expanded))
                        .flex()
                        .items_center()
                        .text_size(px(13.))
                        .text_color(tint(crate::theme::colors(cx).muted, 0.72))
                        .child(crate::typography::label(title)),
                );
            }
            for item in section.items {
                let label_key = item.label();
                let label = crate::i18n::text(label_key);
                let selected = selection == Some(SidebarSelection::Navigation(item));
                let hover_key = ElementId::from((ElementId::Name("nav-hover".into()), label_key));
                let fill_key = ElementId::from((ElementId::Name("nav-fill".into()), label_key));
                let (hover, alpha) = crate::surface::hover_progress(
                    hover_key,
                    (fill_key, "value").into(),
                    0. ..=0.05,
                    selected.then_some(0.1),
                    250,
                    window,
                    cx,
                );
                let row = div()
                    .id(ElementId::from((ElementId::Name("nav".into()), label_key)))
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
                            .child(label),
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
                            ElementId::from((ElementId::Name("nav-hint".into()), label_key)),
                            row.child(
                                div()
                                    .id(ElementId::from((
                                        ElementId::Name("nav-hover-region".into()),
                                        label_key,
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
                    });
                let config = self.config.downgrade();
                items = items.child(row.context_menu(move |menu, _, _| {
                    crate::sidebar_config::menu(menu, config.clone(), Some(item.key().to_owned()))
                }));
            }
        }
        let config = self.config.downgrade();
        items
            .child(
                div()
                    .mx(px(12. + 4. * expanded))
                    .h(px(1.))
                    .flex_shrink_0()
                    .bg(rgb(crate::theme::colors(cx).border)),
            )
            .context_menu(move |menu, _, _| crate::sidebar_config::menu(menu, config.clone(), None))
            .into_any_element()
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::SIDEBAR);
        div()
            .size_full()
            .relative()
            .child(self.sidebar(window, cx))
    }
}
