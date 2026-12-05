use super::*;
use crate::assets::Icon;
use crate::modal::Presentation;
use crate::theme::tokens;
use crate::{
    controls::{ActionButton, tint},
    theme,
    typography::label,
};
use gpui_kit::{base::Dialog, component::input::Textarea, prelude::FluentBuilder};

impl AccountView {
    fn qr_content(&self, p: &Presentation, cx: &mut Context<Self>) -> Div {
        let colors = theme::colors(cx);
        div()
            .px(p.unit(20.))
            .pt(p.unit(28.))
            .pb(p.unit(12.))
            .flex()
            .flex_col()
            .items_center()
            .gap(p.unit(16.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(p.unit(8.))
                    .when(cfg!(windows), |row| {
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
                    })
                    .child(
                        svg()
                            .path(Icon::Sumi.path())
                            .size(p.unit(48.))
                            .text_color(rgb(colors.accent)),
                    )
                    .child(
                        div()
                            .text_size(p.unit(20.))
                            .line_height(p.unit(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Sumi"),
                    ),
            )
            .child(
                div()
                    .mt(p.unit(16.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(p.unit(12.))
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
                                if !this.busy && !this.web_login_open() && this.key.is_none() {
                                    this.request(data::Job::Create, cx);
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
                    .items_center()
                    .gap(p.unit(8.))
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
                                    .child(label(crate::tr!("account.only_the_music_u_field_from_your_cookie_is_needed_e_g_music_u"))),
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
                                el.child(div().text_size(p.unit(12.)).text_color(rgb(tokens::ERROR)).child(label(error)))
                            }),
                    )
                    .child(
                        p.footer()
                            .child(p.cancel(false))
                            .child(
                                ActionButton::labeled(
                                    "manual-submit",
                                    if self.busy { crate::tr!("account.signing_in") } else { crate::tr!("account.sign_in") },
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
            let content = self.qr_content(&p, cx);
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
                        p.surface(380., window, cx).child(content).child(
                            p.footer()
                                .justify_center()
                                .child(p.cancel(false).icon(Icon::Close)),
                        ),
                    ),
            );
        }
        if manual.visible {
            root = root.child(self.manual_dialog(&manual, window, cx));
        }
        root
    }
}
