//! A focused recorder owns shortcut editing; the application owns dispatch.
use super::*;
use crate::{
    controls::ActionButton,
    shortcuts::{Action, Binding, Bindings},
};

pub(super) struct Hotkeys {
    scale: f32,
    focus: FocusHandle,
    recording: Option<Action>,
    error: Option<(Action, String)>,
    _blur: Subscription,
    _preferences: Subscription,
}
impl Hotkeys {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        Self {
            scale: 1.,
            recording: None,
            error: None,
            _blur: cx.on_blur(&focus, window, |this, _, cx| {
                this.recording = None;
                cx.notify();
            }),
            focus,
            _preferences: preferences::observe(preferences::Scope::Shortcuts, cx, |_, cx| {
                cx.notify()
            }),
        }
    }
    pub fn configure(&mut self, scale: f32, active: bool, cx: &mut Context<Self>) {
        if self.scale != scale || (!active && self.recording.is_some()) {
            self.scale = scale;
            if !active {
                self.recording = None;
            }
            cx.notify();
        }
    }
    fn assign(&mut self, action: Action, binding: Option<Binding>, cx: &mut Context<Self>) {
        let mut bindings = cx.global::<Preferences>().shortcuts.clone();
        match bindings.assign(action, binding) {
            Ok(()) => {
                preferences::change(cx, |p| p.shortcuts = bindings);
                self.error = None;
            }
            Err(other) => {
                let message = format!("与“{}”的快捷键重复", other.label());
                crate::feedback::show(message.clone(), true, cx);
                self.error = Some((action, message));
            }
        }
        self.recording = None;
        cx.notify();
    }
    fn record(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.recording else { return };
        cx.stop_propagation();
        if event.is_held {
            return;
        }
        let key = &event.keystroke;
        if key.modifiers == Modifiers::default() {
            match key.key.as_str() {
                "escape" => {
                    self.recording = None;
                    cx.notify();
                    return;
                }
                "backspace" | "delete" => {
                    self.assign(action, None, cx);
                    return;
                }
                _ => {}
            }
        }
        if let Some(binding) = Binding::from_key(key) {
            self.assign(action, Some(binding), cx);
        }
    }
    fn group(
        &self,
        title: &'static str,
        actions: &[Action],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let s = self.scale;
        let c = crate::theme::colors(cx);
        let mut panel = div()
            .rounded(px(12. * s))
            .border_1()
            .border_color(tint(c.border, 0.15))
            .bg(rgb(c.panel))
            .overflow_hidden()
            .child(
                div()
                    .px(px(16. * s))
                    .py(px(10. * s))
                    .flex()
                    .gap(px(12. * s))
                    .text_color(tint(c.muted, 0.6))
                    .child(div().flex_1().child(title))
                    .child(div().w(px(192. * s)).text_center().child("应用内"))
                    .child(div().w(px(192. * s)).text_center().child("全局"))
                    .child(div().w(px(36. * s))),
            );
        for &action in actions {
            let recording = self.recording == Some(action);
            let error = self.error.as_ref().filter(|(a, _)| *a == action);
            let value = if recording {
                "请按下快捷键…".into()
            } else {
                cx.global::<Preferences>()
                    .shortcuts
                    .get(action)
                    .map(|v| v.label())
                    .unwrap_or_else(|| "未设置".into())
            };
            let id = ElementId::from(("shortcut-binding", action as usize));
            let hover = window.use_keyed_state((id.clone(), "hover"), cx, |_, _| false);
            let hovered = *hover.read(cx);
            let border = gpui_kit::base::motion::transition(
                (id.clone(), "border"),
                if error.is_some() {
                    rgb(0xef4444).into()
                } else if recording {
                    rgb(c.accent).into()
                } else {
                    tint(c.ink, if hovered { 0.25 } else { 0.15 })
                },
                crate::controls::standard(250),
                window,
                cx,
            );
            let field = div()
                .id(id)
                .w(px(192. * s))
                .h(px(36. * s))
                .rounded(px(8. * s))
                .border_1()
                .border_color(border)
                .bg(tint(
                    c.ink,
                    if recording {
                        0.08
                    } else if hovered {
                        0.1
                    } else {
                        0.03
                    },
                ))
                .flex()
                .items_center()
                .px(px(12. * s))
                .cursor_pointer()
                .overflow_hidden()
                .text_color(if recording { rgb(c.accent) } else { rgb(c.ink) })
                .on_hover(move |v, _, cx| {
                    hover.update(cx, |hover, cx| {
                        *hover = *v;
                        cx.notify();
                    })
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.recording = Some(action);
                    this.error = None;
                    this.focus.focus(window, cx);
                    cx.notify();
                }))
                .child(value);
            let row = div()
                .px(px(16. * s))
                .py(px(10. * s))
                .border_t_1()
                .border_color(tint(c.border, 0.15))
                .flex()
                .items_center()
                .gap(px(12. * s))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(crate::typography::label(action.label())),
                )
                .child(field)
                .child(
                    div()
                        .w(px(192. * s))
                        .text_center()
                        .text_color(tint(c.muted, 0.3))
                        .child("—"),
                )
                .child(
                    ActionButton::new(("shortcut-reset", action as usize), "重置", 36., c.ink)
                        .glyph(16.)
                        .scaled(s)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.assign(action, Some(action.default_binding()), cx)
                        })),
                );
            panel = panel.child(row);
            if let Some((_, message)) = error {
                panel = panel.child(
                    div()
                        .px(px(16. * s))
                        .pb(px(8. * s))
                        .text_color(rgb(0xef4444))
                        .child(message.clone()),
                );
            }
        }
        panel
    }
}
impl Render for Hotkeys {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let playback = self.group("播放控制", &Action::ALL[..9], window, cx);
        let windows = self.group("窗口", &Action::ALL[9..10], window, cx);
        let views = self.group("视图", &Action::ALL[10..], window, cx);
        let c = crate::theme::colors(cx);
        let global = div()
            .px(px(16. * self.scale))
            .py(px(14. * self.scale))
            .rounded(px(12. * self.scale))
            .border_1()
            .border_color(tint(c.border, 0.15))
            .bg(rgb(c.panel))
            .flex()
            .items_center()
            .gap(px(16. * self.scale))
            .child(
                div()
                    .flex_1()
                    .child(
                        div()
                            .text_size(px(16. * self.scale))
                            .child("开启全局快捷键"),
                    )
                    .child(
                        div()
                            .mt(px(2. * self.scale))
                            .text_color(tint(c.muted, 0.7))
                            .child("应用未聚焦时也可触发，当前版本暂不可用"),
                    ),
            )
            .child(
                crate::controls::toggle_scaled(
                    "global-hotkeys",
                    "开启全局快捷键",
                    false,
                    self.scale,
                    window,
                    cx,
                )
                .disabled(true)
                .opacity(0.5),
            );
        div()
            .id("shortcut-recorder")
            .track_focus(&self.focus)
            .key_context("ShortcutRecorder")
            .capture_key_down(cx.listener(Self::record))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| {
                if this.recording.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                } else {
                    cx.propagate();
                }
            }))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12. * self.scale))
            .child(global)
            .child(playback)
            .child(windows)
            .child(views)
            .child(
                div()
                    .text_color(rgb(crate::theme::colors(cx).muted))
                    .child("点击录入快捷键，Esc 取消，Backspace 清除。全局快捷键暂不可用。"),
            )
            .child(
                ActionButton::labeled("reset-shortcuts", "全部恢复默认", "", 36.)
                    .scaled(self.scale)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.recording = None;
                        this.error = None;
                        preferences::change(cx, |p| p.shortcuts = Bindings::default());
                        cx.notify();
                    })),
            )
    }
}

impl SettingsView {
    pub(super) fn hotkeys(&self, cx: &App) -> Vec<Section> {
        vec![self.section(
            "快捷键",
            [SettingRow {
                label: "快捷键配置",
                description: "播放、窗口与视图快捷键".into(),
                content: div().w_full().child(self.hotkeys.clone()),
                parent: None,
                visible: true,
            }],
            cx,
        )]
    }
}
