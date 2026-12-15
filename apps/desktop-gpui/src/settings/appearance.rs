use super::*;
use crate::controls::ActionButton;
use preferences::{FluidBackground, FluidRenderer, PlayerBackground};

pub(super) struct FluidSliders {
    speed: slider::PreferenceSlider,
    scale: slider::PreferenceSlider,
    fps: slider::PreferenceSlider,
}

impl FluidSliders {
    pub(super) fn new(cx: &mut Context<SettingsView>) -> Self {
        Self {
            speed: slider::PreferenceSlider::field(
                cx,
                FluidBackground::SPEED,
                |p| p.fluid_background.speed,
                |p, value| p.fluid_background.speed = value,
            ),
            scale: slider::PreferenceSlider::field(
                cx,
                FluidBackground::SCALE,
                |p| p.fluid_background.scale,
                |p, value| p.fluid_background.scale = value,
            ),
            fps: slider::PreferenceSlider::field(
                cx,
                FluidBackground::FPS,
                |p| p.fluid_background.fps,
                |p, value| p.fluid_background.fps = value,
            ),
        }
    }
}

impl SettingsView {
    pub(super) fn appearance(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        let ratio = cx.global::<Preferences>().cover_ratio;
        slider::sync(&self.ratio.state, ratio, window, cx);
        self.custom_color
            .update(cx, |field, cx| field.configure(self.scale, window, cx));
        vec![
            self.appearance_theme(window, cx),
            self.appearance_style(window, cx),
            self.appearance_fonts(window, cx),
            self.appearance_layout(window, cx),
            self.appearance_motion(window, cx),
            self.appearance_bar(window, cx),
            self.appearance_player(window, cx),
            self.appearance_player_background(window, cx),
        ]
    }

    fn appearance_theme(&self, window: &mut Window, cx: &mut App) -> Section {
        use preferences::ColorMode;
        let mode = cx.global::<Preferences>().color_mode;
        let wallpaper_style =
            cx.global::<Preferences>().appearance_style == preferences::AppearanceStyle::Image;
        let modes = [ColorMode::Light, ColorMode::Dark, ColorMode::System];
        let custom = self.row(
            settings::CUSTOM_THEME_COLOR,
            |_, _| self.custom_color.clone(),
            cx,
            window,
        );
        self.section(
            "settings.theme",
            [
                self.row(
                    settings::THEME_MODE,
                    |_window, _cx| {
                        crate::select_field::SelectField::new(
                            "theme-mode",
                            crate::i18n::text(settings::THEME_MODE.key),
                            &[
                                crate::tr!("settings.light"),
                                crate::tr!("settings.dark"),
                                crate::tr!("settings.system"),
                            ],
                            modes.iter().position(|value| *value == mode).unwrap_or(2),
                        )
                        .scaled(self.scale)
                        .disabled(wallpaper_style)
                        .on_change(move |index, _, cx| {
                            preferences::change(cx, |p| p.color_mode = modes[index])
                        })
                    },
                    cx,
                    window,
                ),
                self.row(
                    settings::THEME_COLOR_SOURCE,
                    |_window, cx| {
                        crate::select_field::SelectField::new(
                            "theme-source",
                            crate::i18n::text(settings::THEME_COLOR_SOURCE.key),
                            &[
                                crate::tr!("settings.default_color"),
                                crate::tr!("settings.custom_color"),
                                crate::tr!("settings.from_cover_background"),
                                crate::tr!("settings.no_theme_color"),
                            ],
                            cx.global::<Preferences>().theme_source.index(),
                        )
                        .scaled(self.scale)
                        .on_change(|i, _, cx| {
                            preferences::change(cx, |p| {
                                p.theme_source = preferences::ThemeSource::ALL[i]
                            })
                        })
                    },
                    cx,
                    window,
                ),
                custom,
                self.row(
                    settings::GLOBAL_TINT,
                    |window, cx| {
                        crate::controls::toggle_scaled(
                            "global-tint",
                            crate::i18n::text(settings::GLOBAL_TINT.key),
                            cx.global::<Preferences>().global_tint,
                            self.scale,
                            window,
                            cx,
                        )
                        .disabled(wallpaper_style)
                        .on_change(|value, _, _, cx| {
                            preferences::change(cx, |p| p.global_tint = value)
                        })
                    },
                    cx,
                    window,
                ),
            ],
            cx,
        )
    }

    fn appearance_style(&self, window: &mut Window, cx: &mut App) -> Section {
        let preferences = cx.global::<Preferences>();
        let style = preferences.appearance_style;
        let wallpaper = preferences.image_background.clone();
        let has_saved_path = wallpaper.path.is_some();
        slider::sync(&self.wallpaper_blur.state, wallpaper.blur, window, cx);
        slider::sync(&self.wallpaper_dim.state, wallpaper.dim, window, cx);
        slider::sync(&self.wallpaper_scale.state, wallpaper.scale, window, cx);

        let mut rows = vec![self.row(
            settings::APPEARANCE_STYLE,
            |_window, _cx| {
                crate::select_field::SelectField::new(
                    "appearance-style",
                    crate::i18n::text(settings::APPEARANCE_STYLE.key),
                    &[
                        crate::tr!("settings.solid_background"),
                        crate::tr!("settings.custom_image_background"),
                    ],
                    style.index(),
                )
                .scaled(self.scale)
                .on_change(|index, _, cx| {
                    if let Some(&style) = preferences::AppearanceStyle::ALL.get(index) {
                        preferences::change(cx, |p| p.appearance_style = style);
                    }
                })
            },
            cx,
            window,
        )];

        if style == preferences::AppearanceStyle::Image {
            let wallpaper_entity = self.wallpaper.clone();
            let preview = self.wallpaper.read(cx).preview();
            let has_image = preview.is_some();
            let busy = self.wallpaper.read(cx).busy();
            let colors = crate::theme::colors(cx);
            let picker_label = if has_saved_path {
                crate::tr!("settings.wallpaper_replace")
            } else {
                crate::tr!("settings.wallpaper_select")
            };
            rows.push(
                self.row(
                    settings::WALLPAPER_IMAGE,
                    |_, _| {
                        let pick = wallpaper_entity.clone();
                        let clear = wallpaper_entity.clone();
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(self.unit(8.))
                            .child(
                                div()
                                    .w(self.unit(96.))
                                    .h(self.unit(56.))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .rounded(self.unit(8.))
                                    .border_1()
                                    .border_color(tint(colors.border, 0.3))
                                    .bg(rgb(colors.surface))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when_some(preview, |surface, image| {
                                        surface.child(
                                            img(image)
                                                .w_full()
                                                .h_full()
                                                .object_fit(ObjectFit::Cover),
                                        )
                                    })
                                    .when(!has_image, |surface| {
                                        surface.child(crate::typography::label(crate::tr!(
                                            "settings.wallpaper_not_selected"
                                        )))
                                    }),
                            )
                            .child(
                                ActionButton::labeled("wallpaper-select", picker_label, 32.)
                                    .scaled(self.scale)
                                    .disabled(busy)
                                    .on_click(move |_, _, cx| {
                                        pick.update(cx, |wallpaper, cx| wallpaper.pick(cx));
                                    }),
                            )
                            .when(has_saved_path, |row| {
                                row.child(
                                    ActionButton::labeled(
                                        "wallpaper-clear",
                                        crate::tr!("settings.wallpaper_clear"),
                                        32.,
                                    )
                                    .scaled(self.scale)
                                    .disabled(busy)
                                    .on_click(
                                        move |_, _, cx| {
                                            clear.update(cx, |wallpaper, cx| wallpaper.clear(cx));
                                        },
                                    ),
                                )
                            })
                    },
                    cx,
                    window,
                )
                .control_width(320.),
            );
            rows.push(self.row(
                settings::WALLPAPER_BLUR,
                |_window, _cx| {
                    slider::SettingSlider::new(
                        &self.wallpaper_blur.state,
                        crate::i18n::text(settings::WALLPAPER_BLUR.key),
                        &[0., 20., 40., 80.],
                    )
                    .scaled(self.scale)
                },
                cx,
                window,
            ));
            rows.push(self.row(
                settings::WALLPAPER_DIM,
                |_window, _cx| {
                    slider::SettingSlider::new(
                        &self.wallpaper_dim.state,
                        crate::i18n::text(settings::WALLPAPER_DIM.key),
                        &[0.3, 0.4, 0.9],
                    )
                    .scaled(self.scale)
                },
                cx,
                window,
            ));
            rows.push(self.row(
                settings::WALLPAPER_SCALE,
                |_window, _cx| {
                    slider::SettingSlider::new(
                        &self.wallpaper_scale.state,
                        crate::i18n::text(settings::WALLPAPER_SCALE.key),
                        &[1., 1.2, 2.],
                    )
                    .scaled(self.scale)
                },
                cx,
                window,
            ));
        }
        self.section("settings.appearance_style", rows, cx)
    }

    fn appearance_fonts(&self, window: &mut Window, cx: &mut App) -> Section {
        let fonts = self.fonts.clone();
        self.section(
            "settings.fonts",
            [self.row(
                settings::FONT_SETTINGS,
                |_window, cx| {
                    crate::controls::ActionButton::labeled(
                        "configure-fonts",
                        crate::tr!("settings.configure"),
                        32.,
                    )
                    .solid(
                        crate::theme::colors(cx).accent,
                        crate::theme::colors(cx).accent,
                    )
                    .fill(0.1)
                    .hover_fill(0.16)
                    .scaled(self.scale)
                    .on_click(move |_, window, cx| {
                        fonts.update(cx, |fonts, cx| fonts.open(window, cx))
                    })
                },
                cx,
                window,
            )],
            cx,
        )
    }

    fn appearance_layout(&self, window: &mut Window, cx: &mut App) -> Section {
        self.section(
            "settings.layout",
            [
                self.row(
                    settings::SONG_LIST_STYLE,
                    |_window, cx| {
                        crate::select_field::SelectField::new(
                            "track-density",
                            crate::i18n::text(settings::SONG_LIST_STYLE.key),
                            &[
                                crate::tr!("settings.comfortable"),
                                crate::tr!("settings.compact"),
                            ],
                            usize::from(cx.global::<Preferences>().compact_tracks),
                        )
                        .scaled(self.scale)
                        .on_change(|index, _, cx| {
                            preferences::change(cx, |p| p.compact_tracks = index == 1)
                        })
                    },
                    cx,
                    window,
                ),
                self.toggle(
                    "sidebar-playlist-cover",
                    settings::SHOW_PLAYLIST_COVERS,
                    |p| p.sidebar_playlist_cover,
                    |p, v| p.sidebar_playlist_cover = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "bar-show-quality",
                    settings::BAR_QUALITY,
                    |p| p.show_bar_quality_switch,
                    |p, v| p.show_bar_quality_switch = v,
                    window,
                    cx,
                ),
            ],
            cx,
        )
    }

    fn appearance_motion(&self, window: &mut Window, cx: &mut App) -> Section {
        let reduce = self.toggle(
            "reduce-motion",
            settings::REDUCE_MOTION,
            |p| p.reduce_motion,
            |p, v| p.reduce_motion = v,
            window,
            cx,
        );
        use preferences::RouteTransition;
        let transition = cx.global::<Preferences>().route_transition;
        let route = self.row(
            settings::PAGE_TRANSITION,
            |_window, _cx| {
                crate::select_field::SelectField::new(
                    "route-transition",
                    crate::i18n::text(settings::PAGE_TRANSITION.key),
                    &[
                        crate::tr!("settings.none"),
                        crate::tr!("settings.fade"),
                        crate::tr!("settings.slide"),
                        crate::tr!("settings.zoom"),
                    ],
                    transition as usize,
                )
                .scaled(self.scale)
                .on_change(|index, _, cx| {
                    if let Some(&transition) = RouteTransition::ALL.get(index) {
                        preferences::change(cx, |prefs| prefs.route_transition = transition);
                    }
                })
            },
            cx,
            window,
        );
        let seamless = self.toggle(
            "seamless-transition",
            settings::SEAMLESS_TRANSITION,
            |p| p.seamless_transition,
            |p, value| p.seamless_transition = value,
            window,
            cx,
        );
        self.section(
            "settings.transitions_animations",
            [reduce, route, seamless],
            cx,
        )
    }

    fn appearance_bar(&self, window: &mut Window, cx: &mut App) -> Section {
        let modes = [
            preferences::BarLyricMode::Original,
            preferences::BarLyricMode::Translation,
            preferences::BarLyricMode::Word,
        ];
        let mode = self.row(
            settings::BAR_MODE,
            |_, cx| {
                let selected = cx.global::<Preferences>().bar_lyric_mode;
                crate::select_field::SelectField::new(
                    "bar-lyric-mode",
                    crate::i18n::text(settings::BAR_MODE.key),
                    &[
                        crate::tr!("settings.bar_original"),
                        crate::tr!("settings.bar_translation"),
                        crate::tr!("settings.bar_words"),
                    ],
                    modes
                        .iter()
                        .position(|mode| *mode == selected)
                        .unwrap_or_default(),
                )
                .scaled(self.scale)
                .on_change(move |index, _, cx| {
                    preferences::change(cx, |prefs| prefs.bar_lyric_mode = modes[index])
                })
            },
            cx,
            window,
        );
        let progress_lyrics = self.toggle(
            "progress-lyrics",
            settings::SHOW_LYRIC_IN_TOOLTIP,
            |p| p.progress_lyrics,
            |p, value| p.progress_lyrics = value,
            window,
            cx,
        );
        self.section(
            "settings.player_bar",
            [
                self.toggle(
                    "bar-lyrics",
                    settings::SHOW_LYRIC_WHILE_PLAYING,
                    |p| p.bar_lyrics,
                    |p, v| p.bar_lyrics = v,
                    window,
                    cx,
                ),
                mode,
                self.toggle(
                    "progress-tooltip",
                    settings::SHOW_PROGRESS_TOOLTIP,
                    |p| p.progress_tooltip,
                    |p, v| p.progress_tooltip = v,
                    window,
                    cx,
                ),
                progress_lyrics,
                self.toggle(
                    "snap-to-lyric",
                    settings::SNAP_TO_NEAREST_LYRIC,
                    |p| p.snap_to_lyric,
                    |p, v| p.snap_to_lyric = v,
                    window,
                    cx,
                ),
            ],
            cx,
        )
    }

    fn appearance_player(&self, window: &mut Window, cx: &mut App) -> Section {
        let ratio = self.row(
            settings::COVER_LYRICS_RATIO,
            |_window, _cx| {
                super::slider::SettingSlider::new(
                    &self.ratio.state,
                    crate::i18n::text(settings::COVER_LYRICS_RATIO.key),
                    &[0.3, 0.45, 0.6],
                )
                .percent()
                .scaled(self.scale)
            },
            cx,
            window,
        );
        self.section(
            "settings.full_player",
            [
                ratio,
                self.toggle(
                    "auto-center",
                    settings::AUTO_CENTER_COVER,
                    |p| p.auto_center_cover,
                    |p, v| p.auto_center_cover = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "show-playback-source",
                    settings::SOURCE_BADGE,
                    |p| p.show_playback_source,
                    |p, v| p.show_playback_source = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "follow-cover-color",
                    settings::FOLLOW_COVER_COLOR,
                    |p| p.follow_cover_color,
                    |p, v| p.follow_cover_color = v,
                    window,
                    cx,
                ),
                #[cfg(windows)]
                self.row(
                    settings::MOTION_COVER,
                    |_, cx| {
                        use preferences::MotionCoverSource::*;
                        let options = [Off, Ncm, AppleMusic, AppleMusicFirst];
                        let labels = [
                            crate::tr!("settings.motion_source_off"),
                            crate::tr!("settings.motion_source_ncm"),
                            "Apple Music",
                            crate::tr!("settings.motion_source_apple_first"),
                        ];
                        crate::select_field::SelectField::new(
                            "motion-cover-source",
                            crate::i18n::text(settings::MOTION_COVER.key),
                            &labels,
                            options
                                .iter()
                                .position(|&s| s == cx.global::<Preferences>().motion_cover_source)
                                .unwrap_or(0),
                        )
                        .scaled(self.scale)
                        .on_change(move |index, _, cx| {
                            preferences::change(cx, |p| p.motion_cover_source = options[index])
                        })
                    },
                    cx,
                    window,
                ),
                self.toggle(
                    "auto-immersive",
                    settings::AUTO_IMMERSIVE_MODE,
                    |p| p.auto_immersive,
                    |p, v| p.auto_immersive = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "keep-screen-awake",
                    settings::SCREEN_AWAKE,
                    |p| p.keep_screen_awake,
                    |p, v| p.keep_screen_awake = v,
                    window,
                    cx,
                ),
            ],
            cx,
        )
    }

    fn appearance_player_background(&self, window: &mut Window, cx: &mut App) -> Section {
        let prefs = cx.global::<Preferences>();
        let background = prefs.player_background;
        let fluid = prefs.fluid_background;
        let mut rows = vec![self.row(
            settings::PLAYER_BACKGROUND,
            |_, _| {
                crate::select_field::SelectField::new(
                    "player-background",
                    crate::tr!("settings.background_style"),
                    &PlayerBackground::labels(),
                    background.index(),
                )
                .scaled(self.scale)
                .on_change(|index, _, cx| {
                    preferences::change(cx, |p| p.player_background = PlayerBackground::ALL[index])
                })
            },
            cx,
            window,
        )];

        let visibility = VisibilityState::from_preferences(cx.global::<Preferences>());
        if settings::FLUID_RENDERER.visibility.is_visible(visibility) {
            rows.push(self.row(
                settings::FLUID_RENDERER,
                |_, _| {
                    crate::select_field::SelectField::new(
                        "fluid-renderer",
                        crate::tr!("settings.fluid_renderer"),
                        &FluidRenderer::labels(),
                        fluid.renderer as usize,
                    )
                    .scaled(self.scale)
                    .on_change(|index, _, cx| {
                        preferences::change(cx, |p| {
                            p.fluid_background.renderer = FluidRenderer::ALL[index]
                        })
                    })
                },
                cx,
                window,
            ));
            for (setting, slider, value, marks) in [
                (
                    settings::FLUID_SPEED,
                    &self.fluid_sliders.speed,
                    fluid.speed,
                    &[0.1, 4., 10.][..],
                ),
                (
                    settings::FLUID_SCALE,
                    &self.fluid_sliders.scale,
                    fluid.scale,
                    &[0.5, 1., 2.][..],
                ),
                (
                    settings::FLUID_FPS,
                    &self.fluid_sliders.fps,
                    fluid.fps,
                    &[24., 60., 120.][..],
                ),
            ] {
                slider::sync(&slider.state, value, window, cx);
                rows.push(self.row(
                    setting,
                    |_, _| {
                        slider::SettingSlider::new(
                            &slider.state,
                            crate::i18n::text(setting.key),
                            marks,
                        )
                        .scaled(self.scale)
                    },
                    cx,
                    window,
                ));
            }
            rows.extend([
                self.toggle(
                    "fluid-freeze",
                    settings::FLUID_FREEZE,
                    |p| p.fluid_background.freeze_on_pause,
                    |p, value| p.fluid_background.freeze_on_pause = value,
                    window,
                    cx,
                ),
                self.toggle(
                    "fluid-beat",
                    settings::FLUID_BEAT,
                    |p| p.fluid_background.beat,
                    |p, value| p.fluid_background.beat = value,
                    window,
                    cx,
                ),
            ]);
        }
        self.section("settings.player_background", rows, cx)
    }
}

describe_settings! {
    THEME_MODE = Setting::text(
        Category::Appearance,
        "settings.theme_mode",
        "settings.application_color_theme",
    );
    THEME_COLOR_SOURCE = Setting::text(
        Category::Appearance,
        "settings.theme_color_source",
        "settings.how_the_theme_color_is_determined",
    );
    CUSTOM_THEME_COLOR = Setting::text(
        Category::Appearance,
        "settings.custom_theme_color",
        "settings.primary_color_used_by_the_custom_source",
    ).child_of(THEME_COLOR_SOURCE, SettingVisibility::CustomTheme);
    GLOBAL_TINT = Setting::text(
        Category::Appearance,
        "settings.global_tint",
        "settings.apply_theme_color_tint_to_the_entire_interface",
    );
    APPEARANCE_STYLE = Setting::text(
        Category::Appearance,
        "settings.appearance_style",
        "settings.main_background_style",
    );
    WALLPAPER_IMAGE = Setting::text(
        Category::Appearance,
        "settings.wallpaper_image",
        "settings.wallpaper_image_help",
    ).child_of(APPEARANCE_STYLE, SettingVisibility::Wallpaper);
    WALLPAPER_BLUR = Setting::text(
        Category::Appearance,
        "settings.wallpaper_blur",
        "settings.wallpaper_blur_help",
    ).child_of(APPEARANCE_STYLE, SettingVisibility::Wallpaper);
    WALLPAPER_DIM = Setting::text(
        Category::Appearance,
        "settings.wallpaper_dim",
        "settings.wallpaper_dim_help",
    ).child_of(APPEARANCE_STYLE, SettingVisibility::Wallpaper);
    WALLPAPER_SCALE = Setting::text(
        Category::Appearance,
        "settings.wallpaper_scale",
        "settings.wallpaper_scale_help",
    ).child_of(APPEARANCE_STYLE, SettingVisibility::Wallpaper);
    FONT_SETTINGS = Setting::text(
        Category::Appearance,
        "settings.font_settings",
        "settings.configure_fonts_for_the_app_lyrics_and_external_lyric_windows",
    );
    ISLAND_FONT = Setting::text(
        Category::Appearance,
        "settings.option_island_font",
        "settings.dynamic_island_font_help",
    )
    .located_at(FONT_SETTINGS)
    .in_group("settings.fonts");
    #[cfg(windows)]
    TASKBAR_FONT = Setting::text(
        Category::Appearance,
        "settings.option_taskbar_font",
        "settings.taskbar_lyric_font_help",
    )
    .located_at(FONT_SETTINGS)
    .in_group("settings.fonts");
    SONG_LIST_STYLE = Setting::text(
        Category::Appearance,
        "settings.song_list_style",
        "settings.display_density_of_song_lists",
    );
    SHOW_PLAYLIST_COVERS = Setting::text(
        Category::Appearance,
        "settings.show_playlist_covers",
        "settings.show_playlist_covers_instead_of_default_icons_in_the_sidebar",
    );
    BAR_QUALITY = Setting::text(Category::Appearance, "settings.bar_quality", "settings.bar_quality_help").with_status(Status::Beta);
    REDUCE_MOTION = Setting::text(
        Category::Appearance,
        "settings.reduce_motion",
        "settings.reduce_interface_motion_and_resource_usage",
    );
    PAGE_TRANSITION = Setting::text(
        Category::Appearance,
        "settings.page_transition",
        "settings.animation_effect_when_switching_pages",
    );
    SLIDE_TRANSITION = Setting::text(
        Category::Appearance,
        "settings.option_route_slide",
        "settings.animation_effect_when_switching_pages",
    ).located_at(settings::PAGE_TRANSITION);
    ZOOM_TRANSITION = Setting::text(
        Category::Appearance,
        "settings.option_route_zoom",
        "settings.animation_effect_when_switching_pages",
    ).located_at(settings::PAGE_TRANSITION);
    SEAMLESS_TRANSITION = Setting::text(
        Category::Appearance,
        "settings.option_seamless_transition",
        "settings.support_element_transitions_between_pages",
    );
    SHOW_LYRIC_WHILE_PLAYING = Setting::text(
        Category::Appearance,
        "settings.show_lyric_while_playing",
        "settings.replace_artist_name_with_current_lyric_in_the_bottom_player_ba",
    );
    BAR_MODE = Setting::text(Category::Appearance, "settings.bar_mode", "settings.bar_mode_help").with_status(Status::Beta).child_of(SHOW_LYRIC_WHILE_PLAYING, SettingVisibility::BarLyrics);
    SHOW_PROGRESS_TOOLTIP = Setting::text(
        Category::Appearance,
        "settings.show_progress_tooltip",
        "settings.show_a_tooltip_when_dragging_the_progress_bar",
    );
    SHOW_LYRIC_IN_TOOLTIP = Setting::text(
        Category::Appearance,
        "settings.show_lyric_in_tooltip",
        "settings.display_the_current_lyric_line_in_the_progress_tooltip",
    ).child_of(SHOW_PROGRESS_TOOLTIP, SettingVisibility::ProgressTooltip);
    SNAP_TO_NEAREST_LYRIC = Setting::text(
        Category::Appearance,
        "settings.snap_to_nearest_lyric",
        "settings.automatically_snap_to_the_nearest_lyric_line_when_adjusting_pr",
    );
    COVER_LYRICS_RATIO = Setting::text(
        Category::Appearance,
        "settings.cover_lyrics_ratio",
        "settings.width_ratio_of_artwork_and_lyrics_in_the_player",
    ).when(classic_layout);
    AUTO_CENTER_COVER = Setting::text(
        Category::Appearance,
        "settings.auto_center_cover",
        "settings.center_cover_and_hide_lyric_area_when_no_lyrics_available",
    ).when(classic_layout);
    SOURCE_BADGE = Setting::text(Category::Appearance, "settings.source_badge", "settings.source_badge_help").with_status(Status::Beta);
    FOLLOW_COVER_COLOR = Setting::text(
        Category::Appearance,
        "settings.follow_cover_color",
        "settings.lyric_color_follows_the_current_cover_art",
    );
    MOTION_COVER = Setting::text(Category::Appearance, "settings.option_motion_cover", "settings.motion_source_help").with_status(Status::Beta).when(|_, _| cfg!(windows));
    AUTO_IMMERSIVE_MODE = Setting::text(
        Category::Appearance,
        "settings.auto_immersive_mode",
        "settings.hide_top_bottom_bars_and_the_cursor_when_the_mouse_is_idle_or",
    );
    SCREEN_AWAKE = Setting::text(Category::Appearance, "settings.screen_awake", "settings.screen_awake_help").with_status(Status::Beta).when(|_, _| cfg!(windows));
    PLAYER_BACKGROUND = Setting::text(
        Category::Appearance,
        "settings.background_style",
        "settings.background_type_of_the_full_screen_player",
    );
    FLUID_RENDERER = Setting::text(Category::Appearance, "settings.fluid_renderer", "settings.fluid_renderer_help").child_of(PLAYER_BACKGROUND, SettingVisibility::FluidBackground);
    FLUID_SPEED = Setting::text(Category::Appearance, "settings.fluid_speed", "settings.fluid_speed_help").child_of(PLAYER_BACKGROUND, SettingVisibility::FluidBackground);
    FLUID_SCALE = Setting::text(Category::Appearance, "settings.fluid_scale", "settings.fluid_scale_help").child_of(PLAYER_BACKGROUND, SettingVisibility::FluidBackground);
    FLUID_FPS = Setting::text(Category::Appearance, "settings.fluid_fps", "settings.fluid_fps_help").child_of(PLAYER_BACKGROUND, SettingVisibility::FluidBackground);
    FLUID_FREEZE = Setting::text(Category::Appearance, "settings.fluid_freeze", "settings.fluid_freeze_help").child_of(PLAYER_BACKGROUND, SettingVisibility::FluidBackground);
    FLUID_BEAT = Setting::text(Category::Appearance, "settings.fluid_beat", "settings.fluid_beat_help").child_of(PLAYER_BACKGROUND, SettingVisibility::FluidMesh);
}

fn classic_layout(_: &SettingsView, cx: &App) -> bool {
    cx.global::<Preferences>().player_layout == preferences::PlayerLayout::Classic
}
