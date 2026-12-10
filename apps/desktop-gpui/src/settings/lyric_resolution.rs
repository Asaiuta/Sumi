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
            Self::Sources => "settings.lyric_source_order_hint",
            Self::Formats => "settings.lyric_format_order_hint",
            Self::AmllServer => "settings.amll_server_description",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OrderedItem {
    Source(LyricProvider),
    Format(OnlineLyricFormat),
}

#[derive(Clone)]
struct OrderDrag {
    owner: EntityId,
    page: Page,
    item: OrderedItem,
    label: String,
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
        self.scroll = ScrollHandle::new();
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
        item: OrderedItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = Presentation::sample("lyric-resolution-order-row", self.open, window, cx);
        let colors = crate::theme::colors(cx);
        let (page, name) = match item {
            OrderedItem::Source(provider) => {
                let name = match provider {
                    LyricProvider::Ncm => "NCM",
                    LyricProvider::Qq => "QM",
                    LyricProvider::Kugou => "KG",
                };
                (Page::Sources, name.to_owned())
            }
            OrderedItem::Format(format) => (Page::Formats, format!("{format:?}").to_uppercase()),
        };
        let owner = cx.entity().downgrade();
        let owner_id = owner.entity_id();
        let accent = colors.accent;
        let handle = div()
            .id(("lyric-order-handle", index))
            .w(p.unit(16.))
            .h(p.unit(24.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .cursor_grab()
            .child(
                crate::assets::icon(Icon::GripVertical, 16. * p.scale, colors.muted).opacity(0.4),
            )
            .on_drag(
                OrderDrag {
                    owner: owner_id,
                    page,
                    item,
                    label: name.clone(),
                },
                |drag, _, _, cx| {
                    cx.stop_propagation();
                    cx.new(|_| crate::list_drag::Preview(drag.label.clone(), FontWeight::NORMAL))
                },
            );
        super::setting_card(p.scale, cx)
            .id(("lyric-order-row", index))
            .border_color(tint(colors.ink, 0.18))
            .flex()
            .items_center()
            .gap(p.unit(12.))
            .px(p.unit(16.))
            .py(p.unit(10.))
            .child(
                div()
                    .w(p.unit(20.))
                    .text_center()
                    .text_size(p.unit(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tint(colors.muted, 0.65))
                    .child(format!("{}", index + 1)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(p.unit(14.))
                    .child(label(name)),
            )
            .child(handle)
            .can_drop(move |drag, _, _| {
                drag.downcast_ref::<OrderDrag>()
                    .is_some_and(|drag| drag.owner == owner_id && drag.page == page)
            })
            .drag_over::<OrderDrag>(move |style, drag, _, _| {
                if drag.owner == owner_id && drag.page == page {
                    style.bg(tint(accent, 0.12))
                } else {
                    style
                }
            })
            .on_drop(move |drag: &OrderDrag, _, cx| {
                if drag.owner != owner_id || drag.page != page {
                    return;
                }
                let _ = owner.update(cx, |this, cx| {
                    if this.open && this.page == page && this.drop_item(drag.item, index) {
                        cx.notify();
                    }
                });
            })
    }

    fn drop_item(&mut self, item: OrderedItem, target: usize) -> bool {
        match (self.page, item) {
            (Page::Sources, OrderedItem::Source(provider)) => {
                reorder_at(&mut self.draft.source_order, provider, target)
            }
            (Page::Formats, OrderedItem::Format(format)) => {
                reorder_at(&mut self.draft.format_order, format, target)
            }
            _ => false,
        }
    }
}

fn reorder_at<T: Copy + PartialEq>(values: &mut Vec<T>, item: T, target: usize) -> bool {
    let Some(source) = values.iter().position(|value| *value == item) else {
        return false;
    };
    if source == target || target >= values.len() {
        return false;
    }
    let item = values.remove(source);
    values.insert(target, item);
    true
}

impl Render for Dialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("lyric-resolution-dialog", self.open, window, cx);
        if !p.visible {
            return div().absolute();
        }
        let colors = crate::theme::colors(cx);
        let width = match self.page {
            Page::Sources | Page::Formats => 420.,
            Page::AmllServer => 560.,
        };
        let body = match self.page {
            Page::Sources => div()
                .id("lyric-source-order")
                .max_h(window.viewport_size().height * 0.45)
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .flex()
                .flex_col()
                .gap(p.unit(10.))
                .children(self.draft.source_order.iter().copied().enumerate().map(
                    |(index, provider)| {
                        self.ordered_row(index, OrderedItem::Source(provider), window, cx)
                    },
                ))
                .into_any_element(),
            Page::Formats => div()
                .id("lyric-format-order")
                .max_h(window.viewport_size().height * 0.45)
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .flex()
                .flex_col()
                .gap(p.unit(10.))
                .children(self.draft.format_order.iter().copied().enumerate().map(
                    |(index, format)| {
                        self.ordered_row(index, OrderedItem::Format(format), window, cx)
                    },
                ))
                .into_any_element(),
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
        let mut footer = div().flex().items_center().justify_end().gap(p.unit(8.));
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
                ActionButton::labeled(
                    "reset-lyric-resolution",
                    crate::tr!("settings.order_reset"),
                    34.,
                )
                .scaled(p.scale)
                .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx))),
            )
            .child(
                ActionButton::labeled("cancel-lyric-resolution", crate::tr!("account.cancel"), 34.)
                    .scaled(p.scale)
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .child(
                ActionButton::labeled("save-lyric-resolution", crate::tr!("close.confirm"), 34.)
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
            .child(body)
            .child(footer);
        let description = matches!(self.page, Page::Sources | Page::Formats).then(|| {
            crate::i18n::text(self.page.description())
                .to_string()
                .into()
        });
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
                        description,
                        width,
                        false,
                        window,
                        cx,
                    )
                    .child(content),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::reorder_at;

    #[test]
    fn dropping_an_ordered_item_moves_it_to_the_target_row() {
        let mut values = vec!["ncm", "qq", "kugou"];
        assert!(reorder_at(&mut values, "ncm", 2));
        assert_eq!(values, ["qq", "kugou", "ncm"]);

        assert!(reorder_at(&mut values, "kugou", 0));
        assert_eq!(values, ["kugou", "qq", "ncm"]);

        assert!(!reorder_at(&mut values, "missing", 1));
        assert!(!reorder_at(&mut values, "kugou", 3));
    }
}
