use super::*;
use crate::assets::{Icon, icon};
use crate::modal::Presentation;
use crate::theme::tokens;
use crate::{
    controls::{ActionButton, RgbTransition, standard, tint},
    theme,
    typography::label,
};
use gpui_kit::{
    base::{
        Dialog, Placement, Tab, Tabs,
        motion::{self, Easing},
    },
    component::{Icon as ComponentIcon, Sizable, input::Textarea, spinner::Spinner},
    prelude::FluentBuilder,
};

pub(super) enum PlatformRail {
    Popup,
    Dialog,
}

impl AccountView {
    pub(super) fn platform_rail(
        &self,
        mode: PlatformRail,
        scale: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = theme::colors(cx);
        let unit = |v: f32| px(v * scale);
        let labeled = matches!(mode, PlatformRail::Dialog);
        let (id_prefix, width) = match mode {
            PlatformRail::Popup => ("account-popup-rail", 50.),
            PlatformRail::Dialog => (
                "account-dialog-rail",
                match crate::i18n::Locale::current() {
                    crate::i18n::Locale::Chinese => 138.,
                    crate::i18n::Locale::English => 196.,
                },
            ),
        };
        let item_edge = 36.;
        let item_gap = 6.;
        let step = item_edge + item_gap;
        let indicator_top = motion::transition(
            (id_prefix, "indicator-top"),
            self.platform.index() as f32 * step + 7.,
            standard(250),
            window,
            cx,
        );

        let rail_id = ElementId::Name(id_prefix.into());
        let mut tabs = Tabs::new((rail_id, "tabs"))
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .gap(unit(item_gap))
            .child(
                div()
                    .absolute()
                    .left(unit(-6.))
                    .top(unit(indicator_top))
                    .w(unit(3.))
                    .h(unit(22.))
                    .rounded_full()
                    .bg(rgb(colors.accent)),
            );

        for platform in data::AccountPlatform::ALL {
            let index = platform.index();
            let item_id = ElementId::from((id_prefix, index));
            let selected = self.platform == platform;
            let signed_in = self.platform_signed_in(platform);
            let title = crate::i18n::text(platform.label_key());
            let hover_key = ElementId::from((item_id.clone(), "hover"));
            let (hover, _) = crate::surface::hover_progress(
                hover_key,
                (item_id.clone(), "hover-val").into(),
                0. ..=1.,
                None,
                200,
                window,
                cx,
            );
            let hovered = *hover.read(cx);
            let fill = motion::transition(
                (item_id.clone(), "fill"),
                RgbTransition(
                    if selected {
                        tint(colors.accent, 0.14)
                    } else {
                        tint(colors.ink, if hovered { 0.08 } else { 0. })
                    }
                    .into(),
                ),
                standard(250),
                window,
                cx,
            )
            .0;
            let ink = motion::transition(
                (item_id.clone(), "ink"),
                RgbTransition(
                    if selected {
                        tint(colors.accent, 1.)
                    } else {
                        tint(colors.muted, if hovered { 0.95 } else { 0.72 })
                    }
                    .into(),
                ),
                standard(250),
                window,
                cx,
            )
            .0;
            let badge_opacity = motion::transition(
                (item_id.clone(), "signed-dot"),
                if signed_in { 1. } else { 0. },
                standard(200),
                window,
                cx,
            );

            let tab = Tab::new((item_id.clone(), "tab"))
                .selected(selected)
                .set_position(index + 1, data::AccountPlatform::ALL.len())
                .accessibility_label(title)
                .w(unit(if labeled { width - 14. } else { item_edge }))
                .h(unit(item_edge))
                .rounded(unit(10.))
                .relative()
                .flex()
                .items_center()
                .when(!labeled, |el| el.justify_center())
                .when(labeled, |el| el.px(unit(10.)).gap(unit(8.)))
                .cursor_pointer()
                .bg(fill)
                .child(
                    svg()
                        .path(platform.icon().path())
                        .size(unit(20.))
                        .flex_shrink_0()
                        .text_color(ink),
                )
                .when(labeled, |el| {
                    el.child(
                        div()
                            .text_size(unit(13.))
                            .line_height(unit(18.))
                            .text_color(ink)
                            .whitespace_nowrap()
                            .child(label(title)),
                    )
                })
                .when(badge_opacity > 0.01, |el| {
                    el.child(
                        div()
                            .absolute()
                            .right(unit(if labeled { 6. } else { 4. }))
                            .bottom(unit(if labeled { 14.5 } else { 4. }))
                            .size(unit(7.))
                            .rounded_full()
                            .border(unit(1.5))
                            .border_color(rgb(colors.surface))
                            .bg(rgb(tokens::SUCCESS))
                            .opacity(badge_opacity),
                    )
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_platform(platform, window, cx);
                }));

            let hover_overlay = div()
                .id((item_id.clone(), "hover-region"))
                .absolute()
                .inset_0()
                .on_hover(move |value, _, cx| crate::surface::set_hover(&hover, *value, cx));

            let tab = tab.child(hover_overlay);
            tabs = if labeled {
                tabs.child(tab)
            } else {
                tabs.child(crate::tooltip::hint(
                    (item_id, "hint"),
                    tab,
                    title,
                    Placement::Right,
                    window,
                    cx,
                ))
            };
        }

        div()
            .w(unit(width))
            .flex_shrink_0()
            .py(unit(if labeled { 20. } else { 12. }))
            .px(unit(6.))
            .bg(tint(colors.ink, 0.035))
            .border_r(unit(1.))
            .border_color(tint(colors.ink, 0.08))
            .flex()
            .flex_col()
            .items_center()
            .child(tabs)
    }

    /// Smooth entrance transition when switching between platforms in either
    /// the signed-in popup or the login dialog.
    pub(super) fn animate_panel(
        &self,
        content: Div,
        scale: f32,
        window: &mut Window,
        cx: &App,
    ) -> Div {
        let reduced = cx.reduce_motion();
        let duration = if reduced { 0.12 } else { 0.22 };
        let elapsed = self.panel_entered.elapsed().as_secs_f32();
        let raw = (elapsed / duration).clamp(0., 1.);
        if raw < 1. {
            window.request_animation_frame();
        }
        let progress = if reduced {
            Easing::Ease.sample(raw)
        } else {
            Easing::CubicBezier {
                x1: 0.25,
                y1: 0.46,
                x2: 0.45,
                y2: 0.94,
            }
            .sample(raw)
        };
        content.opacity(progress).relative().top(px(if reduced {
            0.
        } else {
            6. * (1. - progress) * scale
        }))
    }

    fn panel_content(&self, p: &Presentation, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let inner = if self.platform_signed_in(self.platform) && !self.relogin_qr {
            self.signed_in_content(p, window, cx)
        } else {
            self.qr_content(p, window, cx)
        };
        self.animate_panel(inner, p.scale, window, cx)
    }

    fn signed_in_content(
        &self,
        p: &Presentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = theme::colors(cx);
        let platform = self.platform;
        let (name, subtitle, avatar_url, vip, level) = match platform {
            data::AccountPlatform::Ncm => {
                let account = data::active(&self.accounts);
                let name = account
                    .and_then(|a| a.nickname.clone())
                    .or_else(|| account.map(|a| a.user_id.to_string()))
                    .unwrap_or_default();
                let subtitle = account
                    .map(|a| format!("ID: {}", a.user_id))
                    .unwrap_or_default();
                let avatar = account.and_then(|a| a.avatar_url.clone());
                let vip = account.and_then(|a| a.vip_type).is_some_and(|v| v > 0);
                let level = account.and_then(|a| a.level);
                (name, subtitle, avatar, vip, level)
            }
            data::AccountPlatform::Kugou => {
                let account = self.active_provider_summary(AccountProvider::Kugou);
                let name = account
                    .and_then(|a| a.nickname.clone())
                    .or_else(|| account.map(|a| a.account_id.clone()))
                    .unwrap_or_default();
                let edition = account
                    .and_then(|a| KugouAccountEdition::parse(&a.edition))
                    .map(|ed| match ed {
                        KugouAccountEdition::Lite => crate::tr!("account.provider_kugou_lite"),
                        KugouAccountEdition::Standard => {
                            crate::tr!("account.provider_kugou_standard")
                        }
                    })
                    .unwrap_or_else(|| crate::tr!("account.provider_kugou_lite"));
                let subtitle = account
                    .map(|a| format!("ID: {} · {edition}", a.account_id))
                    .unwrap_or_default();
                let avatar = account.and_then(|a| a.avatar_url.clone());
                let vip = account.and_then(|a| a.vip_type).is_some_and(|v| v > 0);
                (name, subtitle, avatar, vip, None)
            }
            data::AccountPlatform::Qq => {
                let account = self.active_provider_summary(AccountProvider::Qq);
                let name = account
                    .and_then(|a| a.nickname.clone())
                    .or_else(|| account.map(|a| a.account_id.clone()))
                    .unwrap_or_default();
                let subtitle = account
                    .map(|a| format!("UIN: {}", a.account_id))
                    .unwrap_or_default();
                let avatar = account.and_then(|a| a.avatar_url.clone());
                let vip = account.and_then(|a| a.vip_type).is_some_and(|v| v > 0);
                (name, subtitle, avatar, vip, None)
            }
        };
        let avatar = avatar_url
            .as_deref()
            .and_then(|url| self.client.covers.get(url, 64., window));

        let mut actions = div()
            .mt(p.unit(8.))
            .flex()
            .flex_wrap()
            .justify_center()
            .gap(p.unit(8.));

        if platform != data::AccountPlatform::Ncm {
            let provider = match platform {
                data::AccountPlatform::Kugou => AccountProvider::Kugou,
                data::AccountPlatform::Qq => AccountProvider::Qq,
                data::AccountPlatform::Ncm => unreachable!(),
            };
            actions = actions
                .child(
                    ActionButton::labeled(
                        "account-provider-refresh",
                        crate::tr!("account.provider_refresh_session"),
                        32.,
                    )
                    .scaled(p.scale)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.request(data::Job::RefreshProvider(provider), cx);
                    })),
                )
                .child(
                    ActionButton::labeled(
                        "account-provider-rescan",
                        crate::tr!("account.provider_qr_login"),
                        32.,
                    )
                    .scaled(p.scale)
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.begin_relogin_qr(window, cx);
                    })),
                )
                .child(
                    ActionButton::labeled(
                        "account-provider-manual",
                        crate::tr!("account.manual_cookie"),
                        32.,
                    )
                    .scaled(p.scale)
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.manual(true, window, cx);
                    })),
                );
        }

        actions = actions.child(
            ActionButton::labeled(
                "account-platform-logout",
                crate::tr!("account.sign_out"),
                32.,
            )
            .icon(Icon::LogOut)
            .scaled(p.scale)
            .disabled(self.busy)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.request(data::Job::Logout(platform), cx);
            })),
        );

        div()
            .flex_1()
            .min_w_0()
            .px(p.unit(20.))
            .pt(p.unit(28.))
            .pb(p.unit(16.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(p.unit(12.))
            .child(
                div()
                    .size(p.unit(64.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(tint(colors.ink, 0.08))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(match avatar {
                        Some(image) => img(image).size_full().rounded_full().into_any_element(),
                        None => icon(platform.icon(), 26., colors.muted).into_any_element(),
                    }),
            )
            .child(
                div()
                    .text_size(p.unit(18.))
                    .line_height(p.unit(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label(name)),
            )
            .child(
                div()
                    .text_size(p.unit(12.))
                    .text_color(rgb(colors.muted))
                    .child(label(subtitle)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(p.unit(6.))
                    .child(
                        div()
                            .px(p.unit(8.))
                            .py(p.unit(2.))
                            .rounded_full()
                            .bg(tint(tokens::SUCCESS, 0.14))
                            .text_color(rgb(tokens::SUCCESS))
                            .text_size(p.unit(11.))
                            .child(label(crate::tr!("account.signed_in_badge"))),
                    )
                    .when_some(level, |row, lv| {
                        row.child(
                            div()
                                .px(p.unit(6.))
                                .py(p.unit(2.))
                                .rounded_full()
                                .bg(tint(tokens::WARNING, 0.15))
                                .text_color(rgb(tokens::WARNING_INK))
                                .text_size(p.unit(11.))
                                .child(label(format!("Lv.{lv}"))),
                        )
                    })
                    .when(vip && platform == data::AccountPlatform::Ncm, |row| {
                        row.child(Self::vip_badge())
                    }),
            )
            .when_some(self.error.clone(), |el, error| {
                el.child(
                    div()
                        .text_size(p.unit(12.))
                        .text_color(rgb(tokens::ERROR))
                        .child(label(error)),
                )
            })
            .child(actions)
    }

    fn qr_content(&self, p: &Presentation, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = theme::colors(cx);
        let platform = self.platform;
        let kugou_edition_label = match self.kugou_edition {
            KugouAccountEdition::Lite => crate::tr!("account.provider_kugou_lite"),
            KugouAccountEdition::Standard => crate::tr!("account.provider_kugou_standard"),
        };
        let qr_ready = self.image.is_some() && self.key.is_some();
        let qr_opacity = motion::transition(
            "account-qr-fade",
            if qr_ready { 1. } else { 0. },
            standard(220),
            window,
            cx,
        );

        div()
            .flex_1()
            .min_w_0()
            .px(p.unit(20.))
            .pt(p.unit(24.))
            .pb(p.unit(12.))
            .flex()
            .flex_col()
            .items_center()
            .gap(p.unit(14.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(p.unit(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(p.unit(8.))
                            .child(
                                svg()
                                    .path(platform.icon().path())
                                    .size(p.unit(20.))
                                    .text_color(rgb(colors.accent)),
                            )
                            .child(
                                div()
                                    .text_size(p.unit(18.))
                                    .line_height(p.unit(26.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(label(crate::tr!("account.provider_qr_login"))),
                            ),
                    ),
            )
            .child(
                div()
                    .mt(p.unit(4.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(p.unit(10.))
                    .child(
                        div()
                            .id("login-qr")
                            .size(p.unit(160.))
                            .p(p.unit(12.))
                            .rounded(p.unit(16.))
                            .bg(rgb(tokens::WHITE))
                            .border(p.unit(1.))
                            .border_color(tint(colors.ink, 0.12))
                            .overflow_hidden()
                            .relative()
                            .when_some(self.image.clone(), |el, image| {
                                el.child(img(image).size_full().opacity(qr_opacity))
                            })
                            .when(!qr_ready, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .justify_center()
                                        .gap(p.unit(8.))
                                        .bg(tint(tokens::WHITE, 0.92))
                                        .text_color(rgb(tokens::QR_INK))
                                        .when(self.busy, |box_el| {
                                            box_el.child(
                                                Spinner::new()
                                                    .icon(
                                                        ComponentIcon::default()
                                                            .path("icons/next/loading.svg"),
                                                    )
                                                    .with_size(p.unit(24.))
                                                    .color(tint(colors.accent, 0.8))
                                                    .ease(|progress| progress),
                                            )
                                        })
                                        .child(label(if self.busy {
                                            crate::tr!("account.loading")
                                        } else {
                                            crate::tr!("account.click_to_refresh")
                                        })),
                                )
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.busy && !this.web_login_open() && this.key.is_none() {
                                    this.request_qr(cx);
                                }
                            })),
                    )
                    .child(
                        div()
                            .text_size(p.unit(12.))
                            .line_height(p.unit(16.))
                            .text_color(rgb(colors.muted))
                            .child(label(crate::i18n::text(self.status))),
                    ),
            )
            .when_some(self.error.clone(), |el, error| {
                el.child(
                    div()
                        .text_size(p.unit(12.))
                        .text_color(rgb(tokens::ERROR))
                        .child(label(error)),
                )
            })
            .child(
                div()
                    .pt(p.unit(4.))
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .items_center()
                    .gap(p.unit(8.))
                    .when(
                        cfg!(windows) && platform == data::AccountPlatform::Ncm,
                        |row| {
                            #[cfg(windows)]
                            let row = row.child(
                                ActionButton::labeled(
                                    "login-web",
                                    crate::tr!("account.web_login"),
                                    32.,
                                )
                                .scaled(p.scale)
                                .fill(0.)
                                .hover_fill(0.08)
                                .on_click(cx.listener(|this, _, _, cx| this.start_web_login(cx))),
                            );
                            row
                        },
                    )
                    .when(platform == data::AccountPlatform::Kugou, |row| {
                        row.child(
                            ActionButton::labeled("login-kugou-edition", kugou_edition_label, 32.)
                                .scaled(p.scale)
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_kugou_edition(window, cx);
                                })),
                        )
                    })
                    .child(
                        ActionButton::labeled(
                            "login-manual",
                            crate::tr!("account.manual_cookie"),
                            32.,
                        )
                        .scaled(p.scale)
                        .fill(0.)
                        .hover_fill(0.08)
                        .on_click(cx.listener(|this, _, window, cx| this.manual(true, window, cx))),
                    ),
            )
    }

    fn manual_dialog(&self, p: &Presentation, window: &Window, cx: &mut Context<Self>) -> Dialog {
        let colors = theme::colors(cx);
        let view = cx.entity().downgrade();
        let open = self.open && self.manual;
        let hint = match self.platform {
            data::AccountPlatform::Ncm => {
                crate::tr!("account.only_the_music_u_field_from_your_cookie_is_needed_e_g_music_u")
            }
            data::AccountPlatform::Kugou => crate::tr!("account.provider_kugou_manual_hint"),
            data::AccountPlatform::Qq => crate::tr!("account.provider_qq_manual_hint"),
        };
        p.dialog(cx)
            .layer(1, open)
            .focus_handle(self.manual_focus.clone())
            .on_ok(move |_, _, _| open)
            .on_cancel(move |_, _, _| open)
            .request_close(move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if confirmed {
                        this.login(cx);
                    } else {
                        this.manual(false, window, cx);
                    }
                });
            })
            .popup(
                p.frame(crate::tr!("account.manual_cookie"), 420., false, window, cx)
                    .child(
                        div()
                            .px(p.unit(20.))
                            .flex()
                            .flex_col()
                            .gap(p.unit(12.))
                            .child(
                                div()
                                    .p(p.unit(12.))
                                    .rounded(p.unit(8.))
                                    .bg(tint(colors.accent, 0.08))
                                    .text_size(p.unit(12.))
                                    .line_height(p.unit(19.5))
                                    .child(label(hint)),
                            )
                            .child(
                                Textarea::new(&self.input)
                                    .h(p.unit(98.))
                                    .appearance(false)
                                    .px(p.unit(12.))
                                    .py(p.unit(8.))
                                    .rounded(p.unit(8.))
                                    .bg(tint(colors.ink, 0.08))
                                    .border(p.unit(1.))
                                    .border_color(tint(colors.ink, 0.2))
                                    .text_size(p.unit(14.))
                                    .line_height(p.unit(20.)),
                            )
                            .when_some(self.error.clone(), |el, error| {
                                el.child(
                                    div()
                                        .text_size(p.unit(12.))
                                        .text_color(rgb(tokens::ERROR))
                                        .child(label(error)),
                                )
                            }),
                    )
                    .child(
                        p.footer().child(p.cancel(false)).child(
                            ActionButton::labeled(
                                "manual-submit",
                                if self.busy {
                                    crate::tr!("account.signing_in")
                                } else {
                                    crate::tr!("account.sign_in")
                                },
                                36.,
                            )
                            .primary()
                            .scaled(p.scale)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.login(cx))),
                        ),
                    ),
            )
    }
}

impl Render for AccountView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Sample both lifetimes even when closed; the nested layer keeps its exit frames.
        let p = Presentation::sample("account-dialog", self.open, window, cx);
        let manual = Presentation::sample("account-manual", self.open && self.manual, window, cx);
        let mut root = div().absolute().child(self.logout_dialog(cx));
        if p.visible {
            let view = cx.entity().downgrade();
            let open = self.open && !self.manual;
            let rail = self.platform_rail(PlatformRail::Dialog, p.scale, window, cx);
            let content = self.panel_content(&p, window, cx);
            root = root.child(
                p.dialog(cx)
                    .layer(0, !manual.visible)
                    .focus_handle(self.focus.clone())
                    .on_ok(|_, _, _| false)
                    .on_cancel(move |_, _, _| open)
                    .request_close(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.close(window, cx));
                    })
                    .popup(
                        p.surface(512., window, cx)
                            .child(
                                div()
                                    .w_full()
                                    .min_h_0()
                                    .flex()
                                    .items_stretch()
                                    .child(rail)
                                    .child(
                                        div()
                                            .id("account-dialog-panel")
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_y_scroll()
                                            .child(content.min_h(p.unit(352.))),
                                    ),
                            )
                            .child(p.dismiss_button(false, cx)),
                    ),
            );
        }
        if manual.visible {
            root = root.child(self.manual_dialog(&manual, window, cx));
        }
        root
    }
}
