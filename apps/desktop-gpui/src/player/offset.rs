//! Track-local lyric timing editor. Input commits on Enter/blur; +/- publish immediately.
use crate::theme::tokens;
use crate::{
    controls::{ActionButton, standard, tint},
    model::Playback,
    preferences::{self, Preferences},
};
use gpui_kit::{
    base::{
        Button, Popup,
        actions::{Cancel, Confirm},
        motion::{self, Presence},
    },
    component::input::{InputEvent, InputState},
    *,
};

pub(super) struct OffsetControl {
    track: Playback,
    value: i32,
    ink: u32,
    open: bool,
    hovered: bool,
    trigger: FocusHandle,
    focus: FocusHandle,
    bounds: Bounds<Pixels>,
    input: Entity<InputState>,
    _input: Subscription,
}
impl OffsetControl {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).default_value("0"));
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) && this.open {
                this.commit(window, cx);
            }
        });
        Self {
            track: Playback::default(),
            value: 0,
            ink: tokens::WHITE,
            open: false,
            hovered: false,
            trigger: cx.focus_handle(),
            focus: cx.focus_handle(),
            bounds: Bounds::default(),
            input,
            _input: subscription,
        }
    }
    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn configure(
        &mut self,
        track: &Playback,
        ink: u32,
        active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let identity_changed = self.track.file_path != track.file_path
            || self.track.media_id != track.media_id
            || self.track.track_id != track.track_id;
        let value = cx.global::<Preferences>().lyric_offsets.get(track);
        let changed =
            identity_changed || value != self.value || ink != self.ink || (!active && self.open);
        if identity_changed {
            self.track = track.clone();
            self.open = false;
        }
        if identity_changed || value != self.value {
            self.value = value;
            self.sync_input(window, cx);
        }
        if !active {
            self.open = false;
        }
        self.ink = ink;
        if changed {
            cx.notify();
        }
    }
    fn sync_input(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |input, cx| {
            input.set_value(self.value.to_string(), window, cx)
        });
    }
    fn write(&mut self, value: i32, window: &mut Window, cx: &mut Context<Self>) {
        preferences::change(cx, |p| p.lyric_offsets.set(&self.track, value));
        self.value = cx.global::<Preferences>().lyric_offsets.get(&self.track);
        self.sync_input(window, cx);
        cx.notify();
    }
    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self
            .input
            .read(cx)
            .value()
            .trim()
            .parse::<i32>()
            .unwrap_or(self.value);
        self.write(value, window, cx);
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit(window, cx);
        self.open = false;
        self.trigger.focus(window, cx);
        cx.notify();
    }
}
impl Render for OffsetControl {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ink = self.ink;
        let fill = motion::transition(
            "offset-trigger-fill",
            if self.hovered { 0.15 } else { 0.08 },
            standard(150),
            window,
            cx,
        );
        let measure = cx.entity().downgrade();
        let trigger = Button::new("lyric-offset-trigger")
            .accessibility_label(crate::tr!("player.lyric_offset"))
            .track_focus(&self.trigger)
            .w(px(40.))
            .h(px(24.))
            .rounded(px(6.))
            .border_1()
            .border_color(tint(ink, 0.3))
            .bg(tint(ink, fill))
            .text_color(rgb(ink))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(2.))
            .cursor_pointer()
            .relative()
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(signed_seconds(self.value)),
            )
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(tint(ink, 0.6))
                    .child("s"),
            )
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let _ = measure.update(cx, |this, _| this.bounds = bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .on_hover(cx.listener(|this, value, _, cx| {
                this.hovered = *value;
                cx.notify();
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                if this.open {
                    this.close(window, cx);
                } else {
                    this.open = true;
                    this.sync_input(window, cx);
                    this.input.focus_handle(cx).focus(window, cx);
                    cx.notify();
                }
            }));
        let presence = Presence::new("offset-reveal", self.open)
            .transition(crate::controls::reveal(self.open))
            .sample(window, cx);
        let mut popup = Popup::new("lyric-offset-popup", trigger)
            .anchor(Anchor::RightCenter)
            .offset(px(8.));
        if presence.should_render() {
            let step = |id, glyph, label: SharedString, delta| {
                Button::new(id)
                    .accessibility_label(label)
                    .w(px(28.))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(tint(ink, 0.1)))
                    .child(crate::assets::icon(glyph, 14., ink).opacity(0.7))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.write(this.value + delta, window, cx)
                    }))
            };
            let content = div()
                .id("lyric-offset-content")
                .role(Role::Dialog)
                .track_focus(&self.focus)
                .key_context("Dialog")
                .occlude()
                .w(px(202.))
                .p(px(12.))
                .rounded(px(12.))
                .border_1()
                .border_color(tokens::GLASS_BORDER)
                .bg(tokens::GLASS_BACKGROUND)
                .text_color(rgb(ink))
                .font(crate::theme::app_font(cx))
                .flex()
                .flex_col()
                .gap(px(8.))
                .shadow_lg()
                .opacity(presence.progress)
                .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if this.open && !this.bounds.contains(&event.position) {
                        this.close(window, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                    this.close(window, cx);
                    cx.stop_propagation();
                }))
                .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                    this.commit(window, cx);
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(17.5))
                        .font_weight(FontWeight::MEDIUM)
                        .child(crate::typography::label(crate::tr!("player.lyric_offset"))),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(tint(ink, 0.6))
                        .child(crate::typography::label(crate::tr!(
                            "player.positive_values_advance_lyrics_in_milliseconds"
                        ))),
                )
                .child(
                    div()
                        .h(px(28.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(tint(ink, 0.2))
                        .bg(tint(ink, 0.05))
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .child(step(
                            "offset-decrement",
                            "assets.lyrics_500_ms",
                            crate::tr!("player.offset_minus_100_ms").into(),
                            -100,
                        ))
                        .child(
                            crate::text_input::TextInput::new(&self.input)
                                .foreground(ink)
                                .appearance(false)
                                .focus_bordered(false)
                                .h(px(26.))
                                .flex_1()
                                .min_w_0()
                                .px(px(4.))
                                .text_center()
                                .text_size(px(12.)),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(tint(ink, 0.6))
                                .child("ms"),
                        )
                        .child(step(
                            "offset-increment",
                            "assets.lyrics_500_ms_105",
                            crate::tr!("player.offset_plus_100_ms").into(),
                            100,
                        )),
                )
                .child(
                    ActionButton::labeled("offset-reset", crate::tr!("assets.reset"), "", 24.)
                        .tonal(ink)
                        .w_full()
                        .disabled(self.value == 0)
                        .on_click(cx.listener(|this, _, window, cx| this.write(0, window, cx))),
                );
            popup = popup.content(content);
        }
        div().child(popup)
    }
}
fn signed_seconds(value: i32) -> String {
    if value == 0 {
        "0".into()
    } else {
        format!("{:+.1}", f64::from(value) / 1000.)
    }
}
