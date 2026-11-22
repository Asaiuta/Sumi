//! Window controls must paint every frame: GPUI 0.3.12 does not replay their
//! native hitboxes when a cached view is reused. Shell keeps navigation ownership.
use super::*;
use crate::menu::{DropdownMenu, MenuItem};
use gpui_kit::component::Icon;

pub struct WindowHeader {
    shell: WeakEntity<Shell>,
}
impl WindowHeader {
    pub fn new(shell: WeakEntity<Shell>) -> Self {
        Self { shell }
    }
}
impl Render for WindowHeader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::HEADER);
        self.shell
            .update(cx, |shell, cx| {
                let expanded = shell
                    .sidebar
                    .update(cx, |sidebar, cx| sidebar.expansion(window, cx));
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
                            .gap(px(8. * expanded))
                            .child(
                                svg()
                                    .path("icons/next/brand.svg")
                                    .size(px(30.))
                                    .text_color(rgb(crate::theme::colors(cx).accent)),
                            )
                            .child(
                                div()
                                    .w(px(90. * expanded))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .opacity(expanded)
                                    .mt(px(2.))
                                    .font_family("Poppins")
                                    .text_size(px(22.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(crate::theme::colors(cx).accent))
                                    .child("SPlayer"),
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
        let button = |id, label, glyph| {
            circle(id, label, 40., colors.ink)
                .glyph(glyph)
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
                button("back", "assets.back", 20.)
                    .disabled(!self.history.can_back())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.history.back() {
                            this.apply_route(window, cx);
                        }
                    })),
            )
            .child(
                button("forward", "assets.forward", 20.)
                    .disabled(!self.history.can_forward())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.history.forward() {
                            this.apply_route(window, cx);
                        }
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
                    .gap(px(8.))
                    .hover(|el| {
                        el.bg(tint(crate::theme::colors(cx).ink, 0.1))
                            .border_color(tint(crate::theme::colors(cx).ink, 0.25))
                    })
                    .child(icon("assets.search", 16., crate::theme::colors(cx).muted).opacity(0.5))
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
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.search.update(cx, |search, cx| search.open(window, cx))
                    })),
            )
            .child(
                button("recognition", "assets.music_recognition", 20.).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.open_recognition(window, cx);
                    },
                )),
            )
            .child(div().flex_1().min_w(px(16.)))
            .child(
                self.account
                    .update(cx, |account, cx| account.trigger(window, cx)),
            )
            .child(
                button("settings", "assets.settings", 20.)
                    .dropdown_menu(move |menu, _, cx| {
                        use crate::preferences::ColorMode;
                        let (label, glyph, mode) =
                            match cx.global::<crate::preferences::Preferences>().color_mode {
                                ColorMode::Light => (
                                    crate::tr!("settings.dark"),
                                    "icons/next/moon.svg",
                                    ColorMode::Dark,
                                ),
                                ColorMode::Dark => (
                                    crate::tr!("settings.system"),
                                    "icons/next/monitor.svg",
                                    ColorMode::System,
                                ),
                                ColorMode::System => (
                                    crate::tr!("settings.light"),
                                    "icons/next/sun.svg",
                                    ColorMode::Light,
                                ),
                            };
                        let reload = menu_view.clone();
                        let settings = menu_view.clone();
                        menu.item(
                            MenuItem::new(label)
                                .icon(Icon::empty().path(glyph))
                                .on_click(move |_, _, cx| {
                                    crate::preferences::change(cx, |p| p.color_mode = mode)
                                }),
                        )
                        .item(
                            MenuItem::new(crate::tr!("shell.interface_zoom"))
                                .icon(Icon::empty().path("icons/next/scaling.svg"))
                                .disabled(true),
                        )
                        .separator()
                        .item(
                            MenuItem::new(crate::tr!("shell.reload"))
                                .icon(Icon::empty().path("icons/next/refresh.svg"))
                                .on_click(move |_, window, cx| {
                                    let _ = reload.update(cx, |this, cx| this.reload(window, cx));
                                }),
                        )
                        .item(
                            MenuItem::new(crate::tr!("shell.developer_tools"))
                                .icon(Icon::empty().path("icons/next/terminal.svg"))
                                .on_click(|_, window, cx| window.toggle_inspector(cx)),
                        )
                        .item(
                            MenuItem::new(crate::tr!("shell.global_settings"))
                                .icon(Icon::empty().path("icons/next/settings.svg"))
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
                button("minimize", "assets.minimize", 16.)
                    .on_click(|_, window, _| window.minimize_window()),
            )
            .child(
                button("maximize", "assets.maximize", 16.).on_click(|_, window, _| {
                    crate::window_chrome::toggle_maximize(window);
                }),
            )
            .child(button("close", "account.close", 20.).on_click(|_, _, cx| {
                cx.defer(|cx| crate::actions::dispatch(crate::actions::Action::RequestClose, cx));
            }))
    }
}
