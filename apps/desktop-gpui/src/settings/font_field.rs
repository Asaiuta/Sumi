//! A virtual, searchable font-chain picker. Draft editing stays local to the
//! containing dialog, including manual entry and individual fallback removal.
use super::*;
use crate::assets::Icon;
use crate::{
    preferences::fonts::{format_chain, parse_chain},
    text_input::{FieldSurface, TextInput},
};
use gpui_kit::base::{
    Button, Popup, Select,
    actions::{Confirm, SelectDown, SelectUp},
    motion,
};
use std::sync::Arc;

pub(super) struct FontField {
    value: Entity<InputState>,
    query: Entity<InputState>,
    fonts: Arc<Vec<String>>,
    filtered: Vec<usize>,
    placeholder: &'static str,
    scale: f32,
    manual: bool,
    loading: bool,
    open: bool,
    active: usize,
    hovered: bool,
    clear_hovered: bool,
    trigger_bounds: crate::popup::TriggerBounds,
    background: u32,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}
impl FontField {
    fn width(&self) -> f32 {
        self.trigger_bounds.get().size.width.into()
    }

    pub fn new(placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let value = cx
            .new(|cx| crate::text_input::localized_state("settings.enter_a_font_name", window, cx));
        let query = cx.new(|cx| crate::text_input::localized_state("assets.search", window, cx));
        let subscriptions = vec![
            cx.subscribe(&value, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&query, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.filter(cx);
                }
            }),
        ];
        Self {
            value,
            query,
            fonts: Arc::default(),
            filtered: Vec::new(),
            placeholder,
            scale: 1.,
            manual: false,
            loading: false,
            open: false,
            active: 0,
            hovered: false,
            clear_hovered: false,
            trigger_bounds: Default::default(),
            background: 0,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }
    pub fn configure(
        &mut self,
        scale: f32,
        manual: bool,
        loading: bool,
        fonts: Arc<Vec<String>>,
        background: u32,
        cx: &mut Context<Self>,
    ) {
        let changed = self.background != background
            || self.scale != scale
            || self.manual != manual
            || self.loading != loading
            || !Arc::ptr_eq(&self.fonts, &fonts);
        if !Arc::ptr_eq(&self.fonts, &fonts) {
            self.fonts = fonts;
            self.filter(cx);
        }
        self.background = background;
        self.scale = scale;
        self.manual = manual;
        self.loading = loading;
        if changed {
            cx.notify();
        }
    }
    pub fn value(&self, cx: &App) -> String {
        self.value.read(cx).value().trim().to_owned()
    }
    pub fn set_value(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        self.value
            .update(cx, |input, cx| input.set_value(value, window, cx));
        cx.notify();
    }
    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().trim().to_lowercase();
        self.filtered = self
            .fonts
            .iter()
            .enumerate()
            .filter(|(_, font)| font.to_lowercase().contains(&query))
            .map(|(i, _)| i)
            .collect();
        self.active = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.focus.focus(window, cx);
        cx.notify();
    }
    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open && !self.loading;
        if self.open {
            self.query
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.filter(cx);
            let chain = parse_chain(&self.value(cx));
            if let Some(index) = self
                .filtered
                .iter()
                .position(|&i| chain.contains(&self.fonts[i]))
            {
                self.active = index;
                self.scroll.scroll_to_item(index, ScrollStrategy::Top);
            }
            self.query.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }
    fn toggle(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let mut chain = parse_chain(&self.value(cx));
        if let Some(index) = chain.iter().position(|font| *font == name) {
            chain.remove(index);
        } else {
            chain.push(name);
        }
        self.set_value(format_chain(&chain), window, cx);
    }
    fn navigate(&mut self, down: bool, cx: &mut Context<Self>) {
        if !self.filtered.is_empty() {
            let count = self.filtered.len();
            self.active = (self.active + if down { 1 } else { count - 1 }) % count;
            self.scroll
                .scroll_to_item(self.active, ScrollStrategy::Nearest);
            cx.notify();
        }
    }
    fn options(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let colors = crate::theme::colors(cx);
        let chain = parse_chain(&self.value(cx));
        range
            .map(|index| {
                let name = self.fonts[self.filtered[index]].clone();
                let checked = chain.contains(&name);
                let fill = motion::transition(
                    (ElementId::from(("font-option", index)), "fill"),
                    if self.active == index { 0.08 } else { 0. },
                    crate::controls::standard(200),
                    window,
                    cx,
                );
                div()
                    .id(("font-option-row", index))
                    .w(px(self.width() - 8. * self.scale))
                    .h(px(34. * self.scale))
                    .mx(px(4. * self.scale))
                    .pl(px(12. * self.scale))
                    .pr(px(32. * self.scale))
                    .relative()
                    .rounded(px(6. * self.scale))
                    .flex()
                    .items_center()
                    .gap(px(8. * self.scale))
                    .cursor_pointer()
                    .bg(tint(colors.ink, fill))
                    .text_size(px(14. * self.scale))
                    .font(font(name.clone()))
                    .text_color(rgb(if checked { colors.accent } else { colors.ink }))
                    .child(div().flex_1().truncate().child(name.clone()))
                    .when(checked, |el| {
                        el.child(
                            svg()
                                .path(Icon::Check.path())
                                .absolute()
                                .right(px(8. * self.scale))
                                .top(px(10. * self.scale))
                                .size(px(14. * self.scale)),
                        )
                    })
                    .on_hover(cx.listener(move |this, hovered, _, cx| {
                        if *hovered {
                            this.active = index;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.toggle(name.clone(), window, cx);
                            cx.stop_propagation();
                        }),
                    )
            })
            .collect()
    }
}
impl Render for FontField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = self.scale;
        let u = |v| px(v * scale);
        let colors = crate::theme::colors(cx);
        if self.manual {
            return crate::text_input::field(
                "font-manual",
                TextInput::new(&self.value).clearable(true),
                false,
                FieldSurface {
                    scale,
                    background: self.background,
                },
                window,
                cx,
            )
            .into_any_element();
        }
        let border = motion::transition(
            "font-border",
            if self.open {
                tint(colors.accent, 1.)
            } else {
                tint(
                    colors.ink,
                    if self.hovered && !self.loading {
                        0.5
                    } else {
                        0.2
                    },
                )
            },
            crate::controls::standard(250),
            window,
            cx,
        );
        let ring = motion::transition(
            "font-ring",
            if self.open { 0.25 } else { 0. },
            crate::controls::standard(250),
            window,
            cx,
        );
        let rotation = motion::transition(
            "font-chevron",
            if self.open { 0.5 } else { 0. },
            crate::controls::standard(200),
            window,
            cx,
        );
        let chain = parse_chain(&self.value(cx));
        let selected_count = chain.len();
        let mut labels = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_wrap()
            .gap(u(4.))
            .py(u(2.));
        if chain.is_empty() {
            labels = labels.child(div().text_color(tint(colors.muted, 0.4)).child(
                crate::typography::label(if self.loading {
                    crate::tr!("settings.loading_system_fonts")
                } else {
                    crate::i18n::text(self.placeholder)
                }),
            ));
        }
        for (index, name) in chain.into_iter().take(2).enumerate() {
            let remove = name.clone();
            labels = labels.child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(4.))
                    .h(u(20.))
                    .pl(u(6.))
                    .pr(u(2.))
                    .rounded(u(6.))
                    .bg(tint(colors.accent, 0.15))
                    .text_color(rgb(colors.accent))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(u(12.))
                    .child(name)
                    .child(
                        Button::new(("font-remove", index))
                            .size(u(14.))
                            .rounded_full()
                            .hover(|s| s.bg(tint(colors.ink, 0.08)))
                            .child(icon(Icon::Close, 10. * scale, colors.accent))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.toggle(remove.clone(), window, cx);
                                cx.stop_propagation();
                            })),
                    ),
            );
        }
        if selected_count > 2 {
            labels = labels.child(
                div()
                    .h(u(20.))
                    .px(u(6.))
                    .rounded(u(6.))
                    .bg(tint(colors.ink, 0.12))
                    .text_size(u(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("+{}", selected_count - 2)),
            );
        }
        let trigger = div()
            .id("font-trigger")
            .track_focus(&self.focus)
            .w_full()
            .min_h(u(34.))
            .px(u(8.))
            .py(u(4.))
            .rounded(u(8.))
            .border_1()
            .border_color(border)
            .bg(tint(colors.bright, 0.4))
            .cursor_pointer()
            .when(self.loading, |el| {
                el.opacity(0.5).cursor(CursorStyle::OperationNotAllowed)
            })
            .text_size(u(14.))
            .line_height(u(20.))
            .flex()
            .items_center()
            .gap(u(8.))
            .relative()
            .shadow(vec![BoxShadow {
                inset: false,
                color: tint(colors.accent, ring),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: u(2.),
            }])
            .on_hover(cx.listener(|this, hovered, _, cx| {
                this.hovered = *hovered;
                cx.notify();
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                this.set_open(!this.open, window, cx);
                cx.stop_propagation();
            }))
            .child(labels)
            .when(selected_count > 0 && !self.loading, |el| {
                let color = motion::transition(
                    "clear-color",
                    crate::controls::RgbTransition(if self.clear_hovered {
                        rgb(colors.ink)
                    } else {
                        tint(colors.muted, 0.5).into()
                    }),
                    crate::controls::standard(200),
                    window,
                    cx,
                )
                .0;
                el.child(
                    Button::new("font-clear")
                        .size(u(14.))
                        .cursor_pointer()
                        .child(
                            svg()
                                .path(Icon::Close.path())
                                .size(u(14.))
                                .text_color(color),
                        )
                        .on_hover(cx.listener(|this, hovered, _, cx| {
                            this.clear_hovered = *hovered;
                            cx.notify();
                        }))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_value(String::new(), window, cx);
                            cx.stop_propagation();
                        })),
                )
            })
            .child(
                svg()
                    .path(Icon::ChevronDown.path())
                    .size(u(14.))
                    .text_color(tint(colors.muted, 0.5))
                    .with_transformation(Transformation::rotate(percentage(rotation))),
            )
            .child(self.trigger_bounds.measure());
        let presence = Presence::new("font-options", self.open)
            .transition(crate::controls::reveal(self.open))
            .sample(window, cx);
        let mut popup = Popup::new("font-popup", trigger).offset(u(4.));
        if presence.should_render() {
            let count = self.filtered.len();
            let content = div()
                .id("font-options-content")
                .w(px(self.width()))
                .rounded(u(12.))
                .overflow_hidden()
                .bg(rgb(colors.bright))
                .shadow_lg()
                .occlude()
                .opacity(presence.progress)
                .relative()
                .top(u(-4. * (1. - presence.progress)))
                .track_focus(&self.query.focus_handle(cx))
                .key_context("Select")
                .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                    this.close(window, cx);
                    cx.stop_propagation();
                }))
                .on_action(cx.listener(|this, _: &SelectDown, _, cx| {
                    this.navigate(true, cx);
                    cx.stop_propagation();
                }))
                .on_action(cx.listener(|this, _: &SelectUp, _, cx| {
                    this.navigate(false, cx);
                    cx.stop_propagation();
                }))
                .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                    if let Some(&i) = this.filtered.get(this.active) {
                        this.toggle(this.fonts[i].clone(), window, cx);
                    }
                    cx.stop_propagation();
                }))
                .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if !this.trigger_bounds.contains(event.position) {
                        this.close(window, cx);
                    }
                }))
                .child(
                    div()
                        .h(u(36.))
                        .px(u(12.))
                        .border_b_1()
                        .border_color(tint(colors.ink, 0.08))
                        .child(Styled::h(
                            TextInput::new(&self.query)
                                .appearance(false)
                                .focus_bordered(false)
                                .px_0()
                                .prefix(icon(Icon::Search, 14. * scale, colors.muted).opacity(0.5)),
                            u(36.),
                        )),
                )
                .when(count > 0, |el| {
                    el.child(
                        div()
                            .relative()
                            .py(u(4.))
                            .child(
                                uniform_list("font-list", count, cx.processor(Self::options))
                                    .h(u((count as f32 * 34.).min(232.)))
                                    .track_scroll(&self.scroll),
                            )
                            .child(crate::controls::scrollbar(
                                "settings-font-options-scrollbar",
                                &self.scroll,
                                colors.ink,
                            )),
                    )
                })
                .when(count == 0, |el| {
                    el.child(
                        div()
                            .py(u(16.))
                            .text_center()
                            .text_color(tint(colors.muted, 0.6))
                            .child(crate::tr!("library.no_data")),
                    )
                });
            popup = popup.content(content);
        }
        let owner = cx.entity().downgrade();
        Select::new("font-chain")
            .open(self.open)
            .disabled(self.loading)
            .focus_handle(&self.focus)
            .content_focus_handle(&self.query.focus_handle(cx))
            .accessibility_label(crate::i18n::text(self.placeholder))
            .accessibility_value(self.value(cx))
            .on_open_change(move |open, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.set_open(open, window, cx);
                });
            })
            .child(popup)
            .into_any_element()
    }
}
