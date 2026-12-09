//! Window controls and branding. Shell keeps navigation ownership.
use super::*;
use crate::assets::Icon;
use crate::menu::MenuItem;

pub struct WindowHeader {
    shell: WeakEntity<Shell>,
    _subscriptions: [Subscription; 4],
}
impl WindowHeader {
    pub(crate) fn new(shell: &Entity<Shell>, cx: &mut Context<Self>) -> Self {
        let account = shell.read(cx).account.clone();
        let history = shell.read(cx).history.clone();
        let update_dialog = shell.read(cx).settings.read(cx).update_dialog.clone();
        Self {
            shell: shell.downgrade(),
            _subscriptions: [
                cx.observe(&account, |_, _, cx| cx.notify()),
                cx.observe(&history, |_, _, cx| cx.notify()),
                cx.observe(&update_dialog, |_, _, cx| cx.notify()),
                crate::preferences::observe(
                    crate::preferences::Scope::WindowHeader,
                    cx,
                    |_, cx| cx.notify(),
                ),
            ],
        }
    }
}
impl Render for WindowHeader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::HEADER);
        let shell_entity = self.shell.clone();
        self.shell
            .update(cx, |shell, cx| {
                let expanded = shell
                    .sidebar
                    .update(cx, |sidebar, cx| sidebar.expansion(window, cx));
                let brand_hover = window.use_keyed_state("shell-brand-hover", cx, |_, _| false);
                let brand_scale = motion::transition(
                    "shell-brand-hover-scale",
                    if *brand_hover.read(cx) { 1.05 } else { 1. },
                    standard(300),
                    window,
                    cx,
                );
                let brand_hover_state = brand_hover.clone();
                let brand_shell = shell_entity.clone();
                div()
                    .w_full()
                    .h(px(64.))
                    .flex_shrink_0()
                    .flex()
                    .child(
                        crate::window_chrome::drag_region()
                            .w(px(64. + 176. * expanded))
                            .h_full()
                            .flex_shrink_0()
                            .bg(rgb(crate::theme::colors(cx).panel))
                            .border_r_1()
                            .border_color(tint(crate::theme::colors(cx).accent, 0.1))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .id("shell-brand-link")
                                    .flex()
                                    .items_center()
                                    .gap(px(8. * expanded * brand_scale))
                                    .cursor_pointer()
                                    .occlude()
                                    .role(Role::Link)
                                    .tab_index(0)
                                    .tab_stop(true)
                                    .aria_label("Sumi")
                                    .child(
                                        svg()
                                            .path(Icon::Sumi.path())
                                            .size(px(30. * brand_scale))
                                            .text_color(rgb(crate::theme::colors(cx).accent)),
                                    )
                                    .child(
                                        div()
                                            .w(px(90. * expanded * brand_scale))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .opacity(expanded)
                                            .mt(px(2. * brand_scale))
                                            .font_family("Poppins")
                                            .text_size(px(22. * brand_scale))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(crate::theme::colors(cx).accent))
                                            .child("Sumi"),
                                    )
                                    .on_hover(move |hovered, _, cx| {
                                        brand_hover_state.update(cx, |state, cx| {
                                            *state = *hovered;
                                            cx.notify();
                                        })
                                    })
                                    .on_click(move |_, window, cx| {
                                        let _ = brand_shell.update(cx, |shell, cx| {
                                            shell.navigate(
                                                crate::navigation::Route::Home,
                                                window,
                                                cx,
                                            )
                                        });
                                    }),
                            ),
                    )
                    .child(shell.header_controls(window.viewport_size().width.into(), window, cx))
            })
            .unwrap_or_else(|_| div())
    }
}

impl Shell {
    fn header_controls(&self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let menu_view = cx.entity().downgrade();
        let update_dialog = self.settings.read(cx).update_dialog.clone();
        let update_available = update_dialog.read(cx).available();
        let button = |id, label, glyph, size| {
            circle(id, label, glyph, 40., colors.ink)
                .glyph(size)
                .fill(0.05)
                .hover_fill(0.1)
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        crate::window_chrome::drag_region()
            .h(px(64.))
            .flex_shrink_0()
            .flex_1()
            .min_w_0()
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                button("back", "assets.back", Icon::ChevronLeft, 20.)
                    .disabled(!self.history.read(cx).can_back())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.change_history(History::back, window, cx);
                    })),
            )
            .child(
                button("forward", "assets.forward", Icon::ChevronRight, 20.)
                    .disabled(!self.history.read(cx).can_forward())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.change_history(History::forward, window, cx);
                    })),
            )
            .child(
                div()
                    .id("global-search")
                    .occlude()
                    .cursor_pointer()
                    .w(px(if compact_layout(width) { 160. } else { 240. }))
                    .h(px(40.))
                    .px(px(16.))
                    .rounded_full()
                    .bg(tint(crate::theme::colors(cx).ink, 0.03))
                    .border_1()
                    .border_color(tint(crate::theme::colors(cx).ink, 0.15))
                    .flex()
                    .items_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, window, cx| {
                            this.open_search(window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .gap(px(8.))
                    .hover(|el| {
                        el.bg(tint(crate::theme::colors(cx).ink, 0.1))
                            .border_color(tint(crate::theme::colors(cx).ink, 0.25))
                    })
                    .child(icon(Icon::Search, 16., crate::theme::colors(cx).muted).opacity(0.5))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(16.))
                            .line_height(px(24.))
                            .text_color(tint(crate::theme::colors(cx).muted, 0.4))
                            .child(crate::typography::label(crate::tr!(
                                "search.search_songs_artists_or_albums"
                            ))),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx))),
            )
            .when(update_available, |bar| {
                bar.child(
                    button(
                        "software-update",
                        "settings.update_dialog_title",
                        Icon::Download,
                        20.,
                    )
                    .on_click(move |_, window, cx| {
                        update_dialog.update(cx, |this, cx| this.open(window, cx));
                    }),
                )
            })
            .child(
                button(
                    "recognition",
                    "assets.music_recognition",
                    Icon::AudioLines,
                    20.,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_recognition(window, cx);
                })),
            )
            .child(div().flex_1().min_w(px(16.)))
            .child(
                self.account
                    .update(cx, |account, cx| account.trigger(window, cx)),
            )
            .child(
                button("settings", "assets.settings", Icon::Settings, 20.)
                    .dropdown_menu(move |menu, _, cx| {
                        use crate::preferences::ColorMode;
                        let (label, glyph, mode) =
                            match cx.global::<crate::preferences::Preferences>().color_mode {
                                ColorMode::Light => {
                                    (crate::tr!("settings.dark"), Icon::Moon, ColorMode::Dark)
                                }
                                ColorMode::Dark => (
                                    crate::tr!("settings.system"),
                                    Icon::Monitor,
                                    ColorMode::System,
                                ),
                                ColorMode::System => {
                                    (crate::tr!("settings.light"), Icon::Sun, ColorMode::Light)
                                }
                            };
                        let reload = menu_view.clone();
                        let settings = menu_view.clone();
                        menu.item(MenuItem::new(label).icon(glyph).on_click(move |_, _, cx| {
                            crate::preferences::change(cx, |p| p.color_mode = mode)
                        }))
                        .separator()
                        .item(
                            MenuItem::new(crate::tr!("shell.reload"))
                                .icon(Icon::Refresh)
                                .on_click(move |_, window, cx| {
                                    let _ = reload.update(cx, |this, cx| this.reload(window, cx));
                                }),
                        )
                        .item(
                            MenuItem::new(crate::tr!("shell.global_settings"))
                                .icon(Icon::Settings)
                                .on_click(move |_, window, cx| {
                                    let _ = settings.update(cx, |this, cx| {
                                        this.settings.update(cx, |view, cx| view.open(window, cx))
                                    });
                                }),
                        )
                    })
                    .anchor(Anchor::TopCenter),
            )
            .child(
                div()
                    .w(px(1.))
                    .h(px(16.))
                    .bg(tint(crate::theme::colors(cx).ink, 0.15)),
            )
            .child(
                button("minimize", "assets.minimize", Icon::Minus, 16.)
                    .on_click(|_, window, _| window.minimize_window()),
            )
            .child(
                button("maximize", "assets.maximize", Icon::Square, 16.).on_click(
                    |_, window, _| {
                        crate::window_chrome::toggle_maximize(window);
                    },
                ),
            )
            .child(
                button("close", "account.close", Icon::Close, 20.).on_click(|_, _, cx| {
                    cx.defer(|cx| {
                        crate::actions::dispatch(crate::actions::Action::RequestClose, cx)
                    });
                }),
            )
    }
}
