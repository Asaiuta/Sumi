use super::*;

impl SettingsView {
    pub(super) fn appearance(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        let ratio = cx.global::<Preferences>().cover_ratio;
        slider::sync(&self.ratio.state, ratio, window, cx);
        self.custom_color
            .update(cx, |field, cx| field.configure(self.scale, window, cx));
        vec![
            self.appearance_theme(window, cx),
            unavailable::section("settings.group_wallpaper", self, cx),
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
                self.toggle(
                    "global-tint",
                    settings::GLOBAL_TINT,
                    |p| p.global_tint,
                    |p, v| p.global_tint = v,
                    window,
                    cx,
                ),
            ],
            cx,
        )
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
                unavailable::row("settings.option_layout_mode", self, cx),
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
                    "collapsed-sidebar",
                    settings::COLLAPSE_SIDEBAR,
                    |p| p.collapsed_sidebar,
                    |p, v| p.collapsed_sidebar = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "sidebar-playlist-cover",
                    settings::SHOW_PLAYLIST_COVERS,
                    |p| p.sidebar_playlist_cover,
                    |p, v| p.sidebar_playlist_cover = v,
                    window,
                    cx,
                ),
                self.row(
                    settings::CUSTOMIZE_SIDEBAR,
                    |_, _| {
                        let config = self.sidebar_config.clone();
                        crate::controls::ActionButton::labeled(
                            "configure-sidebar",
                            crate::tr!("settings.configure"),
                            32.,
                        )
                        .fill(0.06)
                        .scaled(self.scale)
                        .on_click(move |_, window, cx| {
                            config.update(cx, |config, cx| config.open(window, cx));
                        })
                    },
                    cx,
                    window,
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
        let fade = cx.global::<Preferences>().route_fade;
        let route = self.row(
            settings::PAGE_TRANSITION,
            |_window, _cx| {
                crate::select_field::SelectField::new(
                    "route-transition",
                    crate::i18n::text(settings::PAGE_TRANSITION.key),
                    &[crate::tr!("settings.none"), crate::tr!("settings.fade")],
                    usize::from(fade),
                )
                .scaled(self.scale)
                .on_change(|index, _, cx| preferences::change(cx, |p| p.route_fade = index == 1))
            },
            cx,
            window,
        );
        self.section(
            "settings.transitions_animations",
            [
                reduce,
                route,
                unavailable::row("settings.option_route_slide", self, cx),
                unavailable::row("settings.option_route_zoom", self, cx),
                unavailable::row("settings.option_seamless_transition", self, cx),
            ],
            cx,
        )
    }

    fn appearance_bar(&self, window: &mut Window, cx: &mut App) -> Section {
        let time = self.row(
            settings::TIME_DISPLAY_FORMAT,
            |_window, cx| {
                crate::select_field::SelectField::new(
                    "time-format",
                    crate::i18n::text(settings::TIME_DISPLAY_FORMAT.key),
                    &preferences::TimeFormat::labels(),
                    cx.global::<Preferences>().time_format.index(),
                )
                .scaled(self.scale)
                .on_change(|index, _, cx| {
                    preferences::change(cx, |p| p.time_format = preferences::TimeFormat::ALL[index])
                })
            },
            cx,
            window,
        );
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
            |p, v| p.progress_lyrics = v,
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
                time,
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
            "settings.player_view",
            [
                self.row(
                    settings::PLAYER_LAYOUT,
                    |_window, cx| {
                        crate::select_field::SelectField::new(
                            "cover-layout",
                            crate::i18n::text(settings::PLAYER_LAYOUT.key),
                            &preferences::PlayerLayout::ALL.map(preferences::PlayerLayout::label),
                            cx.global::<Preferences>().player_layout as usize,
                        )
                        .scaled(self.scale)
                        .on_change(|index, _, cx| {
                            preferences::change(cx, |p| {
                                p.player_layout = preferences::PlayerLayout::ALL[index]
                            })
                        })
                    },
                    cx,
                    window,
                ),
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
                unavailable::row("settings.option_playback_source_link", self, cx),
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
                #[cfg(not(windows))]
                unavailable::row("settings.option_motion_cover", self, cx),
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
        self.section(
            "settings.player_background",
            [
                self.row(
                    settings::PLAYER_BACKGROUND,
                    |_window, cx| {
                        crate::select_field::SelectField::new(
                            "player-background",
                            crate::i18n::text(settings::PLAYER_BACKGROUND.key),
                            &preferences::PlayerBackground::labels(),
                            cx.global::<Preferences>().player_background.index(),
                        )
                        .scaled(self.scale)
                        .on_change(|index, _, cx| {
                            preferences::change(cx, |p| {
                                p.player_background = preferences::PlayerBackground::ALL[index]
                            })
                        })
                    },
                    cx,
                    window,
                ),
                unavailable::row("settings.option_animated_background", self, cx),
                unavailable::row("settings.option_player_bg_renderer", self, cx),
                unavailable::row("settings.option_player_bg_flow_speed", self, cx),
                unavailable::row("settings.option_player_bg_render_scale", self, cx),
                unavailable::row("settings.option_player_bg_fps", self, cx),
                unavailable::row("settings.option_player_bg_freeze_on_pause", self, cx),
                unavailable::row("settings.option_player_bg_beat", self, cx),
            ],
            cx,
        )
    }
}

describe_settings! {
    BAR_MODE = Setting::text(Category::Appearance, "settings.bar_mode", "settings.bar_mode_help").with_status(Status::Beta).child_of(SHOW_LYRIC_WHILE_PLAYING, SettingVisibility::BarLyrics);
    BAR_QUALITY = Setting::text(Category::Appearance, "settings.bar_quality", "settings.bar_quality_help").with_status(Status::Beta);
    SOURCE_BADGE = Setting::text(Category::Appearance, "settings.source_badge", "settings.source_badge_help").with_status(Status::Beta);
    SCREEN_AWAKE = Setting::text(Category::Appearance, "settings.screen_awake", "settings.screen_awake_help").with_status(Status::Beta).when(|_, _| cfg!(windows));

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
    FONT_SETTINGS = Setting::text(
        Category::Appearance,
        "settings.font_settings",
        "settings.configure_fonts_for_the_app_lyrics_and_external_lyric_windows",
    );
    SONG_LIST_STYLE = Setting::text(
        Category::Appearance,
        "settings.song_list_style",
        "settings.display_density_of_song_lists",
    );
    COLLAPSE_SIDEBAR = Setting::text(
        Category::Appearance,
        "settings.collapse_sidebar",
        "settings.collapse_the_sidebar_to_icon_only_mode",
    );
    SHOW_PLAYLIST_COVERS = Setting::text(
        Category::Appearance,
        "settings.show_playlist_covers",
        "settings.show_playlist_covers_instead_of_default_icons_in_the_sidebar",
    );
    CUSTOMIZE_SIDEBAR = Setting::text(
        Category::Appearance,
        "sidebar.customize_sidebar",
        "sidebar.customize_description",
    );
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
    SHOW_LYRIC_WHILE_PLAYING = Setting::text(
        Category::Appearance,
        "settings.show_lyric_while_playing",
        "settings.replace_artist_name_with_current_lyric_in_the_bottom_player_ba",
    );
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
    TIME_DISPLAY_FORMAT = Setting::text(
        Category::Appearance,
        "settings.time_display_format",
        "settings.how_to_display_time_in_the_player_bar_and_full_player_click_to",
    );
    PLAYER_BACKGROUND = Setting::text(
        Category::Appearance,
        "settings.player_background",
        "settings.background_type_of_the_full_screen_player",
    );
    MOTION_COVER = Setting::text(Category::Appearance, "settings.option_motion_cover", "settings.motion_source_help").with_status(Status::Beta);
    PLAYER_LAYOUT = Setting::text(
        Category::Appearance,
        "settings.player_layout",
        "settings.player_layout_help",
    ).with_status(Status::Beta);
    COVER_LYRICS_RATIO = Setting::text(
        Category::Appearance,
        "settings.cover_lyrics_ratio",
        "settings.width_ratio_of_artwork_and_lyrics_in_the_player",
    );
    AUTO_CENTER_COVER = Setting::text(
        Category::Appearance,
        "settings.auto_center_cover",
        "settings.center_cover_and_hide_lyric_area_when_no_lyrics_available",
    );
    FOLLOW_COVER_COLOR = Setting::text(
        Category::Appearance,
        "settings.follow_cover_color",
        "settings.lyric_color_follows_the_current_cover_art",
    );
    AUTO_IMMERSIVE_MODE = Setting::text(
        Category::Appearance,
        "settings.auto_immersive_mode",
        "settings.hide_top_bottom_bars_and_the_cursor_when_the_mouse_is_idle_or",
    );
}
