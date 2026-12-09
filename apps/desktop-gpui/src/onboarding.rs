//! First-run setup uses the same preferences and library manager as the desktop.
use crate::{
    assets::{Icon, icon},
    controls::{self, ActionButton, tint},
    i18n::Locale,
    library::RootManager,
    preferences::{self, ColorMode, Preferences, ThemeSource},
    select_field::SelectField,
    shortcuts::Action,
    software_update::Notes,
    theme,
    typography::label,
};
use gpui_kit::{prelude::FluentBuilder, *};
use std::time::Instant;

const STEPS: [(&str, Icon); 6] = [
    ("onboarding.welcome", Icon::Sumi),
    ("onboarding.terms", Icon::ListChecks),
    ("onboarding.preferences", Icon::SettingsAppearance),
    ("onboarding.library", Icon::Folder),
    ("onboarding.sources", Icon::Globe),
    ("onboarding.shortcuts", Icon::SettingsHotkeys),
];

pub(crate) struct Completed;

pub(crate) struct Wizard {
    step: usize,
    acknowledged: bool,
    roots: Entity<RootManager>,
    focus: FocusHandle,
    transition_revision: usize,
    transition_direction: f32,
    step_entered: Instant,
    terms_scroll: ScrollHandle,
    terms_read_to_end: bool,
    terms_zh: Notes,
    terms_en: Notes,
}

impl EventEmitter<Completed> for Wizard {}

impl Wizard {
    pub(crate) fn new(roots: Entity<RootManager>, cx: &mut Context<Self>) -> Self {
        Self {
            step: 0,
            acknowledged: false,
            roots,
            focus: cx.focus_handle(),
            transition_revision: 0,
            transition_direction: 1.,
            step_entered: Instant::now(),
            terms_scroll: ScrollHandle::new(),
            terms_read_to_end: false,
            terms_zh: Notes::parse(include_str!("../../../docs/user-agreement.md")),
            terms_en: Notes::parse(include_str!("../../../docs/en/user-agreement.md")),
        }
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step == 1
            && (!self.terms_read_to_end && !self.terms_scroll_at_end() || !self.acknowledged)
        {
            return;
        }
        if self.step == STEPS.len() - 1 {
            preferences::change(cx, |preferences| preferences.onboarding_completed = true);
            cx.emit(Completed);
        } else {
            self.step += 1;
            self.transition_direction = 1.;
            self.transition_revision = self.transition_revision.wrapping_add(1);
            self.step_entered = Instant::now();
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    fn terms_scroll_at_end(&self) -> bool {
        let max = self.terms_scroll.max_offset().y;
        max > px(0.) && -self.terms_scroll.offset().y >= max - px(8.)
    }

    fn body(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = theme::colors(cx);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .min_w_0()
            .min_h_0()
            .flex_1();
        match self.step {
            0 => body.child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(12.))
                    .child(
                        info(
                            Icon::Folder,
                            crate::tr!("onboarding.library"),
                            crate::tr!("onboarding.library_intro"),
                            cx,
                        )
                        .w(px(326.)),
                    )
                    .child(
                        info(
                            Icon::AudioWaveform,
                            crate::tr!("onboarding.welcome_playback"),
                            crate::tr!("onboarding.welcome_playback_description"),
                            cx,
                        )
                        .w(px(326.)),
                    )
                    .child(
                        info(
                            Icon::Server,
                            crate::tr!("onboarding.sources"),
                            crate::tr!("onboarding.welcome_sources_description"),
                            cx,
                        )
                        .w(px(326.)),
                    )
                    .child(
                        info(
                            Icon::Captions,
                            crate::tr!("onboarding.welcome_lyrics"),
                            crate::tr!("onboarding.welcome_lyrics_description"),
                            cx,
                        )
                        .w(px(326.)),
                    ),
            ),
            1 => {
                let owner = cx.entity().downgrade();
                let scroll_owner = owner.clone();
                let agreement = crate::tr!("onboarding.acknowledge");
                let terms = match Locale::current() {
                    Locale::Chinese => &self.terms_zh,
                    Locale::English => &self.terms_en,
                };
                let scroll = self.terms_scroll.clone();
                let read_to_end = self.terms_read_to_end || self.terms_scroll_at_end();
                body.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .child(
                            div()
                                .id("onboarding-agreement-scroll")
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.terms_scroll)
                                .rounded(px(12.))
                                .border_1()
                                .border_color(tint(colors.accent, 0.10))
                                .bg(tint(colors.ink, 0.04))
                                .px(px(20.))
                                .py(px(16.))
                                .on_scroll(move |_, _, cx| {
                                    let max = scroll.max_offset().y;
                                    if max > px(0.) && -scroll.offset().y >= max - px(8.) {
                                        let _ = scroll_owner.update(cx, |this, cx| {
                                            if !this.terms_read_to_end {
                                                this.terms_read_to_end = true;
                                                cx.notify();
                                            }
                                        });
                                    }
                                })
                                .child(terms.document()),
                        )
                        .child(crate::controls::scrollbar(
                            "onboarding-agreement-scrollbar",
                            &self.terms_scroll,
                            colors.ink,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .my(px(16.))
                        .flex_shrink_0()
                        .child(
                            controls::checkbox(
                                "onboarding-acknowledge",
                                agreement,
                                self.acknowledged,
                                !read_to_end,
                                window,
                                cx,
                            )
                            .on_change(move |checked, _, _, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    this.acknowledged =
                                        checked == gpui_kit::base::CheckboxState::Checked;
                                    cx.notify();
                                });
                            }),
                        )
                        .child(label(agreement))
                        .child(
                            div()
                                .ml(px(4.))
                                .text_size(px(12.))
                                .text_color(tint(colors.muted, 0.4))
                                .opacity(if read_to_end { 0. } else { 1. })
                                .child(label(crate::tr!("onboarding.read_scroll_hint"))),
                        ),
                )
            }
            2 => body.child(appearance(cx)),
            3 => {
                let roots = self.roots.clone();
                body.child(
                    card(cx)
                        .flex_1()
                        .min_h(px(240.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(16.))
                        .child(icon(Icon::Folder, 42., colors.muted))
                        .child(
                            div()
                                .max_w(px(560.))
                                .text_center()
                                .text_color(rgb(colors.muted))
                                .child(label(crate::tr!("onboarding.library_description"))),
                        )
                        .child(
                            ActionButton::labeled(
                                "onboarding-music-folders",
                                crate::tr!("library.music_folders_310"),
                                36.,
                            )
                            .icon(Icon::FolderPlus)
                            .round()
                            .solid(colors.accent, colors.on_accent)
                            .on_click(move |_, window, cx| {
                                roots.update(cx, |manager, cx| manager.open(window, cx))
                            }),
                        ),
                )
            }
            4 => body.child(
                card(cx)
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .p(px(20.))
                    .child(source_info(
                        Icon::Server,
                        "WebDAV",
                        crate::tr!("onboarding.webdav_description"),
                        cx,
                    ))
                    .child(source_info(
                        Icon::Cloud,
                        crate::tr!("onboarding.netease"),
                        crate::tr!("onboarding.netease_description"),
                        cx,
                    )),
            ),
            _ => {
                let bindings = &cx.global::<Preferences>().shortcuts;
                body.child(
                    card(cx).flex().flex_col().gap(px(14.)).p(px(20.)).children(
                        [
                            Action::TogglePlay,
                            Action::Previous,
                            Action::Next,
                            Action::Search,
                            Action::Settings,
                        ]
                        .into_iter()
                        .filter_map(|action| {
                            let binding = bindings.get(action)?;
                            Some(
                                div()
                                    .flex()
                                    .justify_between()
                                    .items_start()
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(label(action.label()))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(rgb(colors.muted))
                                                    .child(label(crate::tr!(
                                                        "onboarding.shortcuts_help"
                                                    ))),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .rounded(px(6.))
                                            .px(px(9.))
                                            .py(px(3.))
                                            .bg(tint(colors.ink, 0.07))
                                            .child(label(binding.label())),
                                    ),
                            )
                        }),
                    ),
                )
            }
        }
    }
}

impl Render for Wizard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let step = self.step;
        let title = crate::i18n::text(STEPS[step].0);
        let subtitle = [
            crate::tr!("onboarding.welcome_description"),
            crate::tr!("onboarding.terms_description"),
            crate::tr!("onboarding.preferences_description"),
            crate::tr!("onboarding.library_intro"),
            crate::tr!("onboarding.sources_description"),
            crate::tr!("onboarding.shortcuts_description"),
        ][step];
        let next_label = match step {
            0 => crate::tr!("onboarding.start"),
            1 => crate::tr!("onboarding.agree_continue"),
            5 => crate::tr!("onboarding.finish"),
            _ => crate::tr!("onboarding.next"),
        };
        let body = self.body(window, cx);
        let elapsed = self.step_entered.elapsed().as_secs_f32();
        let reduce_motion = cx.reduce_motion() || cx.global::<Preferences>().reduce_motion;
        let progress = if reduce_motion {
            1.0
        } else {
            gpui_kit::base::motion::Easing::Ease.sample((elapsed / 0.24).clamp(0.0, 1.0))
        };
        if progress < 1.0 {
            window.request_animation_frame();
        }
        let mut content = div()
            .w_full()
            .max_w(px(672.))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(step_progress(step, window, cx));

        let step_content = if step == 0 {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .pb(px(24.))
                .child(welcome_heading(title, subtitle, cx))
                .child(div().w_full().mt(px(28.)).child(body))
                .child(
                    ActionButton::labeled("onboarding-next", next_label, 36.)
                        .solid(colors.accent, colors.on_accent)
                        .round()
                        .trailing_icon(Icon::ChevronRight)
                        .mt(px(28.))
                        .on_click(cx.listener(|this, _, window, cx| this.next(window, cx))),
                )
        } else {
            let back = ActionButton::labeled("onboarding-back", crate::tr!("onboarding.back"), 36.)
                .icon(Icon::ChevronLeft)
                .round()
                .fill(0.)
                .hover_fill(0.08)
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.step == 2 {
                        this.acknowledged = false;
                        this.terms_read_to_end = false;
                        this.terms_scroll = ScrollHandle::new();
                    }
                    this.step -= 1;
                    this.transition_direction = -1.;
                    this.transition_revision = this.transition_revision.wrapping_add(1);
                    this.step_entered = Instant::now();
                    this.focus.focus(window, cx);
                    cx.notify();
                }));
            let next = ActionButton::labeled("onboarding-next", next_label, 36.)
                .solid(colors.accent, colors.on_accent)
                .round()
                .trailing_icon(Icon::ChevronRight)
                .disabled(
                    step == 1
                        && ((!self.terms_read_to_end && !self.terms_scroll_at_end())
                            || !self.acknowledged),
                )
                .on_click(cx.listener(|this, _, window, cx| this.next(window, cx)));
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(step_heading(step, title, subtitle, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .mt(px(20.))
                        .flex()
                        .flex_col()
                        .child(body),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .mt(px(16.))
                        .flex_shrink_0()
                        .child(back)
                        .child(div().flex_1())
                        .child(next),
                )
        };
        let entering_from = 24. * self.transition_direction;
        content = content.child(
            div()
                .id(("onboarding-step", self.transition_revision))
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .relative()
                .left(px(entering_from * (1. - progress)))
                .opacity(progress)
                .child(step_content),
        );

        div()
            .id("onboarding")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(colors.page))
            .text_color(rgb(colors.ink))
            .font(theme::app_font(cx))
            .text_size(px(14.))
            .line_height(relative(1.5))
            .child(title_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(32.))
                    .pt(px(24.))
                    .pb(px(24.))
                    .flex()
                    .justify_center()
                    .child(content),
            )
            .child(footer(cx))
            .child(self.roots.clone())
    }
}

fn title_bar(cx: &App) -> Div {
    let colors = theme::colors(cx);
    let button = |id, title, glyph| {
        theme::circle(id, title, glyph, 36., colors.ink)
            .glyph(15.)
            .secondary()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    };
    crate::window_chrome::drag_region()
        .h(px(64.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_end()
        .px(px(12.))
        .gap(px(12.))
        .child(
            button("onboarding-minimize", "assets.minimize", Icon::Minus)
                .on_click(|_, window, _| window.minimize_window()),
        )
        .child(
            button("onboarding-maximize", "assets.maximize", Icon::Maximize)
                .on_click(|_, window, _| crate::window_chrome::toggle_maximize(window)),
        )
        .child(
            button("onboarding-close", "account.close", Icon::Close)
                .on_click(|_, _, cx| crate::actions::dispatch(crate::actions::Action::Quit, cx)),
        )
}

fn step_progress(current: usize, window: &mut Window, cx: &mut App) -> Div {
    let colors = theme::colors(cx);
    let transition = crate::controls::standard(
        if cx.reduce_motion() || cx.global::<Preferences>().reduce_motion {
            0
        } else {
            300
        },
    );
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .mb(px(32.))
        .children((0..STEPS.len()).map(|index| {
            let active = index == current;
            let opacity = gpui_kit::base::motion::transition(
                format!("onboarding-progress-{index}"),
                if active {
                    1.0
                } else if index < current {
                    0.6
                } else {
                    0.12
                },
                transition.clone(),
                window,
                cx,
            );
            div()
                .h(px(6.))
                .flex_grow(if active { 2. } else { 1. })
                .rounded(px(3.))
                .bg(tint(colors.accent, opacity))
        }))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(12.))
                .text_color(tint(colors.muted, 0.5))
                .child(format!("{} / {}", current + 1, STEPS.len())),
        )
}

fn welcome_heading(title: &'static str, subtitle: &'static str, cx: &App) -> Div {
    let colors = theme::colors(cx);
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .text_center()
        .child(
            div()
                .size(px(80.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(40.))
                .bg(tint(colors.ink, 0.12))
                .child(icon(Icon::BrandNote, 42., colors.accent)),
        )
        .child(
            div()
                .mt(px(20.))
                .text_size(px(30.))
                .line_height(px(38.))
                .font_weight(FontWeight::BOLD)
                .child(label(title)),
        )
        .child(
            div()
                .mt(px(6.))
                .text_size(px(16.))
                .text_color(rgb(colors.muted))
                .child(label(subtitle)),
        )
}

fn step_heading(step: usize, title: &'static str, subtitle: &'static str, cx: &App) -> Div {
    let colors = theme::colors(cx);
    div()
        .flex_shrink_0()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(icon(STEPS[step].1, 23., colors.accent))
                .child(
                    div()
                        .text_size(px(24.))
                        .line_height(px(32.))
                        .font_weight(FontWeight::BOLD)
                        .child(label(title)),
                ),
        )
        .child(
            div()
                .mt(px(8.))
                .text_size(px(15.))
                .text_color(tint(colors.muted, 0.7))
                .child(label(subtitle)),
        )
}

fn footer(cx: &App) -> Div {
    let colors = theme::colors(cx);
    div()
        .w_full()
        .flex_shrink_0()
        .py(px(16.))
        .text_center()
        .text_size(px(12.))
        .text_color(tint(colors.muted, 0.48))
        .child(label(crate::tr!("onboarding.footer")))
}

fn source_info(glyph: Icon, title: &'static str, description: &'static str, cx: &App) -> Div {
    let colors = theme::colors(cx);
    div()
        .flex()
        .items_start()
        .gap(px(12.))
        .child(icon(Icon::Check, 15., colors.accent))
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon(glyph, 16., colors.accent))
                        .child(div().font_weight(FontWeight::MEDIUM).child(label(title))),
                )
                .child(
                    div()
                        .text_color(rgb(colors.muted))
                        .child(label(description)),
                ),
        )
}

fn appearance(cx: &App) -> Div {
    let preferences = cx.global::<Preferences>();
    let colors = theme::colors(cx);
    let language_label = crate::tr!("settings.interface_language");
    let mode_label = crate::tr!("settings.theme_mode");
    let color_label = crate::tr!("onboarding.preferences_color_label");
    let modes = [
        (ColorMode::Light, crate::tr!("settings.light"), Icon::Sun),
        (ColorMode::Dark, crate::tr!("settings.dark"), Icon::Moon),
        (
            ColorMode::System,
            crate::tr!("settings.system"),
            Icon::Monitor,
        ),
    ];
    const PRESET_COLORS: [u32; 8] = [
        crate::theme::tokens::DEFAULT_PRIMARY,
        0xff6b6b,
        0xffa94d,
        0xffd43b,
        0x51cf66,
        0x22b8cf,
        0x5c7cfa,
        0xcc5de8,
    ];

    let language_select = SelectField::new(
        "onboarding-language",
        language_label,
        &Locale::NAMES,
        preferences.locale.index(),
    )
    .width(160.)
    .on_change(|index, _, cx| {
        preferences::change(cx, |preferences| preferences.locale = Locale::ALL[index])
    });
    let language_row = preference_row(
        language_label,
        div()
            .w(px(160.))
            .flex()
            .justify_end()
            .child(language_select),
        colors,
    );

    let mode_buttons = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .children(modes.into_iter().map(|(mode, name, glyph)| {
            let selected = preferences.color_mode == mode;
            ActionButton::labeled(
                match mode {
                    ColorMode::Light => "onboarding-theme-light",
                    ColorMode::Dark => "onboarding-theme-dark",
                    ColorMode::System => "onboarding-theme-system",
                },
                name,
                32.,
            )
            .icon(glyph)
            .round()
            .when(selected, |button| {
                button.solid(colors.accent, colors.on_accent)
            })
            .when(!selected, |button| button.fill(0.).hover_fill(0.08))
            .on_click(move |_, _, cx| preferences::change(cx, |p| p.color_mode = mode))
        }));
    let mode_row = preference_row(mode_label, mode_buttons, colors);

    let preset_buttons = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(px(6.))
        .children(PRESET_COLORS.into_iter().enumerate().map(|(index, color)| {
            let selected = preferences.custom_color == color
                && matches!(
                    preferences.theme_source,
                    ThemeSource::Custom | ThemeSource::Default
                );
            div()
                .size(px(28.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |button| {
                    button.border_2().border_color(rgb(colors.ink)).p(px(2.))
                })
                .child(
                    ActionButton::new(
                        ("onboarding-theme-color", index),
                        "settings.custom_color",
                        Icon::Check,
                        24.,
                        colors.ink,
                    )
                    .round()
                    .solid(color, 0xffffff)
                    .content_opacity(if selected { 1. } else { 0. })
                    .on_click(move |_, _, cx| {
                        preferences::change(cx, |p| {
                            p.custom_color = color;
                            p.theme_source = ThemeSource::Custom;
                        })
                    }),
                )
        }))
        .child(
            ActionButton::labeled(
                "onboarding-theme-cover",
                crate::tr!("settings.from_cover_background"),
                32.,
            )
            .round()
            .when(preferences.theme_source == ThemeSource::Cover, |button| {
                button.solid(colors.accent, colors.on_accent)
            })
            .when(preferences.theme_source != ThemeSource::Cover, |button| {
                button.fill(0.).hover_fill(0.08)
            })
            .on_click(|_, _, cx| preferences::change(cx, |p| p.theme_source = ThemeSource::Cover)),
        );
    let color_row = preference_row(color_label, preset_buttons, colors);

    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(section_label(crate::tr!("settings.language"), colors))
        .child(language_row)
        .child(section_label(crate::tr!("settings.theme"), colors).mt(px(20.)))
        .child(mode_row)
        .child(color_row.mt(px(8.)))
}

fn preference_row(content: &'static str, value: Div, colors: theme::Colors) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .min_h(px(52.))
        .rounded(px(12.))
        .border_1()
        .border_color(tint(colors.accent, 0.10))
        .bg(tint(colors.ink, 0.04))
        .px(px(16.))
        .py(px(12.))
        .child(div().text_size(px(14.)).child(label(content)))
        .child(value)
}

fn section_label(content: &'static str, colors: theme::Colors) -> Div {
    div()
        .px(px(4.))
        .mb(px(8.))
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(tint(colors.muted, 0.8))
        .child(label(content))
}

fn card(cx: &App) -> Div {
    let colors = theme::colors(cx);
    div()
        .min_w_0()
        .rounded(px(12.))
        .border_1()
        .border_color(tint(colors.accent, 0.10))
        .bg(tint(colors.ink, 0.04))
        .p(px(16.))
}

fn info(glyph: Icon, title: &'static str, description: &'static str, cx: &App) -> Div {
    let colors = theme::colors(cx);
    card(cx)
        .flex()
        .items_center()
        .gap(px(13.))
        .min_h(px(66.))
        .p(px(12.))
        .child(
            div()
                .flex_shrink_0()
                .size(px(34.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .bg(tint(colors.accent, 0.1))
                .child(icon(glyph, 18., colors.accent)),
        )
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(label(title)))
                .child(
                    div()
                        .text_color(rgb(colors.muted))
                        .child(label(description)),
                ),
        )
}
