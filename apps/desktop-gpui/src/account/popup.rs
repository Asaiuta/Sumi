use super::*;
use crate::{
    assets::{Icon, icon},
    controls::{ActionButton, reveal, standard, tint},
    ncm::Kind,
    theme::tokens,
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
        let Some(primary) = self.primary_signed_in_platform() else {
            return;
        };
        if !self.platform_signed_in(self.platform) {
            self.platform = primary;
        }
        self.panel_entered = Instant::now();
        self.popup_restore.capture(window, cx);
        self.popup_open = true;
        window.focus(&self.popup_focus, cx);
        if self.platform == data::AccountPlatform::Ncm
            && let Some(user) = self.active_user_id()
        {
            self.request(data::Job::Summary((user, self.revision())), cx);
        } else {
            cx.notify();
        }
    }

    fn close_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup_open = false;
        let owns_focus = self.popup_focus.contains_focused(window, cx);
        if let Some(focus) = self.popup_restore.take_if(owns_focus) {
            window.focus(&focus, cx);
        } else if owns_focus {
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
        let popup = Popup::new("account-popup", trigger)
            .anchor(Anchor::TopRight)
            .offset(px(6.))
            .when(presence.should_render(), |popup| {
                popup.content(self.popup_content(presence.progress, window, cx))
            });
        div()
            .relative()
            .child(popup)
            .child(self.trigger_bounds.measure())
            .into_any_element()
    }

    fn popup_content(
        &self,
        progress: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = crate::theme::colors(cx);
        let rail = self.platform_rail(super::view::PlatformRail::Popup, 1., window, cx);
        let body = self.animate_panel(self.popup_platform_body(window, cx), 1., window, cx);

        div()
            .id("account-content")
            .role(Role::Dialog)
            .track_focus(&self.popup_focus)
            .w(px(244.))
            .rounded(px(12.))
            .overflow_hidden()
            .shadow_lg()
            .border_1()
            .border_color(tint(colors.border, 0.3))
            .bg(rgb(colors.bright))
            .font(crate::theme::app_font(cx))
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(rgb(colors.ink))
            .flex()
            .items_stretch()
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
                if !this.trigger_bounds.contains(event.position) {
                    this.close_popup(window, cx);
                }
            }))
            .child(rail)
            .child(body)
    }

    fn popup_platform_body(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        match self.platform {
            data::AccountPlatform::Ncm => {
                if data::active(&self.accounts).is_some() {
                    self.popup_ncm_signed_in(window, cx)
                } else {
                    self.popup_signed_out(data::AccountPlatform::Ncm, cx)
                }
            }
            data::AccountPlatform::Kugou => {
                if self
                    .active_provider_summary(AccountProvider::Kugou)
                    .is_some()
                {
                    self.popup_provider_signed_in(
                        data::AccountPlatform::Kugou,
                        AccountProvider::Kugou,
                        window,
                        cx,
                    )
                } else {
                    self.popup_signed_out(data::AccountPlatform::Kugou, cx)
                }
            }
            data::AccountPlatform::Qq => {
                if self.active_provider_summary(AccountProvider::Qq).is_some() {
                    self.popup_provider_signed_in(
                        data::AccountPlatform::Qq,
                        AccountProvider::Qq,
                        window,
                        cx,
                    )
                } else {
                    self.popup_signed_out(data::AccountPlatform::Qq, cx)
                }
            }
        }
    }

    fn popup_ncm_signed_in(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let account = data::active(&self.accounts);
        let level = account.and_then(|account| account.level);
        let vip = account
            .and_then(|account| account.vip_type)
            .is_some_and(|vip| vip > 0);
        let name = account.and_then(|a| a.nickname.clone()).unwrap_or_default();
        let image = account
            .and_then(|a| a.avatar_url.as_ref())
            .and_then(|url| self.client.covers.get(url, 48., window));
        let divider = || div().w_full().h(px(1.)).bg(tint(colors.ink, 0.1));

        div()
            .flex_1()
            .min_w_0()
            .p(px(12.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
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
                        None => icon(Icon::User, 20., colors.muted).into_any_element(),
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
            .when(level.is_some() || vip, |panel| {
                use crate::theme::tokens::{WARNING, WARNING_INK};
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when_some(level, |badges, level| {
                            badges.child(
                                div()
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded_full()
                                    .bg(tint(WARNING, 0.15))
                                    .text_color(rgb(WARNING_INK))
                                    .text_size(px(10.))
                                    .line_height(px(10.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(label(format!("Lv.{level}"))),
                            )
                        })
                        .when(vip, |badges| badges.child(Self::vip_badge())),
                )
            })
            .child(divider())
            .child(
                div().w_full().flex().items_stretch().gap(px(4.)).children(
                    [
                        (
                            Kind::Playlist,
                            crate::tr!("account.playlists"),
                            self.counts.playlists,
                            Icon::ListMusic,
                        ),
                        (
                            Kind::Album,
                            crate::tr!("account.albums"),
                            self.counts.albums,
                            Icon::Disc,
                        ),
                        (
                            Kind::Artist,
                            crate::tr!("account.artists"),
                            self.counts.artists,
                            Icon::UserRound,
                        ),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (kind, name, count, icon_kind))| {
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
                            .px(px(6.))
                            .rounded(px(8.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.))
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
                                    .path(icon_kind.path())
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
            .child(self.popup_logout_button(data::AccountPlatform::Ncm, cx))
    }

    fn popup_provider_signed_in(
        &self,
        platform: data::AccountPlatform,
        provider: AccountProvider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = crate::theme::colors(cx);
        let account = self.active_provider_summary(provider);
        let name = account
            .and_then(|a| a.nickname.clone())
            .or_else(|| account.map(|a| a.account_id.clone()))
            .unwrap_or_default();
        let subtitle = match (provider, account) {
            (AccountProvider::Kugou, Some(a)) => {
                let edition = match KugouAccountEdition::parse(&a.edition) {
                    Some(KugouAccountEdition::Standard) => {
                        crate::tr!("account.provider_kugou_standard")
                    }
                    _ => crate::tr!("account.provider_kugou_lite"),
                };
                format!("{} · {edition}", a.account_id)
            }
            (AccountProvider::Qq, Some(a)) => format!("UIN: {}", a.account_id),
            (_, None) => String::new(),
        };
        let avatar = account
            .and_then(|a| a.avatar_url.as_deref())
            .and_then(|url| self.client.covers.get(url, 48., window));
        let divider = || div().w_full().h(px(1.)).bg(tint(colors.ink, 0.1));

        div()
            .flex_1()
            .min_w_0()
            .p(px(12.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .size(px(48.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(tint(colors.ink, 0.1))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(match avatar {
                        Some(image) => img(image).size_full().rounded_full().into_any_element(),
                        None => icon(platform.icon(), 20., colors.muted).into_any_element(),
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
            .child(
                div()
                    .w_full()
                    .text_center()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(rgb(colors.muted))
                    .child(label(subtitle)),
            )
            .child(
                div()
                    .px(px(8.))
                    .py(px(2.))
                    .rounded_full()
                    .bg(tint(tokens::SUCCESS, 0.14))
                    .text_color(rgb(tokens::SUCCESS))
                    .text_size(px(10.))
                    .line_height(px(12.))
                    .child(label(crate::tr!("account.signed_in_badge"))),
            )
            .child(divider())
            .child(
                ActionButton::labeled(
                    "popup-provider-refresh",
                    crate::tr!("account.provider_refresh_session"),
                    30.,
                )
                .icon(Icon::Refresh)
                .w_full()
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.popup_open {
                        this.request(data::Job::RefreshProvider(provider), cx);
                    }
                })),
            )
            .child(self.popup_logout_button(platform, cx))
    }

    fn popup_signed_out(&self, platform: data::AccountPlatform, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let divider = || div().w_full().h(px(1.)).bg(tint(colors.ink, 0.1));
        div()
            .flex_1()
            .min_w_0()
            .p(px(12.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(
                div()
                    .size(px(44.))
                    .rounded_full()
                    .bg(tint(colors.ink, 0.06))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(platform.icon(), 20., colors.muted)),
            )
            .child(
                div()
                    .w_full()
                    .text_center()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label(crate::i18n::text(platform.label_key()))),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(colors.muted))
                    .child(label(crate::tr!("account.not_signed_in_badge"))),
            )
            .child(divider())
            .child(
                ActionButton::labeled(
                    "popup-platform-qr",
                    crate::tr!("account.provider_qr_login"),
                    32.,
                )
                .primary()
                .w_full()
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.popup_open {
                        this.close_popup(window, cx);
                        this.open_platform(platform, false, window, cx);
                    }
                })),
            )
            .child(
                ActionButton::labeled(
                    "popup-platform-manual",
                    crate::tr!("account.manual_cookie"),
                    30.,
                )
                .w_full()
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.popup_open {
                        this.close_popup(window, cx);
                        this.open_platform(platform, true, window, cx);
                    }
                })),
            )
    }

    fn popup_logout_button(
        &self,
        platform: data::AccountPlatform,
        cx: &mut Context<Self>,
    ) -> ActionButton {
        ActionButton::labeled("account-logout", crate::tr!("account.sign_out"), 30.)
            .icon(Icon::LogOut)
            .w_full()
            .disabled(self.busy)
            .on_click(cx.listener(move |this, _, window, cx| {
                if !this.popup_open {
                    return;
                }
                this.close_popup(window, cx);
                this.logout_confirm = Some(platform);
                this.restore_focus.capture(window, cx);
                window.focus(&this.logout_focus, cx);
                cx.notify();
            }))
    }

    pub(super) fn logout_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> crate::confirmation::Confirmation {
        let view = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "account-logout-confirm",
            self.logout_confirm.is_some(),
            crate::tr!("account.sign_out"),
            crate::tr!("account.sign_out_of_the_current_account"),
            self.logout_focus.clone(),
            move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    let target = this.logout_confirm.take();
                    this.restore_focus
                        .restore_if_owned_by(&this.logout_focus, window, cx);
                    if confirmed && let Some(platform) = target {
                        this.request(data::Job::Logout(platform), cx);
                    }
                    cx.notify();
                });
            },
        )
        .warning()
    }
}
