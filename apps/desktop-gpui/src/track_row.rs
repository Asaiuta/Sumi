//! Shared song-list geometry; callers own metadata links and playback commands.
use crate::{
    assets::icon,
    controls::{standard, tint},
    theme::*,
};
use gpui_kit::{base::motion, prelude::FluentBuilder, *};

pub fn row_height(cx: &App) -> f32 {
    if cx
        .global::<crate::preferences::Preferences>()
        .compact_tracks
    {
        60.
    } else {
        88.
    }
}
pub fn cover_edge(cx: &App) -> f32 {
    if cx
        .global::<crate::preferences::Preferences>()
        .compact_tracks
    {
        36.
    } else {
        48.
    }
}

pub fn quality_tag(label: impl Into<SharedString>, color: u32) -> Div {
    div()
        .flex_shrink_0()
        .px(px(4.))
        .h(px(20.))
        .rounded(px(4.))
        .border_1()
        .border_color(tint(color, 0.4))
        .text_size(px(10.))
        .line_height(px(18.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(color))
        .child(label.into())
}

pub fn heading(album: bool, size: bool, cx: &App) -> Div {
    heading_with(
        album,
        size,
        crate::typography::label(crate::tr!("downloads.title")).into_any_element(),
        cx,
    )
}
pub fn heading_with(album: bool, size: bool, title: AnyElement, cx: &App) -> Div {
    div()
        .h(px(40.))
        .flex_shrink_0()
        .mx(px(12.))
        .pl(px(14.))
        .pr(px(32.))
        .flex()
        .items_center()
        .gap(px(12.))
        .text_color(tint(crate::theme::colors(cx).muted, 0.6))
        .child(div().w(px(32.)).text_center().child("#"))
        .child(div().flex_1().child(div().pl(px(6.)).child(title)))
        .when(album, |el| {
            el.child(
                div()
                    .flex_1()
                    .child(crate::typography::label(crate::tr!("account.albums"))),
            )
        })
        .child(
            div()
                .w(px(48.))
                .text_center()
                .child(crate::typography::label(crate::tr!("downloads.actions"))),
        )
        .child(
            div()
                .w(px(64.))
                .text_center()
                .child(crate::typography::label(crate::tr!("assets.duration"))),
        )
        .when(size, |el| {
            el.child(
                div()
                    .w(px(64.))
                    .text_center()
                    .child(crate::typography::label(crate::tr!("downloads.size"))),
            )
        })
}

pub struct TrackRow {
    pub id: ElementId,
    pub number: usize,
    pub current: bool,
    pub title: AnyElement,
    pub subtitle: AnyElement,
    pub album: Option<AnyElement>,
    pub artwork: AnyElement,
    pub like: AnyElement,
    pub duration: String,
    pub size: Option<String>,
}
impl TrackRow {
    pub fn render(
        self,
        window: &mut Window,
        cx: &mut App,
        play: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        self.render_selection(None, window, cx, play)
    }

    /// Selection replaces the index action while retaining the shared column geometry.
    pub fn render_selection(
        self,
        selection: Option<bool>,
        window: &mut Window,
        cx: &mut App,
        activate: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        crate::render_probe::record(crate::render_probe::ROW);
        let compact = cx
            .global::<crate::preferences::Preferences>()
            .compact_tracks;
        let cover = cover_edge(cx);
        let colors = crate::theme::colors(cx);
        let pointer =
            window.use_keyed_state((self.id.clone(), "pointer"), cx, |_, _| (false, false));
        let (hovered, pressed) = *pointer.read(cx);
        let active = self.current && selection.is_none();
        let background: Hsla = if selection == Some(true) || active {
            rgb(colors.page)
                .blend(
                    tint(
                        colors.accent,
                        if active {
                            if compact { 0.14 } else { 0.16 }
                        } else {
                            0.1
                        },
                    )
                    .into(),
                )
                .into()
        } else if hovered || (pressed && selection.is_none()) {
            let alpha = if selection.is_some() {
                0.05
            } else if pressed {
                if compact { 0.1 } else { 0.12 }
            } else if compact {
                0.06
            } else {
                0.08
            };
            rgb(colors.page)
                .blend(tint(colors.ink, alpha).into())
                .into()
        } else {
            rgb(if compact { colors.page } else { colors.panel }).into()
        };
        let fill = motion::transition(
            (self.id.clone(), "fill"),
            background,
            standard(if compact { 150 } else { 200 }),
            window,
            cx,
        );
        let border = motion::transition(
            (self.id.clone(), "border"),
            if let Some(selected) = selection {
                if selected {
                    0.3
                } else if hovered {
                    0.2
                } else {
                    0.12
                }
            } else if self.current {
                0.4
            } else if hovered {
                0.3
            } else {
                0.12
            },
            standard(200),
            window,
            cx,
        );
        let ink = if self.current && selection.is_none() {
            crate::theme::colors(cx).accent
        } else {
            crate::theme::colors(cx).ink
        };
        let id = self.id.clone();
        let hover = pointer.clone();
        let down = pointer.clone();
        let up = pointer.clone();
        let activate = std::rc::Rc::new(activate);
        let check_action = activate.clone();
        let index = div()
            .id((id.clone(), "play"))
            .w(px(32.))
            .flex_shrink_0()
            .flex()
            .justify_center()
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(if active {
                crate::theme::colors(cx).accent
            } else {
                crate::theme::colors(cx).muted
            }));
        let index = if let Some(selected) = selection {
            index.child(
                crate::controls::checkbox(
                    (id.clone(), "select"),
                    crate::tr!("track_row.select_track"),
                    selected,
                    false,
                    window,
                    cx,
                )
                .on_change(move |_, event, window, cx| {
                    check_action(event, window, cx);
                    cx.stop_propagation();
                }),
            )
        } else {
            index
                .when(hovered || active, |el| {
                    el.child(icon(
                        if hovered {
                            "assets.play"
                        } else {
                            "assets.tracks"
                        },
                        20.,
                        ink,
                    ))
                })
                .when(!hovered && !active, |el| el.child(self.number.to_string()))
                .on_click(move |event, window, cx| {
                    activate(event, window, cx);
                    cx.stop_propagation();
                })
        };
        div()
            .id(id.clone())
            .font(app_font(cx))
            .h(px(row_height(cx)))
            .px(px(12.))
            .pb(px(if compact { 4. } else { 12. }))
            .child(
                div()
                    .id((id.clone(), "card"))
                    .h(px(if compact { 56. } else { 76. }))
                    .pl(px(12.))
                    .pr(px(if compact { 16. } else { 24. }))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(if compact { 8. } else { 12. }))
                    .when(!compact, |el| el.border_2())
                    .border_color(tint(crate::theme::colors(cx).accent, border))
                    .bg(fill)
                    .relative()
                    .cursor_pointer()
                    .on_hover(move |value, _, cx| {
                        hover.update(cx, |state, cx| {
                            state.0 = *value;
                            if !value {
                                state.1 = false;
                            }
                            cx.notify();
                        })
                    })
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        down.update(cx, |state, cx| {
                            state.1 = true;
                            cx.notify();
                        })
                    })
                    .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                        up.update(cx, |state, cx| {
                            state.1 = false;
                            cx.notify();
                        })
                    })
                    .child(index)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .size(px(cover))
                                    .flex_shrink_0()
                                    .rounded(px(if compact { 6. } else { 8. }))
                                    .overflow_hidden()
                                    .child(self.artwork),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(if compact { 2. } else { 4. }))
                                    .child(
                                        div()
                                            .text_size(px(if compact { 14. } else { 16. }))
                                            .line_height(px(if compact { 20. } else { 24. }))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(ink))
                                            .truncate()
                                            .child(self.title),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .text_size(px(if compact { 12. } else { 14. }))
                                            .line_height(px(if compact { 16. } else { 20. }))
                                            .text_color(if active {
                                                tint(crate::theme::colors(cx).accent, 0.7)
                                            } else {
                                                rgb(crate::theme::colors(cx).muted).into()
                                            })
                                            .child(self.subtitle),
                                    ),
                            ),
                    )
                    .when_some(self.album, |el, album| {
                        el.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(if active {
                                    tint(crate::theme::colors(cx).accent, 0.7)
                                } else {
                                    rgb(crate::theme::colors(cx).ink).into()
                                })
                                .child(album),
                        )
                    })
                    .child(
                        div()
                            .w(px(48.))
                            .flex_shrink_0()
                            .flex()
                            .justify_center()
                            .when(selection.is_none(), |el| el.child(self.like)),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .flex_shrink_0()
                            .text_center()
                            .text_color(rgb(crate::theme::colors(cx).muted))
                            .child(self.duration),
                    )
                    .when_some(self.size, |el, size| {
                        el.child(
                            div()
                                .w(px(64.))
                                .flex_shrink_0()
                                .text_center()
                                .text_color(rgb(crate::theme::colors(cx).muted))
                                .child(size),
                        )
                    }),
            )
    }
}
