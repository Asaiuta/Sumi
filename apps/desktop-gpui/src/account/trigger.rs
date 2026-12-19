use super::*;
use crate::{
    assets::{Icon, icon},
    controls::{standard, tint},
    typography::label,
};
use gpui_kit::{
    base::{Button, motion},
    prelude::FluentBuilder,
};

impl AccountView {
    pub(super) fn vip_badge() -> Img {
        img("ncm-vip.png")
            .w(px(95. / 3.))
            .h(px(16.))
            .flex_shrink_0()
    }

    pub fn trigger(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = crate::theme::colors(cx);
        let Some(primary) = self.primary_signed_in_platform() else {
            return crate::theme::circle(
                "account",
                "account.current_account_signed_out",
                Icon::User,
                40.,
                colors.ink,
            )
            .glyph(20.)
            .fill(0.05)
            .hover_fill(0.1)
            .occlude()
            .on_click(cx.listener(|this, _, window, cx| this.open(window, cx)))
            .into_any_element();
        };
        let (display_name, avatar_url, show_ncm_vip) = match primary {
            data::AccountPlatform::Ncm => {
                let account = data::active(&self.accounts).expect("primary NCM is signed in");
                (
                    account
                        .nickname
                        .clone()
                        .unwrap_or_else(|| account.user_id.to_string()),
                    account.avatar_url.clone(),
                    account.vip_type.is_some_and(|vip| vip > 0),
                )
            }
            data::AccountPlatform::Kugou => {
                let account = self
                    .active_provider_summary(AccountProvider::Kugou)
                    .expect("primary Kugou is signed in");
                (
                    account
                        .nickname
                        .clone()
                        .unwrap_or_else(|| account.account_id.clone()),
                    account.avatar_url.clone(),
                    false,
                )
            }
            data::AccountPlatform::Qq => {
                let account = self
                    .active_provider_summary(AccountProvider::Qq)
                    .expect("primary QQ is signed in");
                (
                    account
                        .nickname
                        .clone()
                        .unwrap_or_else(|| account.account_id.clone()),
                    account.avatar_url.clone(),
                    false,
                )
            }
        };
        let compact = crate::theme::narrow_sidebar(window.viewport_size().width.into());
        let hover = window.use_keyed_state("account-hover", cx, |_, _| false);
        let fill = motion::transition(
            "account-fill",
            if *hover.read(cx) { 0.10 } else { 0.06 },
            standard(150),
            window,
            cx,
        );
        let avatar = avatar_url
            .as_deref()
            .and_then(|url| self.client.covers.get(url, 32., window));
        let trigger = Button::new("account")
            .accessibility_label(self.label())
            .h(px(40.))
            .pl(px(4.))
            .pr(px(if compact { 4. } else { 12. }))
            .flex_shrink_0()
            .rounded_full()
            .bg(tint(colors.ink, fill))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .occlude()
            .on_hover(move |value, _, cx| {
                hover.update(cx, |hover, cx| {
                    *hover = *value;
                    cx.notify();
                })
            })
            .child(
                div()
                    .size(px(32.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(tint(colors.ink, 0.1))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(match avatar {
                        Some(image) => img(image).size_full().rounded_full().into_any_element(),
                        None => icon(primary.icon(), 16., colors.muted).into_any_element(),
                    }),
            )
            .when(!compact, |el| {
                el.child(
                    div()
                        .max_w(px(112.))
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .truncate()
                        .child(label(display_name)),
                )
                .when(show_ncm_vip, |el| el.child(Self::vip_badge()))
                .child(
                    svg()
                        .path(Icon::ChevronDown.path())
                        .size(px(12.))
                        .text_color(rgb(colors.muted)),
                )
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_popup(window, cx)));
        self.popup(trigger, window, cx)
    }
}
