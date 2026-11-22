//! Single-line inputs retain GPUI's editing, IME and accessibility behavior;
//! this adapter owns the application's text/placeholder palette.
use gpui_kit::{
    base::input::InputEditorStyle,
    component::{
        ActiveTheme,
        input::{Input, InputState},
    },
    *,
};

/// Keep the editor, focus, selection and draft alive when only its prompt changes.
pub fn localized_state(
    key: &'static str,
    window: &mut Window,
    cx: &mut Context<InputState>,
) -> InputState {
    let mut locale = crate::i18n::Locale::current();
    let observer = cx.observe_global_in::<crate::preferences::Preferences>(
        window,
        move |state, window, cx| {
            let next = cx.global::<crate::preferences::Preferences>().locale;
            if next != locale {
                locale = next;
                state.set_placeholder(crate::i18n::text_in(key, next), window, cx);
            }
        },
    );
    cx.on_release(move |_, _| drop(observer)).detach();
    InputState::new(window, cx).placeholder(crate::i18n::text(key))
}

#[derive(IntoElement)]
pub struct TextInput {
    input: Input,
    state: Entity<InputState>,
    foreground: Option<u32>,
}
impl TextInput {
    pub fn new(state: &Entity<InputState>) -> Self {
        Self {
            input: Input::new(state),
            state: state.clone(),
            foreground: None,
        }
    }
    pub fn appearance(mut self, appearance: bool) -> Self {
        self.input = self.input.appearance(appearance);
        self
    }
    pub fn foreground(mut self, foreground: u32) -> Self {
        self.foreground = Some(foreground);
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.input = self.input.disabled(disabled);
        self
    }
    pub fn focus_bordered(mut self, bordered: bool) -> Self {
        self.input = self.input.focus_bordered(bordered);
        self
    }
    pub fn prefix(mut self, prefix: impl IntoElement) -> Self {
        self.input = self.input.prefix(prefix);
        self
    }
    pub fn suffix(mut self, suffix: impl IntoElement) -> Self {
        self.input = self.input.suffix(suffix);
        self
    }
    pub fn clearable(mut self, clearable: bool) -> Self {
        self.input = self.input.cleanable(clearable);
        self
    }
}
impl Styled for TextInput {
    fn style(&mut self) -> &mut StyleRefinement {
        Styled::style(&mut self.input)
    }
}
impl RenderOnce for TextInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let element = RenderOnce::render(self.input, window, cx).into_any_element();
        let colors = crate::theme::colors(cx);
        let style = InputEditorStyle {
            foreground: rgb(self.foreground.unwrap_or(colors.ink)).into(),
            muted_foreground: crate::controls::tint(self.foreground.unwrap_or(colors.muted), 0.4),
            background: cx.theme().background,
            border: cx.theme().border,
            selection: cx.theme().selection,
            caret: rgb(self.foreground.unwrap_or(colors.accent)).into(),
            ..Default::default()
        };
        self.state
            .update(cx, |state, _| state.set_editor_style(style));
        element
    }
}

/// Reference form field surface. The field owns its focus/hover paint, while
/// InputState owns editing and the form owns labels and vertical spacing.
pub struct FieldSurface {
    pub scale: f32,
    pub background: u32,
}
pub fn field(
    id: &'static str,
    input: TextInput,
    disabled: bool,
    surface: FieldSurface,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    use crate::controls::{standard, tint};
    let state = &input.state;
    let scale = surface.scale;
    let colors = crate::theme::colors(cx);
    let hover = window.use_keyed_state((ElementId::from(id), "hover"), cx, |_, _| false);
    let focused = !disabled && state.focus_handle(cx).is_focused(window);
    let hovered = !disabled && *hover.read(cx);
    let fill = gpui_kit::base::motion::transition(
        (id, "fill"),
        if focused {
            0.08
        } else if hovered {
            0.1
        } else {
            0.03
        },
        standard(250),
        window,
        cx,
    );
    let border = gpui_kit::base::motion::transition(
        (id, "border"),
        if focused {
            rgb(colors.accent).into()
        } else {
            tint(colors.ink, if hovered { 0.25 } else { 0.15 })
        },
        standard(250),
        window,
        cx,
    );
    let ring = gpui_kit::base::motion::transition(
        (id, "ring"),
        if focused { 0.2 } else { 0. },
        standard(250),
        window,
        cx,
    );
    div()
        .id(id)
        .h(px(36. * scale))
        .rounded(px(8. * scale))
        .border(px(scale))
        .border_color(border)
        .bg(rgb(surface.background).blend(tint(colors.ink, fill).into()))
        .shadow(vec![BoxShadow {
            color: tint(colors.accent, ring),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2. * scale),
            inset: false,
        }])
        .child(
            input
                .appearance(false)
                .focus_bordered(false)
                .disabled(disabled)
                .h(px(34. * scale))
                .px(px(12. * scale))
                .text_size(px(14. * scale)),
        )
        .on_hover(move |value, _, cx| {
            hover.update(cx, |hover, cx| {
                *hover = *value;
                cx.notify();
            })
        })
}
