//! Shared song-list geometry; callers own metadata links and playback commands.
use crate::{
    assets::{Icon, icon},
    controls::{standard, tint},
    theme::*,
};
use gpui_kit::{base::motion, prelude::FluentBuilder, *};

const LIST_MARGIN: f32 = 12.;

/// A playback identity change affects a list only when a matching row gains or loses its highlight.
pub(crate) fn current_changed<T: PartialEq>(
    previous: Option<T>,
    next: Option<T>,
    mut visible_ids: impl Iterator<Item = T>,
) -> bool {
    previous != next
        && visible_ids.any(|id| Some(&id) == previous.as_ref() || Some(&id) == next.as_ref())
}

fn is_compact(cx: &App) -> bool {
    cx.global::<crate::preferences::Preferences>()
        .compact_tracks
}

fn column_frame(compact: bool) -> Div {
    div()
        .pl(px(12.))
        .pr(px(if compact { 16. } else { 24. }))
        .when(!compact, |el| {
            el.border_2().border_color(transparent_black())
        })
        .flex()
        .items_center()
        .gap(px(12.))
}

struct Columns {
    index: AnyElement,
    title: AnyElement,
    album: Option<AnyElement>,
    actions: AnyElement,
    duration: AnyElement,
    size: Option<AnyElement>,
}

impl Columns {
    fn append(self, frame: Div) -> Div {
        let fixed = |width| div().w(px(width)).flex_shrink_0().flex().justify_center();
        frame
            .child(fixed(32.).child(self.index))
            .child(div().flex_1().min_w_0().child(self.title))
            .when_some(self.album, |row, album| {
                row.child(div().flex_1().min_w_0().truncate().child(album))
            })
            .child(fixed(48.).child(self.actions))
            .child(fixed(64.).child(self.duration))
            .when_some(self.size, |row, size| row.child(fixed(64.).child(size)))
    }
}

pub fn row_height(cx: &App) -> f32 {
    if is_compact(cx) { 56. } else { 88. }
}
pub fn cover_edge(cx: &App) -> f32 {
    if is_compact(cx) { 36. } else { 48. }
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
    let compact = is_compact(cx);
    let label = |text| crate::typography::label(text).into_any_element();
    Columns {
        index: div().child("#").into_any_element(),
        title: div().pl(px(6.)).child(title).into_any_element(),
        album: album.then(|| label(crate::tr!("account.albums"))),
        actions: label(crate::tr!("downloads.actions")),
        duration: label(crate::tr!("assets.duration")),
        size: size.then(|| label(crate::tr!("downloads.size"))),
    }
    .append(
        column_frame(compact)
            .h(px(if compact { 36. } else { 40. }))
            .flex_shrink_0()
            .ml(px(LIST_MARGIN))
            .mr(px(LIST_MARGIN + crate::controls::SCROLLBAR_WIDTH))
            .text_color(tint(crate::theme::colors(cx).muted, 0.6)),
    )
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
        let compact = is_compact(cx);
        let cover = cover_edge(cx);
        let colors = crate::theme::colors(cx);
        let wallpaper_active = crate::theme::wallpaper_active(cx);
        let pointer =
            window.use_keyed_state((self.id.clone(), "pointer"), cx, |_, _| (false, false));
        let (hovered, pressed) = *pointer.read(cx);
        let active = self.current && selection.is_none();
        let mut background: Hsla = if selection == Some(true) || active {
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
        if wallpaper_active {
            background.a *= if active || selection == Some(true) {
                0.42
            } else if hovered || pressed {
                0.32
            } else if compact {
                0.
            } else {
                0.22
            };
        }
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
        let ink = if active { colors.accent } else { colors.ink };
        let id = self.id.clone();
        let hover = pointer.clone();
        let down = pointer.clone();
        let up = pointer.clone();
        let activate = std::rc::Rc::new(activate);
        let check_action = activate.clone();
        let index = div()
            .id((id.clone(), "play"))
            .w_full()
            .flex()
            .justify_center()
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(if active { colors.accent } else { colors.muted }));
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
            let reveal = motion::transition(
                (id.clone(), "play-icon"),
                if hovered { 1. } else { 0. },
                standard(300),
                window,
                cx,
            );
            index
                .relative()
                .items_center()
                .child(
                    div()
                        .opacity(1. - reveal)
                        .when(active, |el| el.child(icon(Icon::Music, 20., ink)))
                        .when(!active, |el| el.child(self.number.to_string())),
                )
                .when(reveal > 0., |el| {
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(reveal)
                            .child(icon(Icon::Play, 20. * (0.8 + 0.2 * reveal), ink)),
                    )
                })
                .on_click(move |event, window, cx| {
                    activate(event, window, cx);
                    cx.stop_propagation();
                })
        };
        div()
            .id(id.clone())
            .font(app_font(cx))
            .h(px(row_height(cx)))
            .px(px(LIST_MARGIN))
            .pb(px(if compact { 0. } else { 12. }))
            .child(
                self.columns(
                    index.into_any_element(),
                    compact,
                    active,
                    selection,
                    cover,
                    colors,
                )
                .append(column_frame(compact))
                .id((id.clone(), "card"))
                .h(px(if compact { 56. } else { 76. }))
                .rounded(px(if compact { 8. } else { 12. }))
                .border_color(tint(colors.accent, border))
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
                }),
            )
    }

    fn columns(
        self,
        index: AnyElement,
        compact: bool,
        active: bool,
        selection: Option<bool>,
        cover: f32,
        colors: crate::theme::Colors,
    ) -> Columns {
        let title = div()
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
                            .text_color(rgb(if active { colors.accent } else { colors.ink }))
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
                                tint(colors.accent, 0.7)
                            } else {
                                rgb(colors.muted).into()
                            })
                            .child(self.subtitle),
                    ),
            );
        let metric = |value| {
            div()
                .text_color(rgb(colors.muted))
                .child(value)
                .into_any_element()
        };
        Columns {
            index,
            title: title.into_any_element(),
            album: self.album.map(|album| {
                div()
                    .text_color(if active {
                        tint(colors.accent, 0.7)
                    } else {
                        rgb(colors.ink).into()
                    })
                    .child(album)
                    .into_any_element()
            }),
            actions: div()
                .when(selection.is_none(), |el| el.child(self.like))
                .into_any_element(),
            duration: metric(self.duration),
            size: self.size.map(metric),
        }
    }
}
