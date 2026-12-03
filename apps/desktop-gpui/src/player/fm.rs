use crate::{
    controls::tint,
    modal::{FocusRestore, Presentation},
    recommendations,
    typography::label,
};
use gpui_kit::{
    base::{Button, Dialog},
    prelude::FluentBuilder,
    *,
};
use sumi_application::application::ncm::radio::{FmMode, FmOptions, SCENES};

pub(super) struct FmDialog {
    open: bool,
    dismissed: bool,
    focus: FocusHandle,
    restore: FocusRestore,
    options: FmOptions,
    applying: Option<u64>,
    scroll: ScrollHandle,
    _result: Subscription,
}
impl FmDialog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let actions = recommendations::owner(cx);
        let result = cx.subscribe_in(
            &actions,
            window,
            |this, _, result: &recommendations::Applied, window, cx| {
                if this.applying == Some(result.token) {
                    this.applying = None;
                    if result.success {
                        this.dismiss(window, cx);
                    }
                    cx.notify();
                }
            },
        );
        Self {
            open: false,
            dismissed: false,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            options: Default::default(),
            applying: None,
            scroll: ScrollHandle::new(),
            _result: result,
        }
    }
    pub fn open(&mut self, options: FmOptions, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.options = options;
        self.open = true;
        self.dismissed = false;
        self.restore.capture(window, cx);
        self.focus.focus(window, cx);
        cx.notify();
    }
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(window, cx);
        self.dismissed = true;
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.restore.restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }
    fn apply(&mut self, options: FmOptions, cx: &mut Context<Self>) {
        self.applying = recommendations::run(recommendations::Action::Fm(Some(options)), cx);
        cx.notify();
    }
}
impl Render for FmDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("fm-mode", self.open, window, cx);
        if self.dismissed || !p.visible {
            return div().absolute();
        }
        let colors = crate::theme::colors(cx);
        let busy = self.applying.is_some();
        let mut modes = div().grid().grid_cols(2).gap(p.unit(10.));
        for (index, (mode, title, subtitle)) in [
            (
                FmMode::Default,
                crate::tr!("player.default_mode"),
                crate::tr!("player.keep_listening_to_music_that_fits_your_taste"),
            ),
            (
                FmMode::Familiar,
                crate::tr!("player.familiar_mode"),
                crate::tr!("player.liked_tracks_and_similar_recommendations"),
            ),
            (
                FmMode::Explore,
                crate::tr!("player.explore_mode"),
                crate::tr!("player.favorite_genres_and_promising_discoveries"),
            ),
            (
                FmMode::SceneRcmd,
                crate::tr!("player.scene_mode"),
                crate::tr!("player.recommendations_for_a_particular_setting_or_mood"),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = mode == self.options.mode;
            modes = modes.child(
                div()
                    .id(("fm-mode", index))
                    .px(p.unit(12.))
                    .py(p.unit(8.))
                    .rounded(p.unit(8.))
                    .border_1()
                    .border_color(crate::controls::tint(
                        colors.accent,
                        if selected { 1. } else { 0.2 },
                    ))
                    .bg(rgb(colors.bright))
                    .when(!busy, |card| {
                        card.cursor_pointer().hover(|style| style.shadow_sm())
                    })
                    .flex()
                    .flex_col()
                    .gap(p.unit(2.))
                    .child(
                        div()
                            .text_size(p.unit(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(if selected { colors.accent } else { colors.ink }))
                            .child(label(title)),
                    )
                    .child(
                        div()
                            .text_size(p.unit(12.))
                            .line_height(p.unit(16.))
                            .text_color(rgb(colors.muted))
                            .child(label(subtitle)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if busy {
                            return;
                        }
                        this.options.mode = mode.clone();
                        this.options.submode = None;
                        if mode != FmMode::SceneRcmd {
                            this.apply(this.options.clone(), cx);
                        }
                        cx.notify();
                    })),
            );
        }
        let mut scenes = div()
            .id("fm-scenes")
            .max_h(p.unit(300.))
            .pr(p.unit(4.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .gap(p.unit(16.));
        for (category, items) in SCENES {
            let mut tags = div().flex().flex_wrap().gap(p.unit(8.));
            for (key, _) in *items {
                let key = *key;
                let selected = self.options.submode.as_deref() == Some(key);
                tags = tags.child(
                    Button::new(key)
                        .accessibility_label(crate::i18n::fm_scene(key))
                        .h(p.unit(24.))
                        .px(p.unit(8.))
                        .rounded_full()
                        .flex_shrink_0()
                        .text_size(p.unit(14.))
                        .line_height(p.unit(20.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(if selected {
                            colors.on_accent
                        } else {
                            colors.ink
                        }))
                        .bg(tint(
                            if selected { colors.accent } else { colors.ink },
                            if selected { 1. } else { 0.12 },
                        ))
                        .disabled(busy)
                        .child(label(crate::i18n::fm_scene(key)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.apply(
                                FmOptions {
                                    mode: FmMode::SceneRcmd,
                                    submode: Some(key.into()),
                                },
                                cx,
                            )
                        })),
                );
            }
            scenes = scenes.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(p.unit(8.))
                    .child(
                        div()
                            .px(p.unit(2.))
                            .text_size(p.unit(12.))
                            .line_height(p.unit(16.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tint(colors.muted, 0.6))
                            .child(label(crate::i18n::fm_category(*category))),
                    )
                    .child(tags),
            );
        }
        let body = div()
            .px(p.unit(20.))
            .pt(p.unit(4.))
            .pb(p.unit(24.))
            .flex()
            .flex_col()
            .gap(p.unit(20.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(p.unit(8.))
                    .child(
                        div()
                            .text_size(p.unit(12.))
                            .line_height(p.unit(16.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(colors.muted))
                            .child(label(crate::tr!("player.recommendation_mode"))),
                    )
                    .child(modes),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(p.unit(12.))
                    .child(
                        div()
                            .text_size(p.unit(12.))
                            .line_height(p.unit(16.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(colors.muted))
                            .child(label(crate::tr!("player.scene_and_style"))),
                    )
                    .child(scenes),
            );
        let owner = cx.entity().downgrade();
        let open = self.open;
        div().absolute().child(
            Dialog::new(cx)
                .focus_handle(self.focus.clone())
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, _| open)
                .request_close(move |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| this.close(window, cx));
                })
                .backdrop(p.backdrop())
                .popup(
                    p.frame(
                        crate::tr!("player.personal_fm_mode"),
                        540.,
                        false,
                        window,
                        cx,
                    )
                    .child(body),
                ),
        )
    }
}
