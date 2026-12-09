use super::*;
use crate::{
    assets::Icon,
    controls::ActionButton,
    modal::{FocusRestore, Presentation},
    preferences::Preferences,
    text_input::{FieldSurface, TextInput, field, localized_state},
    typography::label,
};
use sumi_application::application::{
    assets::{LyricProvider, LyricResolutionOptions},
    lyrics::OnlineLyricFormat,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Page {
    Sources,
    Formats,
    AmllServer,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Sources => "settings.option_lyric_source_order",
            Self::Formats => "settings.option_lyric_format_order",
            Self::AmllServer => "settings.option_amll_db_server",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Sources => "settings.lyric_source_order_help",
            Self::Formats => "settings.lyric_format_order_help",
            Self::AmllServer => "settings.amll_server_description",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Sources => 0,
            Self::Formats => 1,
            Self::AmllServer => 2,
        }
    }

    fn tab_label(self) -> &'static str {
        match self {
            Self::Sources => "settings.lyric_sources_tab",
            Self::Formats => "settings.lyric_formats_tab",
            Self::AmllServer => "settings.lyric_amll_tab",
        }
    }
}

pub(super) struct Dialog {
    open: bool,
    page: Page,
    draft: LyricResolutionOptions,
    server: Entity<InputState>,
    focus: FocusHandle,
    restore: FocusRestore,
    scroll: ScrollHandle,
    error: Option<String>,
}

impl Dialog {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            open: false,
            page: Page::Sources,
            draft: LyricResolutionOptions::default(),
            server: cx.new(|cx| localized_state("settings.amll_server_placeholder", window, cx)),
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            scroll: ScrollHandle::new(),
            error: None,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn open(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.restore.capture(window, cx);
        self.page = page;
        self.draft = cx.global::<Preferences>().lyric_resolution.clone();
        self.draft.normalize();
        self.error = None;
        self.server.update(cx, |state, cx| {
            state.set_value(&self.draft.amll_db_server, window, cx)
        });
        self.open = true;
        self.focus.focus(window, cx);
        if page == Page::AmllServer {
            self.server.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.error = None;
        self.restore.restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }

    fn move_item(&mut self, index: usize, delta: isize, cx: &mut Context<Self>) {
        let changed = match self.page {
            Page::Sources => move_in_order(&mut self.draft.source_order, index, delta),
            Page::Formats => move_in_order(&mut self.draft.format_order, index, delta),
            Page::AmllServer => false,
        };
        if changed {
            cx.notify();
        }
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.page {
            Page::Sources => self.draft.source_order = LyricProvider::ALL.to_vec(),
            Page::Formats => self.draft.format_order = OnlineLyricFormat::default_order(),
            Page::AmllServer => {
                self.draft.amll_db_server.clear();
                self.server
                    .update(cx, |state, cx| state.set_value("", window, cx));
            }
        }
        self.error = None;
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.amll_db_server = self.server.read(cx).value().trim().to_owned();
        if let Err(error) = self.draft.validate_amll_server() {
            self.error = Some(error);
            cx.notify();
            return;
        }
        self.draft.normalize();
        let draft = self.draft.clone();
        preferences::change(cx, |prefs| prefs.lyric_resolution = draft);
        self.close(window, cx);
    }

    fn ordered_row(
        &self,
        index: usize,
        name: impl Into<SharedString>,
        length: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = Presentation::sample("lyric-resolution-order-row", self.open, window, cx);
        let colors = crate::theme::colors(cx);
        let up = ActionButton::labeled(
            ("lyric-order-up", index),
            crate::tr!("settings.order_move_up"),
            30.,
        )
        .scaled(p.scale)
        .disabled(index == 0)
        .on_click(cx.listener(move |this, _, _, cx| this.move_item(index, -1, cx)));
        let down = ActionButton::labeled(
            ("lyric-order-down", index),
            crate::tr!("settings.order_move_down"),
            30.,
        )
        .scaled(p.scale)
        .disabled(index + 1 >= length)
        .on_click(cx.listener(move |this, _, _, cx| this.move_item(index, 1, cx)));
        div()
            .flex()
            .items_center()
            .gap(p.unit(10.))
            .rounded(p.unit(8.))
            .bg(tint(colors.ink, 0.04))
            .px(p.unit(12.))
            .py(p.unit(6.))
            .child(
                div()
                    .w(p.unit(24.))
                    .text_color(tint(colors.muted, 0.65))
                    .child(format!("{}.", index + 1)),
            )
            .child(div().flex_1().min_w_0().child(label(name)))
            .child(up)
            .child(down)
    }
}

fn move_in_order<T>(values: &mut [T], index: usize, delta: isize) -> bool {
    let Some(next) = index
        .checked_add_signed(delta)
        .filter(|next| *next < values.len())
    else {
        return false;
    };
    values.swap(index, next);
    true
}

impl Render for Dialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("lyric-resolution-dialog", self.open, window, cx);
        if !p.visible {
            return div().absolute();
        }
        let colors = crate::theme::colors(cx);
        let tabs = [Page::Sources, Page::Formats, Page::AmllServer].map(|page| {
            let text = crate::i18n::text(page.tab_label());
            ActionButton::labeled(("lyric-resolution-tab", page.index()), text.as_ref(), 32.)
                .scaled(p.scale)
                .tonal(colors.accent)
                .fill(if self.page == page { 0.12 } else { 0. })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.page = page;
                    this.error = None;
                    if page == Page::AmllServer {
                        this.server.read(cx).focus_handle(cx).focus(window, cx);
                    }
                    cx.notify();
                }))
        });
        let body = match self.page {
            Page::Sources => {
                let length = self.draft.source_order.len();
                div()
                    .id("lyric-source-order")
                    .max_h(window.viewport_size().height * 0.45)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .gap(p.unit(6.))
                    .children(self.draft.source_order.iter().copied().enumerate().map(
                        |(index, provider)| {
                            self.ordered_row(
                                index,
                                crate::i18n::text(provider.label_key()),
                                length,
                                window,
                                cx,
                            )
                        },
                    ))
                    .into_any_element()
            }
            Page::Formats => {
                let length = self.draft.format_order.len();
                div()
                    .id("lyric-format-order")
                    .max_h(window.viewport_size().height * 0.45)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .gap(p.unit(6.))
                    .children(self.draft.format_order.iter().copied().enumerate().map(
                        |(index, format)| {
                            self.ordered_row(
                                index,
                                format!("{format:?}").to_uppercase(),
                                length,
                                window,
                                cx,
                            )
                        },
                    ))
                    .into_any_element()
            }
            Page::AmllServer => {
                let warning = div()
                    .rounded(p.unit(8.))
                    .bg(tint(crate::theme::tokens::WARNING, 0.12))
                    .px(p.unit(12.))
                    .py(p.unit(10.))
                    .text_color(rgb(crate::theme::tokens::WARNING_INK))
                    .child(label(crate::tr!("settings.amll_server_warning")));
                let input = field(
                    "amll-server-input",
                    TextInput::new(&self.server),
                    !self.open,
                    FieldSurface {
                        scale: p.scale,
                        background: colors.surface,
                    },
                    window,
                    cx,
                );
                div()
                    .flex()
                    .flex_col()
                    .gap(p.unit(12.))
                    .child(warning)
                    .child(label(crate::tr!("settings.amll_server_hint")))
                    .child(input)
                    .into_any_element()
            }
        };
        let mut footer = div()
            .flex()
            .items_center()
            .gap(p.unit(8.))
            .child(
                ActionButton::labeled(
                    "reset-lyric-resolution",
                    crate::tr!("settings.order_reset"),
                    34.,
                )
                .icon(Icon::RotateCcw)
                .scaled(p.scale)
                .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx))),
            )
            .child(div().flex_1());
        if let Some(error) = self.error.as_ref() {
            footer = footer.child(
                div()
                    .flex_1()
                    .text_size(p.unit(12.))
                    .text_color(rgb(crate::theme::tokens::ERROR))
                    .child(error.clone()),
            );
        }
        footer = footer
            .child(
                ActionButton::labeled("cancel-lyric-resolution", crate::tr!("account.cancel"), 34.)
                    .scaled(p.scale)
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .child(
                ActionButton::labeled(
                    "save-lyric-resolution",
                    crate::tr!("media_sources.save"),
                    34.,
                )
                .primary()
                .scaled(p.scale)
                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );
        let content = div()
            .px(p.unit(20.))
            .pb(p.unit(16.))
            .flex()
            .flex_col()
            .gap(p.unit(12.))
            .child(div().flex().gap(p.unit(6.)).children(tabs))
            .child(label(crate::i18n::text(self.page.description())))
            .child(body)
            .child(footer);
        let view = cx.entity().downgrade();
        div().absolute().child(
            p.dialog(cx)
                .layer(1, self.open)
                .focus_handle(self.focus.clone())
                .on_ok(|_, _, _| false)
                .request_close(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.close(window, cx));
                })
                .popup(
                    p.frame_with_description(
                        crate::i18n::text(self.page.title()),
                        None,
                        560.,
                        false,
                        window,
                        cx,
                    )
                    .child(content),
                ),
        )
    }
}
