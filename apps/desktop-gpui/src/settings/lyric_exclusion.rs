use super::*;
use crate::{
    controls::ActionButton,
    modal::{FocusRestore, Presentation},
    preferences::LyricExclusion,
    text_input::{FieldSurface, TextInput, field, localized_state},
    typography::label,
};

pub(super) struct Editor {
    open: bool,
    regex: bool,
    draft: LyricExclusion,
    inputs: [Entity<InputState>; 2],
    focus: FocusHandle,
    restore: FocusRestore,
    scroll: ScrollHandle,
    _inputs: [Subscription; 2],
}

impl Editor {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let inputs = [
            "settings.lyric_exclusion_keyword_placeholder",
            "settings.lyric_exclusion_regex_placeholder",
        ]
        .map(|key| cx.new(|cx| localized_state(key, window, cx)));
        let subscriptions = inputs.each_ref().map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| {
                if this.open && matches!(event, InputEvent::PressEnter { .. }) {
                    this.add(window, cx);
                }
            })
        });
        Self {
            open: false,
            regex: false,
            draft: LyricExclusion::default(),
            inputs,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            scroll: ScrollHandle::new(),
            _inputs: subscriptions,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore.capture(window, cx);
        self.draft = cx.global::<Preferences>().lyric_exclusion.clone();
        self.regex = false;
        for input in &self.inputs {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.inputs[0].read(cx).focus_handle(cx).focus(window, cx);
        self.open = true;
        cx.notify();
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            self.restore.restore_if_owned_by(&self.focus, window, cx);
            cx.notify();
        }
    }

    fn active_rules(&self) -> &[String] {
        if self.regex {
            &self.draft.regexes
        } else {
            &self.draft.keywords
        }
    }

    fn active_rules_mut(&mut self) -> &mut Vec<String> {
        if self.regex {
            &mut self.draft.regexes
        } else {
            &mut self.draft.keywords
        }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.inputs[usize::from(self.regex)].clone();
        let value = input.read(cx).value();
        let rule = value.trim();
        if rule.is_empty() {
            return;
        }
        let error = if rule.len() > LyricExclusion::MAX_RULE_BYTES
            || self.active_rules().len() >= LyricExclusion::MAX_RULES
        {
            Some(crate::tr!("settings.lyric_exclusion_rule_limit"))
        } else if self.active_rules().iter().any(|existing| existing == rule) {
            Some(crate::tr!("settings.lyric_exclusion_duplicate"))
        } else if self.regex && crate::lyric_content::Filter::regex(rule).is_err() {
            Some(crate::tr!("settings.lyric_exclusion_invalid_regex"))
        } else {
            None
        };
        if let Some(error) = error {
            crate::feedback::show(error, true, cx);
            return;
        }
        self.active_rules_mut().push(rule.to_owned());
        input.update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("lyric-exclusion-editor", self.open, window, cx);
        if !p.visible {
            return div().absolute();
        }
        let colors = crate::theme::colors(cx);
        let input = self.inputs[usize::from(self.regex)].clone();
        let input = field(
            "lyric-rule-input",
            TextInput::new(&input),
            !self.open,
            FieldSurface {
                scale: p.scale,
                background: colors.surface,
            },
            window,
            cx,
        );
        let segments = div()
            .flex()
            .gap(p.unit(4.))
            .p(p.unit(2.))
            .rounded(p.unit(8.))
            .border_1()
            .border_color(tint(colors.ink, 0.15))
            .bg(tint(colors.ink, 0.03))
            .children(
                [
                    (false, crate::tr!("settings.lyric_exclusion_keywords")),
                    (true, crate::tr!("settings.lyric_exclusion_regexes")),
                ]
                .map(|(regex, text)| {
                    ActionButton::labeled(("lyric-rule-tab", usize::from(regex)), text, 30.)
                        .scaled(p.scale)
                        .flex_1()
                        .tonal(colors.accent)
                        .fill(if self.regex == regex { 0.12 } else { 0. })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.regex = regex;
                            this.scroll.set_offset(point(px(0.), px(0.)));
                            this.inputs[usize::from(regex)]
                                .read(cx)
                                .focus_handle(cx)
                                .focus(window, cx);
                            cx.notify();
                        }))
                }),
            );
        let hint = if self.regex {
            crate::tr!("settings.lyric_exclusion_regex_hint")
        } else {
            crate::tr!("settings.lyric_exclusion_keyword_hint")
        };
        let list = div()
            .id("lyric-exclusion-rules")
            .max_h(window.viewport_size().height * 0.4)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_wrap()
            .gap(p.unit(6.))
            .pb(p.unit(12.))
            .when(self.active_rules().is_empty(), |el| {
                el.text_color(rgb(colors.muted))
                    .child(label(crate::tr!("settings.lyric_exclusion_empty")))
            })
            .children(self.active_rules().iter().enumerate().map(|(index, rule)| {
                div()
                    .max_w_full()
                    .flex()
                    .items_center()
                    .pl(p.unit(8.))
                    .rounded(p.unit(6.))
                    .bg(tint(colors.ink, 0.07))
                    .child(div().min_w_0().truncate().child(label(rule.clone())))
                    .child(
                        ActionButton::new(
                            ("remove-lyric-rule", index),
                            "settings.lyric_exclusion_remove",
                            Icon::Close,
                            24.,
                            colors.muted,
                        )
                        .scaled(p.scale)
                        .glyph(12. * p.scale)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if index < this.active_rules().len() {
                                this.active_rules_mut().remove(index);
                                cx.notify();
                            }
                        })),
                    )
            }));
        let footer = div()
            .flex()
            .items_center()
            .gap(p.unit(8.))
            .child(
                ActionButton::labeled(
                    "clear-lyric-rules",
                    crate::tr!("settings.lyric_exclusion_clear"),
                    34.,
                )
                .icon(Icon::Trash)
                .scaled(p.scale)
                .disabled(self.active_rules().is_empty())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.active_rules_mut().clear();
                    cx.notify();
                })),
            )
            .child(div().flex_1())
            .child(
                ActionButton::labeled("cancel-lyric-rules", crate::tr!("account.cancel"), 34.)
                    .scaled(p.scale)
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .child(
                ActionButton::labeled("save-lyric-rules", crate::tr!("media_sources.save"), 34.)
                    .primary()
                    .scaled(p.scale)
                    .on_click(cx.listener(|this, _, window, cx| {
                        preferences::change(cx, |prefs| {
                            prefs
                                .lyric_exclusion
                                .keywords
                                .clone_from(&this.draft.keywords);
                            prefs
                                .lyric_exclusion
                                .regexes
                                .clone_from(&this.draft.regexes);
                        });
                        this.close(window, cx);
                    })),
            );
        let body = div()
            .px(p.unit(20.))
            .pb(p.unit(16.))
            .flex()
            .flex_col()
            .gap(p.unit(12.))
            .child(segments)
            .child(div().text_color(tint(colors.muted, 0.7)).child(label(hint)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(p.unit(8.))
                    .child(input.flex_1().min_w_0())
                    .child(
                        ActionButton::labeled(
                            "add-lyric-rule",
                            crate::tr!("settings.lyric_exclusion_add"),
                            34.,
                        )
                        .icon(Icon::Plus)
                        .scaled(p.scale)
                        .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
            )
            .child(list)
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
                        crate::tr!("settings.option_exclude_lyrics_rules"),
                        Some(crate::tr!("settings.lyric_exclusion_rules_help").into()),
                        540.,
                        false,
                        window,
                        cx,
                    )
                    .child(body),
                ),
        )
    }
}
