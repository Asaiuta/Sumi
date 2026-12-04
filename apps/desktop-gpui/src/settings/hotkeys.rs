//! A scoped recorder owns editing; the native owner owns registration and dispatch.
use super::*;
use crate::assets::Icon;
use crate::theme::tokens;
use crate::{
    controls::ActionButton,
    platform::hotkeys as runtime,
    shortcuts::{self, Action, ActionGroup, Binding, Bindings, Scope},
};

pub(super) struct Hotkeys {
    scale: f32,
    focus: FocusHandle,
    confirm_focus: FocusHandle,
    recording: Option<(Scope, Action)>,
    preview: String,
    error: Option<(Scope, Action, String)>,
    pending: Option<Task<()>>,
    epoch: u64,
    confirm: bool,
    _lifecycle: Vec<Subscription>,
}
impl Hotkeys {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let lifecycle = vec![
            cx.on_blur(&focus, window, |this, _, cx| {
                this.cancel(cx);
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.cancel(cx);
                }
            }),
            preferences::observe(preferences::Scope::Shortcuts, cx, |_, cx| cx.notify()),
            cx.observe_global::<runtime::State>(|_, cx| cx.notify()),
        ];
        Self {
            scale: 1.,
            focus,
            confirm_focus: cx.focus_handle(),
            recording: None,
            preview: String::new(),
            error: None,
            pending: None,
            epoch: 0,
            confirm: false,
            _lifecycle: lifecycle,
        }
    }
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.recording = None;
        self.pending = None;
        self.preview.clear();
        self.epoch = self.epoch.wrapping_add(1);
        runtime::record(false, cx);
        cx.notify();
    }
    pub fn configure(&mut self, scale: f32, active: bool, cx: &mut Context<Self>) {
        if !active && (self.recording.is_some() || self.pending.is_some() || self.confirm) {
            self.cancel(cx);
            self.confirm = false;
        }
        if self.scale != scale {
            self.scale = scale;
            cx.notify();
        }
    }
    fn fail(&mut self, scope: Scope, action: Action, message: String, cx: &mut Context<Self>) {
        self.cancel(cx);
        crate::feedback::show(message.clone(), true, cx);
        self.error = Some((scope, action, message));
    }
    fn save(
        &mut self,
        scope: Scope,
        action: Action,
        binding: Option<Binding>,
        cx: &mut Context<Self>,
    ) {
        let mut next = cx.global::<Preferences>().clone();
        if let Err(message) = shortcuts::assign(&mut next, scope, action, binding) {
            self.fail(scope, action, message, cx);
            return;
        }
        preferences::change(cx, |p| {
            p.shortcuts = next.shortcuts;
            p.global_shortcuts = next.global_shortcuts;
        });
        self.error = None;
        self.cancel(cx);
    }
    fn assign(
        &mut self,
        scope: Scope,
        action: Action,
        binding: Option<Binding>,
        cx: &mut Context<Self>,
    ) {
        let mut proposed = cx.global::<Preferences>().clone();
        if let Err(message) = shortcuts::assign(&mut proposed, scope, action, binding.clone()) {
            self.fail(scope, action, message, cx);
            return;
        }
        if scope != Scope::Global || binding.is_none() {
            self.save(scope, action, binding, cx);
            return;
        }
        let result = runtime::probe(binding.clone().expect("global binding checked"), cx);
        let epoch = self.epoch;
        let generation = cx.global::<runtime::State>().generation;
        self.pending = Some(cx.spawn(async move |this, cx| {
            let timeout = cx
                .background_executor()
                .timer(std::time::Duration::from_secs(2));
            let result = futures_lite::future::race(
                async {
                    result
                        .recv()
                        .await
                        .unwrap_or(Err(runtime::Failure::Unavailable))
                },
                async {
                    timeout.await;
                    Err(runtime::Failure::Unavailable)
                },
            )
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch || this.recording != Some((scope, action)) {
                    return;
                }
                this.pending = None;
                if cx.global::<runtime::State>().generation != generation {
                    this.cancel(cx);
                    return;
                }
                match result {
                    Ok(()) => this.save(scope, action, binding, cx),
                    Err(error) => this.fail(scope, action, error.message().into(), cx),
                }
            });
        }));
        cx.notify();
    }
    fn record(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((scope, action)) = self.recording else {
            return;
        };
        cx.stop_propagation();
        if event.is_held {
            return;
        }
        let key = &event.keystroke;
        if key.modifiers == Modifiers::default() && key.key == "escape" {
            self.cancel(cx);
            return;
        }
        if self.pending.is_some() {
            return;
        }
        let state = cx.global::<runtime::State>();
        if cfg!(windows) && state.applied_generation != state.generation {
            return;
        }
        if key.modifiers == Modifiers::default()
            && matches!(key.key.as_str(), "backspace" | "delete")
        {
            self.assign(scope, action, None, cx);
            return;
        }
        let Some(binding) = Binding::from_key(key) else {
            self.preview = modifier_label(key.modifiers);
            cx.notify();
            return;
        };
        if scope == Scope::Global
            && !(key.modifiers.control || key.modifiers.alt || key.modifiers.platform)
        {
            return;
        }
        self.assign(scope, action, Some(binding), cx);
    }
    fn reset(&mut self, action: Action, cx: &mut Context<Self>) {
        self.cancel(cx);
        let mut next = cx.global::<Preferences>().clone();
        next.shortcuts.set(action, None);
        next.global_shortcuts.set(action, None);
        for scope in [Scope::Application, Scope::Global] {
            let binding = Bindings::default().get_for(action, scope);
            if let Err(message) = shortcuts::assign(&mut next, scope, action, binding) {
                self.fail(scope, action, message, cx);
                return;
            }
        }
        next.shortcuts.reset(action);
        next.global_shortcuts.reset(action);
        preferences::change(cx, |p| {
            p.shortcuts = next.shortcuts;
            p.global_shortcuts = next.global_shortcuts;
        });
        self.error = None;
    }
    fn field(
        &self,
        scope: Scope,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = crate::theme::colors(cx);
        let s = self.scale;
        let recording = self.recording == Some((scope, action));
        let enabled = scope == Scope::Application
            || (cfg!(windows) && cx.global::<Preferences>().global_enabled);
        let local_error = self
            .error
            .as_ref()
            .filter(|(a, b, _)| *a == scope && *b == action)
            .map(|(_, _, m)| m.clone());
        let error = local_error.or_else(|| {
            (scope == Scope::Global)
                .then(|| {
                    cx.global::<runtime::State>()
                        .conflicts
                        .get(&action)
                        .map(|e| e.message().to_string())
                })
                .flatten()
        });
        let id = ElementId::from(("shortcut-binding", action as usize * 2 + scope as usize));
        let hover = window.use_keyed_state((id.clone(), "hover"), cx, |_, _| false);
        let hovered = *hover.read(cx);
        let border = gpui_kit::base::motion::transition(
            (id.clone(), "border"),
            if error.is_some() {
                rgb(tokens::ERROR).into()
            } else if recording {
                rgb(c.accent).into()
            } else {
                tint(c.ink, if hovered { 0.25 } else { 0.15 })
            },
            crate::controls::standard(250),
            window,
            cx,
        );
        let value = if recording {
            if self.pending.is_some() {
                crate::tr!("settings.validating").into()
            } else if self.preview.is_empty() {
                crate::tr!("settings.press_a_shortcut").into()
            } else {
                self.preview.clone()
            }
        } else {
            let p = cx.global::<Preferences>();
            let bindings = if scope == Scope::Application {
                &p.shortcuts
            } else {
                &p.global_shortcuts
            };
            bindings
                .get_for(action, scope)
                .map(|v| v.label())
                .unwrap_or_else(|| crate::tr!("settings.unbound").into())
        };
        let field = div()
            .id(id.clone())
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
            .overflow_hidden()
            .opacity(if enabled { 1. } else { 0.5 })
            .text_color(if recording { rgb(c.accent) } else { rgb(c.ink) })
            .when(enabled, |field| field.cursor_pointer())
            .on_hover(move |value, _, cx| {
                hover.update(cx, |hover, cx| {
                    *hover = *value;
                    cx.notify();
                })
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                if !enabled {
                    return;
                }
                let same = this.recording == Some((scope, action));
                this.cancel(cx);
                this.error = None;
                if !same {
                    this.recording = Some((scope, action));
                    // Suspending both scopes lets an application recorder receive
                    // keys that are currently registered globally as well.
                    runtime::record(true, cx);
                    this.focus.focus(window, cx);
                }
                cx.notify();
            }))
            .child(value);
        if let Some(error) = error {
            crate::tooltip::hint(
                (id, "error"),
                field,
                error,
                gpui_kit::base::Placement::Top,
                window,
                cx,
            )
            .into_any_element()
        } else {
            field.into_any_element()
        }
    }
    fn group(
        &self,
        title: &'static str,
        actions: impl Iterator<Item = Action>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let s = self.scale;
        let c = crate::theme::colors(cx);
        let mut panel = panel(s, c.panel, c.border).overflow_hidden().child(
            div()
                .px(px(16. * s))
                .py(px(10. * s))
                .flex()
                .gap(px(12. * s))
                .text_color(tint(c.muted, 0.6))
                .child(div().flex_1().child(title))
                .child(
                    div()
                        .w(px(192. * s))
                        .text_center()
                        .child(crate::tr!("settings.in_app")),
                )
                .child(
                    div()
                        .w(px(192. * s))
                        .text_center()
                        .child(crate::tr!("settings.global")),
                )
                .child(div().w(px(36. * s))),
        );
        for action in actions {
            let application = self.field(Scope::Application, action, window, cx);
            let global = if action.allows_global() {
                self.field(Scope::Global, action, window, cx)
            } else {
                div()
                    .w(px(192. * s))
                    .text_center()
                    .text_color(tint(c.muted, 0.3))
                    .child("—")
                    .into_any_element()
            };
            panel = panel.child(
                div()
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
                            .flex()
                            .items_center()
                            .gap(px(6. * s))
                            .child(crate::typography::label(action.label()))
                            .when(action == Action::FindInPage, |row| {
                                row.children(Status::Beta.badge(s, cx))
                            }),
                    )
                    .child(application)
                    .child(global)
                    .child(
                        ActionButton::new(
                            ("shortcut-reset", action as usize),
                            "settings.reset_to_default",
                            Icon::RotateCcw,
                            36.,
                            c.ink,
                        )
                        .glyph(16.)
                        .scaled(s)
                        .on_click(cx.listener(move |this, _, _, cx| this.reset(action, cx))),
                    ),
            );
        }
        panel
    }
    pub fn is_confirming(&self) -> bool {
        self.confirm
    }
    pub fn confirmation(&self, cx: &Context<Self>) -> crate::confirmation::Confirmation {
        let owner = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "shortcut-reset-confirm",
            self.confirm,
            crate::tr!("settings.reset_to_defaults"),
            crate::tr!("settings.all_shortcuts_will_be_reset_and_any_customizations_will_be_ove"),
            self.confirm_focus.clone(),
            move |confirmed, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.confirm = false;
                    if confirmed {
                        preferences::change(cx, |p| {
                            p.shortcuts = Bindings::default();
                            p.global_shortcuts = Bindings::default();
                            p.global_enabled = true;
                        });
                    }
                    this.focus.focus(window, cx);
                    cx.notify();
                });
            },
        )
        .warning()
        .confirm_label(crate::tr!("settings.reset_to_default"))
        .layer(1, true)
    }
}
fn modifier_label(modifiers: Modifiers) -> String {
    [
        (modifiers.control, "Ctrl"),
        (modifiers.platform, "Win"),
        (modifiers.alt, "Alt"),
        (modifiers.shift, "Shift"),
    ]
    .into_iter()
    .filter_map(|(active, name)| active.then_some(name))
    .collect::<Vec<_>>()
    .join(" + ")
}
fn panel(scale: f32, background: u32, border: u32) -> Div {
    div()
        .rounded(px(12. * scale))
        .border_1()
        .border_color(tint(border, 0.15))
        .bg(rgb(background))
}
impl Render for Hotkeys {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let playback = self.group(
            crate::tr!("settings.playback_control"),
            Action::ALL
                .into_iter()
                .filter(|action| action.group() == ActionGroup::Playback),
            window,
            cx,
        );
        let windows = self.group(
            crate::tr!("settings.windows"),
            Action::ALL
                .into_iter()
                .filter(|action| action.group() == ActionGroup::Windows),
            window,
            cx,
        );
        let views = self.group(
            crate::tr!("settings.views"),
            [
                Action::OpenPlayer,
                Action::ClosePlayer,
                Action::Queue,
                Action::Search,
                Action::FindInPage,
                Action::Settings,
            ]
            .into_iter(),
            window,
            cx,
        );
        let c = crate::theme::colors(cx);
        let s = self.scale;
        let global = panel(s, c.panel, c.border)
            .px(px(16. * s))
            .py(px(14. * s))
            .flex()
            .items_center()
            .gap(px(16. * s))
            .child(
                div()
                    .flex_1()
                    .child(div().text_size(px(16. * s)).child(crate::tr!("settings.enable_global_shortcuts")))
                    .child(div().mt(px(2. * s)).text_color(tint(c.muted, 0.7)).child(
                        if cfg!(windows) {
                            crate::tr!("settings.fire_even_when_the_app_is_not_focused_may_conflict_with_the_os")
                        } else {
                            crate::tr!("settings.unavailable_on_this_platform")
                        },
                    )),
            )
            .child(
                crate::controls::toggle_scaled(
                    "global-hotkeys",
                    crate::tr!("settings.enable_global_shortcuts"),
                    cx.global::<Preferences>().global_enabled,
                    s,
                    window,
                    cx,
                )
                .disabled(!cfg!(windows))
                .on_change(|value, _, _, cx| preferences::change(cx, |p| p.global_enabled = value)),
            );
        let reset =
            panel(s, c.panel, c.border)
                .px(px(16. * s))
                .py(px(14. * s))
                .flex()
                .items_center()
                .gap(px(16. * s))
                .child(
                    div()
                        .flex_1()
                        .child(
                            div()
                                .text_size(px(16. * s))
                                .child(crate::tr!("settings.reset_all")),
                        )
                        .child(div().mt(px(2. * s)).text_color(tint(c.muted, 0.7)).child(
                            crate::tr!("settings.restore_every_action_s_shortcut_to_its_default"),
                        )),
                )
                .child(
                    ActionButton::labeled(
                        "reset-shortcuts",
                        crate::tr!("settings.reset_to_default"),
                        36.,
                    )
                    .scaled(s)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.cancel(cx);
                        this.error = None;
                        this.confirm = true;
                        this.confirm_focus.focus(window, cx);
                        cx.notify();
                    })),
                );
        div()
            .id("shortcut-recorder")
            .track_focus(&self.focus)
            .key_context("ShortcutRecorder")
            .capture_key_down(cx.listener(Self::record))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| {
                if this.recording.is_some() {
                    this.cancel(cx);
                    cx.stop_propagation();
                } else {
                    cx.propagate();
                }
            }))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12. * s))
            .child(global)
            .child(playback)
            .child(windows)
            .child(views)
            .child(reset)
    }
}
impl SettingsView {
    pub(super) fn hotkeys(&self, cx: &App) -> Vec<Section> {
        vec![
            self.section(
                "settings.keyboard_shortcuts",
                [SettingRow::block(
                    settings::HOTKEY_SETTINGS,
                    div().w_full().child(self.hotkeys.clone()),
                )],
                cx,
            ),
            unavailable::section("settings.group_extra_shortcuts", self, cx),
        ]
    }
}

describe_settings! {
    FIND_IN_PAGE = Setting::text(Category::Hotkeys, "settings.option_search_in_page", "settings.page_filter_help")
        .with_status(Status::Beta).located_at(HOTKEY_SETTINGS);
    HOTKEY_SETTINGS = Setting::text(
        Category::Hotkeys,
        "settings.hotkey_settings",
        "settings.playback_window_and_view_shortcuts",
    );
}
