use super::*;
use crate::theme::tokens;
use crate::{
    controls::{ActionButton, tint},
    theme,
    typography::label,
};
use gpui_kit::{
    base::{
        Dialog,
        actions::Cancel,
        motion::{Easing, Presence, Transition},
    },
    component::input::Textarea,
    prelude::FluentBuilder,
};

impl AccountView {
    fn qr_content(&self, cx: &mut Context<Self>) -> Div {
        let colors = theme::colors(cx);
        div()
            .px(px(20.))
            .pt(px(28.))
            .pb(px(12.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        svg()
                            .path("icons/next/brand.svg")
                            .size(px(48.))
                            .text_color(rgb(colors.accent)),
                    )
                    .child(
                        div()
                            .text_size(px(20.))
                            .line_height(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("SPlayer-Next"),
                    ),
            )
            .child(
                div()
                    .mt(px(16.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .id("login-qr")
                            .size(px(160.))
                            .p(px(12.))
                            .rounded(px(16.))
                            .bg(rgb(tokens::WHITE))
                            .border_1()
                            .border_color(tint(colors.ink, 0.12))
                            .overflow_hidden()
                            .relative()
                            .when_some(self.image.clone(), |el, image| {
                                el.child(img(image).size_full())
                            })
                            .when(self.image.is_none() || self.key.is_none(), |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(tint(tokens::WHITE, 0.9))
                                        .text_color(rgb(tokens::QR_INK))
                                        .child(label(if self.busy {
                                            crate::tr!("account.loading")
                                        } else {
                                            crate::tr!("account.click_to_refresh")
                                        })),
                                )
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.busy && this.key.is_none() {
                                    this.request(data::Job::Create, cx);
                                }
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(rgb(colors.muted))
                            .child(label(crate::i18n::text(self.status))),
                    ),
            )
            .when_some(self.error.clone(), |el, error| {
                el.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(tokens::ERROR))
                        .child(label(error)),
                )
            })
            .child(
                div()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        ActionButton::labeled(
                            "login-browser",
                            crate::tr!("account.auto_fetch"),
                            "",
                            32.,
                        )
                        .fill(0.)
                        .hover_fill(0.08)
                        .disabled(true),
                    )
                    .child(div().w(px(1.)).h(px(12.)).bg(tint(colors.border, 0.4)))
                    .child(
                        ActionButton::labeled(
                            "login-manual",
                            crate::tr!("account.manual_cookie"),
                            "",
                            32.,
                        )
                        .fill(0.)
                        .hover_fill(0.08)
                        .on_click(cx.listener(|this, _, window, cx| this.manual(true, window, cx))),
                    ),
            )
    }

    fn manual_dialog(&self, cx: &mut Context<Self>) -> Dialog {
        let colors = theme::colors(cx);
        let view = cx.entity().downgrade();
        Dialog::new(cx)
            .layer(1, true)
            .focus_handle(self.manual_focus.clone())
            .request_close(move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if confirmed {
                        this.login(cx);
                    } else {
                        this.manual(false, window, cx);
                    }
                });
            })
            .backdrop(div().size_full().bg(tint(tokens::BLACK, 0.4)))
            .popup(
                div()
                    .font(theme::app_font(cx))
                    .w(px(420.))
                    .rounded(px(12.))
                    .bg(rgb(colors.surface))
                    .border_1()
                    .border_color(tint(colors.border, 0.3))
                    .text_color(rgb(colors.ink))
                    .shadow_xl()
                    .relative()
                    .occlude()
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(20.))
                            .pt(px(16.))
                            .pb(px(12.))
                            .text_size(px(18.))
                            .line_height(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label(crate::tr!("account.manual_cookie"))),
                    )
                    .child(
                        div()
                            .px(px(20.))
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .child(
                                div()
                                    .p(px(12.))
                                    .rounded(px(8.))
                                    .bg(tint(colors.accent, 0.08))
                                    .text_size(px(12.))
                                    .line_height(px(19.5))
                                    .child(label(
                                        crate::tr!("account.only_the_music_u_field_from_your_cookie_is_needed_e_g_music_u"),
                                    )),
                            )
                            .child(
                                Textarea::new(&self.input)
                                    .h(px(98.))
                                    .appearance(false)
                                    .px(px(12.))
                                    .py(px(8.))
                                    .rounded(px(8.))
                                    .bg(tint(colors.ink, 0.08))
                                    .border_1()
                                    .border_color(tint(colors.ink, 0.2))
                                    .text_size(px(14.)),
                            )
                            .when_some(self.error.clone(), |el, error| {
                                el.child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(tokens::ERROR))
                                        .child(label(error)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .px(px(20.))
                            .pt(px(12.))
                            .pb(px(16.))
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                ActionButton::labeled("manual-cancel", crate::tr!("account.cancel"), "", 36.)
                                    .fill(0.05)
                                    .hover_fill(0.1)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.manual(false, window, cx)
                                    })),
                            )
                            .child(
                                ActionButton::labeled(
                                    "manual-submit",
                                    if self.busy { crate::tr!("account.signing_in") } else { crate::tr!("account.sign_in") },
                                    "",
                                    36.,
                                )
                                .primary()
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| this.login(cx))),
                            ),
                    )
                    .child(
                        div().absolute().right(px(12.)).top(px(12.)).child(
                            theme::circle("manual-close", "account.close", 32., colors.ink)
                                .glyph(16.)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.manual(false, window, cx)
                                })),
                        ),
                    ),
            )
    }
}

impl Render for AccountView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presence = Presence::new("account-dialog", self.open)
            .transition(
                Transition::new(Duration::from_millis(200)).easing(Easing::CubicBezier {
                    x1: 0.16,
                    y1: 1.,
                    x2: 0.3,
                    y2: 1.,
                }),
            )
            .sample(window, cx);
        if !presence.should_render() {
            return div()
                .absolute()
                .child(self.logout_dialog(cx))
                .into_any_element();
        }
        let colors = theme::colors(cx);
        let view = cx.entity().downgrade();
        let content = self.qr_content(cx);
        let dialog = Dialog::new(cx)
            .layer(0, !self.manual)
            .focus_handle(self.focus.clone())
            .request_close(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| this.close(window, cx));
            })
            .backdrop(
                div()
                    .size_full()
                    .bg(tint(tokens::BLACK, 0.4 * presence.progress)),
            )
            .popup(
                div()
                    .font(theme::app_font(cx))
                    .w(px(380.))
                    .rounded(px(12.))
                    .bg(rgb(colors.surface))
                    .border_1()
                    .border_color(tint(colors.border, 0.3))
                    .text_color(rgb(colors.ink))
                    .shadow_xl()
                    .occlude()
                    .opacity(presence.progress)
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .child(content)
                    .child(
                        div()
                            .px(px(20.))
                            .pt(px(12.))
                            .pb(px(16.))
                            .flex()
                            .justify_center()
                            .child(
                                ActionButton::labeled(
                                    "account-cancel",
                                    crate::tr!("account.cancel"),
                                    "account.close",
                                    36.,
                                )
                                .fill(0.05)
                                .hover_fill(0.1)
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(Cancel), cx)
                                }),
                            ),
                    ),
            );
        div()
            .absolute()
            .child(dialog)
            .child(self.logout_dialog(cx))
            .when(self.manual, |el| el.child(self.manual_dialog(cx)))
            .into_any_element()
    }
}
