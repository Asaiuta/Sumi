use super::*;
use crate::{
    assets::icon,
    controls::{ActionButton, reveal, standard, tint},
    ncm::Kind,
    typography::label,
};
use gpui_kit::{
    base::{
        Button, Popup,
        motion::{self, Presence},
    },
    prelude::FluentBuilder,
};

impl AccountView {
    pub(super) fn toggle_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popup_open {
            self.close_popup(window, cx);
            return;
        }
        let Some(user) = self.active_user_id() else {
            return;
        };
        self.popup_restore = window.focused(cx);
        self.popup_open = true;
        window.focus(&self.popup_focus, cx);
        self.request(data::Job::Summary(user), cx);
    }
    fn close_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup_open = false;
        if let Some(focus) = self.popup_restore.take() {
            window.focus(&focus, cx);
        } else {
            window.blur(cx);
        }
        cx.notify();
    }
    pub(super) fn popup(
        &self,
        trigger: impl IntoElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let presence = Presence::new("account-popup-presence", self.popup_open)
            .transition(reveal(self.popup_open))
            .sample(window, cx);
        let view = cx.entity().downgrade();
        let popup = Popup::new("account-popup", trigger)
            .anchor(Anchor::TopRight)
            .offset(px(6.))
            .when(presence.should_render(), |popup| {
                popup.content(self.popup_content(presence.progress, window, cx))
            });
        div()
            .relative()
            .child(popup)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let _ = view.update(cx, |this, _| this.trigger_bounds = bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }
    fn popup_content(
        &self,
        progress: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = crate::theme::colors(cx);
        let account = self.accounts.active();
        let name = account.and_then(|a| a.nickname.clone()).unwrap_or_default();
        let image = account
            .and_then(|a| a.avatar_url.as_ref())
            .and_then(|url| self.client.covers.get(url, 48., window));
        let divider = || div().w_full().h(px(1.)).bg(tint(colors.ink, 0.1));
        div()
            .id("account-content")
            .role(Role::Dialog)
            .track_focus(&self.popup_focus)
            .w(px(160.))
            .p(px(12.))
            .rounded(px(12.))
            .shadow_lg()
            .bg(rgb(colors.bright))
            .font(crate::theme::app_font(cx))
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(rgb(colors.ink))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .relative()
            .top(px(6. * (1. - progress)))
            .opacity(progress)
            .occlude()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_popup(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                if !this.trigger_bounds.contains(&event.position) {
                    this.close_popup(window, cx);
                }
            }))
            .child(
                div()
                    .size(px(48.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(tint(colors.ink, 0.1))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(match image {
                        Some(image) => img(image).size_full().rounded_full().into_any_element(),
                        None => icon("account.current_account_signed_out", 20., colors.muted)
                            .into_any_element(),
                    }),
            )
            .child(
                div()
                    .w_full()
                    .text_center()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label(name)),
            )
            .child(divider())
            .child(
                div().w_full().flex().items_stretch().gap(px(4.)).children(
                    [
                        (
                            Kind::Playlist,
                            crate::tr!("account.playlists"),
                            self.counts.playlists,
                        ),
                        (
                            Kind::Album,
                            crate::tr!("account.albums"),
                            self.counts.albums,
                        ),
                        (
                            Kind::Artist,
                            crate::tr!("account.artists"),
                            self.counts.artists,
                        ),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (kind, name, count))| {
                        let hover =
                            window.use_keyed_state(("account-stat", i), cx, |_, _| (false, false));
                        let (hovered, pressed) = *hover.read(cx);
                        let down = hover.clone();
                        let up = hover.clone();
                        let outside = hover.clone();
                        let fill = motion::transition(
                            (ElementId::from(("account-stat", i)), "fill"),
                            if pressed {
                                0.12
                            } else if hovered {
                                0.08
                            } else {
                                0.
                            },
                            standard(200),
                            window,
                            cx,
                        );
                        let icon_color = motion::transition(
                            (ElementId::from(("account-stat", i)), "icon"),
                            tint(
                                if hovered { colors.accent } else { colors.muted },
                                if hovered { 1. } else { 0.7 },
                            ),
                            standard(200),
                            window,
                            cx,
                        );
                        let text_color = motion::transition(
                            (ElementId::from(("account-stat", i)), "text"),
                            tint(if hovered { colors.accent } else { colors.ink }, 1.),
                            standard(200),
                            window,
                            cx,
                        );
                        Button::new(("account-stat", i))
                            .accessibility_label(name)
                            .flex_1()
                            .min_w_0()
                            .py(px(6.))
                            .px(px(8.))
                            .rounded(px(8.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.))
                            .cursor_pointer()
                            .bg(tint(colors.ink, fill))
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
                            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                                outside.update(cx, |state, cx| {
                                    state.1 = false;
                                    cx.notify();
                                })
                            })
                            .child(
                                svg()
                                    .path(
                                        crate::assets::icon_path(if kind == Kind::Playlist {
                                            "account.play_queue"
                                        } else {
                                            name
                                        })
                                        .expect("account stat icon"),
                                    )
                                    .size(px(16.))
                                    .text_color(icon_color),
                            )
                            .child(
                                div()
                                    .line_height(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text_color)
                                    .child(count.to_string()),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.popup_open {
                                    this.close_popup(window, cx);
                                    cx.emit(OpenCollection(kind));
                                }
                            }))
                    }),
                ),
            )
            .child(divider())
            .child(
                ActionButton::labeled(
                    "account-logout",
                    crate::tr!("account.sign_out"),
                    "account.sign_out",
                    32.,
                )
                .w_full()
                .disabled(self.busy)
                .on_click(cx.listener(|this, _, window, cx| {
                    if !this.popup_open {
                        return;
                    }
                    this.close_popup(window, cx);
                    this.logout_confirm = true;
                    this.restore_focus = window.focused(cx);
                    window.focus(&this.logout_focus, cx);
                    cx.notify();
                })),
            )
    }
    pub(super) fn logout_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> crate::confirmation::Confirmation {
        let view = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "account-logout-confirm",
            self.logout_confirm,
            crate::tr!("account.sign_out"),
            crate::tr!("account.sign_out_of_the_current_account"),
            self.logout_focus.clone(),
            move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.logout_confirm = false;
                    if let Some(focus) = this.restore_focus.take() {
                        window.focus(&focus, cx);
                    }
                    if confirmed {
                        this.request(data::Job::Logout, cx);
                    }
                    cx.notify();
                });
            },
        )
        .warning()
    }
}
