//! Font configuration is a draft: Save publishes one preference change; Cancel
//! discards all edits. Enumerating installed fonts runs outside the UI thread.
use super::*;
use crate::{controls::ActionButton, modal::Presentation, preferences::fonts::FontPreferences};
use gpui_kit::component::{ActiveTheme, ThemeMode};
use std::sync::Arc;

fn fields() -> [(&'static str, &'static str); 9] {
    [
        ("settings.application_font", "settings.system_default"),
        ("settings.lyric_font", "settings.follow_global"),
        ("settings.chinese_lyric_font", "settings.follow_lyric"),
        ("settings.japanese_lyric_font", "settings.follow_lyric"),
        ("settings.korean_lyric_font", "settings.follow_lyric"),
        ("settings.english_latin_lyric_font", "settings.follow_lyric"),
        ("settings.desktop_lyric_font", "settings.follow_global"),
        ("settings.taskbar_lyric_font", "settings.follow_global"),
        ("settings.island_lyric_font", "settings.follow_global"),
    ]
}

pub(super) struct FontDialog {
    open: bool,
    manual: bool,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    scroll: ScrollHandle,
    fields: Vec<Entity<super::font_field::FontField>>,
    fonts: Arc<Vec<String>>,
    loading: Option<Task<()>>,
}
impl FontDialog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let fields = fields()
            .into_iter()
            .map(|(_, placeholder)| {
                cx.new(|cx| super::font_field::FontField::new(placeholder, window, cx))
            })
            .collect();
        Self {
            open: false,
            manual: false,
            focus: cx.focus_handle(),
            restore: None,
            scroll: ScrollHandle::new(),
            fields,
            fonts: Arc::default(),
            loading: None,
        }
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore = window.focused(cx);
        let fonts = cx.global::<Preferences>().fonts.clone();
        let values = [
            fonts.global,
            fonts.lyric,
            fonts.chinese,
            fonts.japanese,
            fonts.korean,
            fonts.latin,
            fonts.desktop_lyric,
            fonts.taskbar_lyric,
            fonts.dynamic_island,
        ];
        for (field, value) in self.fields.iter().zip(values) {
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
            let mut values = self.fields.iter().map(|field| field.read(cx).value(cx));
            let fonts = FontPreferences {
                global: values.next().unwrap_or_default(),
                lyric: values.next().unwrap_or_default(),
                chinese: values.next().unwrap_or_default(),
                japanese: values.next().unwrap_or_default(),
                korean: values.next().unwrap_or_default(),
                latin: values.next().unwrap_or_default(),
                desktop_lyric: values.next().unwrap_or_default(),
                taskbar_lyric: values.next().unwrap_or_default(),
                dynamic_island: values.next().unwrap_or_default(),
            };
            preferences::change(cx, |p| p.fonts = fonts);
        }
        self.open = false;
        if let Some(focus) = self.restore.take() {
            focus.focus(window, cx);
        }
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
        let mut group = div();
        for (index, ((label, _), field)) in fields().into_iter().zip(&self.fields).enumerate() {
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
            if matches!(index, 0 | 1 | 6) {
                if index > 0 {
                    groups.push(group);
                }
                group = div()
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
                                    .child(crate::typography::label(if index == 0 {
                                        crate::tr!("settings.general")
                                    } else if index == 1 {
                                        crate::tr!("settings.lyric_font")
                                    } else {
                                        crate::tr!("settings.external_lyric_windows")
                                    })),
                            ),
                    );
            }
            let reset = field.clone();
            let empty = field.read(cx).value(cx).is_empty();
            group = group.child(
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
                                    .child(crate::typography::label(crate::i18n::text(label))),
                            )
                            .child(
                                crate::theme::circle(
                                    ("font-reset", index),
                                    "assets.reset",
                                    32.,
                                    colors.ink,
                                )
                                .glyph(16.)
                                .scaled(p.scale)
                                .disabled(empty)
                                .on_click(move |_, window, cx| {
                                    reset.update(cx, |field, cx| {
                                        field.set_value(String::new(), window, cx)
                                    })
                                }),
                            ),
                    )
                    .child(field.clone()),
            );
        }
        groups.push(group);
        content = content.children(groups);
        let view = cx.entity().downgrade();
        div().absolute().child(
            Dialog::new(cx)
                .focus_handle(self.focus.clone())
                .request_close(move |save, window, cx| {
                    let _ = view.update(cx, |this, cx| this.close(save, window, cx));
                })
                .backdrop(p.backdrop())
                .popup(
                    p.frame("settings.font_settings", 620., false, window, cx)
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
                                .child(crate::controls::scrollbar(&self.scroll, colors.ink)),
                        )
                        .child(
                            p.footer().child(p.cancel(false)).child(
                                ActionButton::labeled("font-save", crate::tr!("media_sources.save"), "", 36.)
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
