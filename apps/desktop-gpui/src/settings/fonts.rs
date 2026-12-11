//! Font configuration is a draft: Save publishes one preference change; Cancel
//! discards all edits. Enumerating installed fonts runs outside the UI thread.
use super::*;
use crate::assets::Icon;
use crate::{
    controls::ActionButton,
    modal::{FocusRestore, Presentation},
    preferences::fonts::FontPreferences,
};
use gpui_kit::component::{ActiveTheme, ThemeMode};
use std::sync::Arc;

// Each editor owns its persisted field, label and group; no parallel positional tables.
struct Field {
    label: &'static str,
    placeholder: &'static str,
    group: Option<&'static str>,
    value: fn(&mut FontPreferences) -> &mut String,
}
fn fields() -> impl Iterator<Item = Field> {
    [
        Field {
            label: "settings.application_font",
            placeholder: "settings.system_default",
            group: Some("settings.general"),
            value: |p| &mut p.global,
        },
        Field {
            label: "settings.lyric_font",
            placeholder: "settings.follow_global",
            group: Some("settings.lyric_font"),
            value: |p| &mut p.lyric,
        },
        Field {
            label: "settings.chinese_lyric_font",
            placeholder: "settings.follow_lyric",
            group: None,
            value: |p| &mut p.chinese,
        },
        Field {
            label: "settings.japanese_lyric_font",
            placeholder: "settings.follow_lyric",
            group: None,
            value: |p| &mut p.japanese,
        },
        Field {
            label: "settings.korean_lyric_font",
            placeholder: "settings.follow_lyric",
            group: None,
            value: |p| &mut p.korean,
        },
        Field {
            label: "settings.english_latin_lyric_font",
            placeholder: "settings.follow_lyric",
            group: None,
            value: |p| &mut p.latin,
        },
        Field {
            label: "settings.desktop_lyric_font",
            placeholder: "settings.follow_global",
            group: Some("settings.external_lyric_windows"),
            value: |p| &mut p.desktop_lyric,
        },
        Field {
            label: "settings.option_island_font",
            placeholder: "settings.follow_global",
            group: Some("settings.external_lyric_windows"),
            value: |p| &mut p.dynamic_island,
        },
        #[cfg(windows)]
        Field {
            label: "settings.option_taskbar_font",
            placeholder: "settings.follow_global",
            group: Some("settings.external_lyric_windows"),
            value: |p| &mut p.taskbar_lyric,
        },
    ]
    .into_iter()
}

pub(super) struct FontDialog {
    open: bool,
    manual: bool,
    focus: FocusHandle,
    restore: FocusRestore,
    scroll: ScrollHandle,
    fields: Vec<(Field, Entity<super::font_field::FontField>)>,
    fonts: Arc<Vec<String>>,
    loading: Option<Task<()>>,
}
impl FontDialog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let fields = fields()
            .into_iter()
            .map(|field| {
                let editor =
                    cx.new(|cx| super::font_field::FontField::new(field.placeholder, window, cx));
                (field, editor)
            })
            .collect();
        Self {
            open: false,
            manual: false,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            scroll: ScrollHandle::new(),
            fields,
            fonts: Arc::default(),
            loading: None,
        }
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore.capture(window, cx);
        let mut fonts = cx.global::<Preferences>().fonts.clone();
        for (binding, field) in &self.fields {
            let value = std::mem::take((binding.value)(&mut fonts));
            field.update(cx, |field, cx| field.set_value(value, window, cx));
        }
        self.open = true;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.focus.focus(window, cx);
        if self.fonts.is_empty() && self.loading.is_none() {
            let system = cx.text_system().clone();
            self.loading = Some(cx.spawn(async move |this, cx| {
                let fonts = cx
                    .background_executor()
                    .spawn(async move {
                        let mut fonts = system.all_font_names();
                        fonts.retain(|name| !name.starts_with('@'));
                        fonts.sort_by_key(|name| name.to_lowercase());
                        fonts.dedup();
                        Arc::new(fonts)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.fonts = fonts;
                    this.loading = None;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }
    fn close(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        if save {
            let mut fonts = FontPreferences::default();
            for (binding, field) in &self.fields {
                *(binding.value)(&mut fonts) = field.read(cx).value(cx);
            }
            preferences::change(cx, |p| p.fonts = fonts);
        }
        self.open = false;
        self.restore.restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }
}
impl Render for FontDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("font-dialog", self.open, window, cx);
        if !p.visible {
            return div().absolute();
        }
        let colors = crate::theme::colors(cx);
        let card_background = if cx.theme().mode == ThemeMode::Dark {
            rgb(colors.surface).blend(tint(colors.ink, 0.05).into())
        } else {
            rgb(colors.panel)
        };
        let card = || {
            div()
                .rounded(p.unit(8.))
                .border_1()
                .border_color(tint(colors.accent, 0.2))
                .bg(card_background)
                .px(p.unit(16.))
                .py(p.unit(12.))
        };
        let owner = cx.entity().downgrade();
        let mut content = div()
            .id("font-settings-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .pl(p.unit(20.))
            .pr(p.unit(26.))
            .flex()
            .flex_col()
            .gap(p.unit(12.))
            .child(
                card()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(p.unit(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(p.unit(16.)).line_height(p.unit(24.)).child(
                                crate::typography::label(crate::tr!("settings.input_method")),
                            ))
                            .child(
                                div()
                                    .mt(p.unit(2.))
                                    .text_color(tint(colors.muted, 0.7))
                                    .child(crate::typography::label(crate::tr!(
                                        "settings.all_fields_below_use_this_method"
                                    ))),
                            ),
                    )
                    .child(
                        div().w(p.unit(240.)).flex_shrink_0().child(
                            crate::select_field::SelectField::new(
                                "font-entry-mode",
                                crate::tr!("settings.input_method"),
                                &[
                                    crate::tr!("settings.manual_pick"),
                                    crate::tr!("settings.custom_font"),
                                ],
                                usize::from(self.manual),
                            )
                            .scaled(p.scale)
                            .width(240.)
                            .on_change(move |index, _, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    this.manual = index == 1;
                                    cx.notify();
                                });
                            }),
                        ),
                    ),
            );
        let mut groups = Vec::new();
        let mut group = None;
        for (binding, field) in &self.fields {
            let label = binding.label;
            field.update(cx, |field, cx| {
                field.configure(
                    p.scale,
                    self.manual,
                    self.loading.is_some(),
                    self.fonts.clone(),
                    u32::from(card_background) >> 8,
                    cx,
                )
            });
            if let Some(title) = binding.group {
                if let Some(previous) = group.take() {
                    groups.push(previous);
                }
                group = Some(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap(p.unit(10.))
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(p.unit(4.))
                                .flex()
                                .items_center()
                                .gap(p.unit(8.))
                                .child(
                                    div()
                                        .w(p.unit(4.))
                                        .h(p.unit(16.))
                                        .rounded_full()
                                        .bg(rgb(colors.accent)),
                                )
                                .child(
                                    div()
                                        .text_size(p.unit(16.))
                                        .line_height(p.unit(24.))
                                        .font_weight(FontWeight::BOLD)
                                        .child(crate::typography::label(crate::i18n::text(title))),
                                ),
                        ),
                );
            }
            let reset = field.clone();
            let empty = field.read(cx).value(cx).is_empty();
            group = Some(
                group
                    .take()
                    .expect("font groups start with a heading")
                    .child(
                        card()
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .gap(p.unit(10.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(p.unit(12.))
                                    .h(p.unit(32.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_size(p.unit(16.))
                                            .line_height(p.unit(24.))
                                            .child(crate::typography::label(crate::i18n::text(
                                                label,
                                            ))),
                                    )
                                    .child(
                                        crate::theme::circle(
                                            ("font-reset", field.entity_id()),
                                            "assets.reset",
                                            Icon::RotateCcw,
                                            32.,
                                            colors.ink,
                                        )
                                        .glyph(16.)
                                        .scaled(p.scale)
                                        .disabled(empty)
                                        .on_click(
                                            move |_, window, cx| {
                                                reset.update(cx, |field, cx| {
                                                    field.set_value(String::new(), window, cx)
                                                })
                                            },
                                        ),
                                    ),
                            )
                            .child(field.clone()),
                    ),
            );
        }
        groups.extend(group);
        content = content.children(groups);
        let view = cx.entity().downgrade();
        div().absolute().child(
            p.dialog(cx)
                .focus_handle(self.focus.clone())
                .request_close(move |save, window, cx| {
                    let _ = view.update(cx, |this, cx| this.close(save, window, cx));
                })
                .popup(
                    p.frame(crate::tr!("settings.font_settings"), 620., false, window, cx)
                        .h(p.unit(f32::from(window.viewport_size().height) * 0.85))
                        .child(
                            div()
                                .px(p.unit(20.))
                                .mt(p.unit(-8.))
                                .pb(p.unit(12.))
                                .text_size(p.unit(12.))
                                .line_height(p.unit(16.))
                                .text_color(tint(colors.ink, 0.5))
                                .child(crate::typography::label(
                                    crate::tr!("settings.configure_fonts_for_the_app_lyrics_and_external_lyric_windows"),
                                )),
                        )
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .child(content)
                                .child(crate::controls::scrollbar(
                                    "settings-fonts-scrollbar",
                                    &self.scroll,
                                    colors.ink,
                                )),
                        )
                        .child(
                            p.footer().child(p.cancel(false)).child(
                                ActionButton::labeled("font-save", crate::tr!("media_sources.save"), 36.)
                                    .primary()
                                    .scaled(p.scale)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close(true, window, cx)
                                    })),
                            ),
                        ),
                ),
        )
    }
}
