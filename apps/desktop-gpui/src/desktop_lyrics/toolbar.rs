use super::*;
use crate::assets::Icon;
use crate::theme::tokens;
use crate::{
    controls::{RgbTransition, ease, tint},
    typography::label,
};
use gpui_kit::base::Button;

#[derive(Clone, Copy)]
enum Action {
    Main,
    Previous,
    Play,
    Next,
    Settings,
    Lock,
    Close,
}

impl DesktopLyric {
    fn button(
        &self,
        id: &'static str,
        glyph: Icon,
        action: Action,
        opacity: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hovered = window.use_keyed_state((ElementId::from(id), "hover"), cx, |_, _| false);
        let fill = motion::transition(
            (id, "fill"),
            if *hovered.read(cx) { 0.2 } else { 0. },
            ease(150),
            window,
            cx,
        );
        let lock = matches!(action, Action::Lock);
        let logo = matches!(action, Action::Main);
        let glyph = if logo {
            let active = *hovered.read(cx);
            let disc = motion::transition(
                "desktop-logo-disc",
                RgbTransition(if active {
                    rgb(tokens::desktop_lyrics::LOGO_DISC)
                } else {
                    tint(tokens::WHITE, 0.3).into()
                }),
                ease(250),
                window,
                cx,
            )
            .0;
            let note = motion::transition(
                "desktop-logo-note",
                RgbTransition(rgb(if active {
                    tokens::desktop_lyrics::LOGO_NOTE
                } else {
                    tokens::WHITE
                })),
                ease(250),
                window,
                cx,
            )
            .0;
            div()
                .relative()
                .size(px(24.))
                .child(
                    svg()
                        .absolute()
                        .inset_0()
                        .size_full()
                        .path(Icon::BrandDisc.path())
                        .text_color(disc),
                )
                .child(
                    svg()
                        .absolute()
                        .inset_0()
                        .size_full()
                        .path(Icon::BrandNote.path())
                        .text_color(note),
                )
                .into_any_element()
        } else {
            svg()
                .path(glyph.path())
                .size(px(20.))
                .text_color(rgb(tokens::WHITE))
                .into_any_element()
        };
        let unlock_bounds = self.unlock_bounds.clone();
        Button::new(id)
            .relative()
            .size(px(if lock { 40. } else { 36. }))
            .flex_shrink_0()
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(tint(tokens::WHITE, fill))
            .opacity(opacity)
            .disabled(self.style.locked && !lock)
            .active(|el| el.bg(tint(tokens::WHITE, 0.3)))
            .on_hover(move |v, _, cx| {
                hovered.update(cx, |h, cx| {
                    *h = *v;
                    cx.notify();
                })
            })
            .child(glyph)
            .when(lock, |button| {
                button.child(
                    canvas(
                        move |bounds, _, _| unlock_bounds.set(Some(bounds)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .on_click(cx.listener(move |_, _, _, cx| match action {
                Action::Main => {
                    cx.defer(|cx| crate::actions::dispatch(crate::actions::Action::ShowWindow, cx))
                }
                Action::Settings => cx.defer(|cx| {
                    crate::actions::dispatch(crate::actions::Action::DesktopLyricsSettings, cx)
                }),
                Action::Previous | Action::Next | Action::Play => crate::actions::dispatch(
                    crate::actions::Action::Shortcut(match action {
                        Action::Previous => crate::shortcuts::Action::Previous,
                        Action::Next => crate::shortcuts::Action::Next,
                        _ => crate::shortcuts::Action::TogglePlay,
                    }),
                    cx,
                ),
                Action::Lock => {
                    preferences::change(cx, |p| p.desktop_lyric.locked = !p.desktop_lyric.locked)
                }
                Action::Close => {
                    preferences::change(cx, |p| p.desktop_lyric.enabled = false);
                    cx.defer(crate::external_lyrics::sync);
                }
            }))
    }
    fn persistent_info(&self, title: &str, opacity: f32) -> Div {
        let info = div()
            .min_w_0()
            .max_w_full()
            .flex()
            .flex_col()
            .when(self.style.background_mask, |el| {
                el.px(px(self.style.font_size * 0.4))
                    .py(px(4.))
                    .rounded(px(6.))
                    .bg(tint(self.style.mask.rgb, self.style.mask.alpha))
            })
            .child(
                div()
                    .truncate()
                    .text_size(px(14.))
                    .line_height(px(16.8))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label(title.to_owned())),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(12.))
                    .line_height(px(14.4))
                    .text_color(tint(tokens::WHITE, 0.7))
                    .child(label(self.playback.artist.clone())),
            );
        div()
            .absolute()
            .inset_0()
            .px(px(24.))
            .flex()
            .items_center()
            .opacity(1. - opacity)
            .when(
                matches!(
                    self.style.alignment,
                    crate::preferences::DesktopAlignment::Center
                        | crate::preferences::DesktopAlignment::Alternating
                ),
                |el| el.justify_center(),
            )
            .when(
                self.style.alignment == crate::preferences::DesktopAlignment::Right,
                |el| el.justify_end(),
            )
            .child(info)
    }
    pub(super) fn toolbar(&self, opacity: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let title = if self.playback.title.is_empty() {
            super::WINDOW_TITLE
        } else {
            &self.playback.title
        };
        let lock_opacity = motion::transition(
            "desktop-unlock",
            if self.hovered { 1. } else { 0. },
            ease(200),
            window,
            cx,
        );
        if opacity <= 0. && lock_opacity <= 0. {
            return div()
                .relative()
                .w_full()
                .h(px(super::TOOLBAR_HEIGHT))
                .when(self.style.song_info, |el| {
                    el.child(self.persistent_info(title, opacity))
                });
        }
        let left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(self.button(
                "desktop-main",
                Icon::BrandNote,
                Action::Main,
                opacity,
                window,
                cx,
            ))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .opacity(opacity)
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.))
                            .line_height(px(16.9))
                            .font_weight(FontWeight::MEDIUM)
                            .child(label(title.to_owned())),
                    )
                    .when(!self.playback.title.is_empty(), |el| {
                        el.child(
                            div()
                                .mt(px(2.))
                                .truncate()
                                .text_size(px(11.))
                                .line_height(px(14.3))
                                .text_color(tint(tokens::WHITE, 0.7))
                                .child(label(self.playback.artist.clone())),
                        )
                    }),
            );
        let center = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(self.button(
                "desktop-previous",
                Icon::SkipBack,
                Action::Previous,
                opacity,
                window,
                cx,
            ))
            .child(self.button(
                "desktop-play",
                if self.playback.playing {
                    Icon::Pause
                } else {
                    Icon::Play
                },
                Action::Play,
                opacity,
                window,
                cx,
            ))
            .child(self.button(
                "desktop-next",
                Icon::SkipForward,
                Action::Next,
                opacity,
                window,
                cx,
            ));
        let right = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(6.))
            .child(self.button(
                "desktop-settings",
                Icon::Settings,
                Action::Settings,
                opacity,
                window,
                cx,
            ))
            .child(self.button(
                "desktop-lock",
                if self.style.locked {
                    Icon::Unlock
                } else {
                    Icon::Lock
                },
                Action::Lock,
                if self.style.locked {
                    lock_opacity
                } else {
                    opacity
                },
                window,
                cx,
            ))
            .child(self.button(
                "desktop-close",
                Icon::Close,
                Action::Close,
                opacity,
                window,
                cx,
            ));
        div()
            .relative()
            .w_full()
            .h(px(super::TOOLBAR_HEIGHT))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .when(self.style.song_info, |el| {
                el.child(self.persistent_info(title, opacity))
            })
            .child(left)
            .child(center)
            .child(right)
    }
}
