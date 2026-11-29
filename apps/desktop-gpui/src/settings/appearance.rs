use super::*;

impl SettingsView {
    pub(super) fn appearance(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        vec![
            self.appearance_theme(window, cx),
            self.appearance_fonts(window, cx),
            self.appearance_layout(window, cx),
            self.appearance_motion(window, cx),
            self.appearance_bar(window, cx),
            self.appearance_player(window, cx),
        ]
    }

    fn appearance_theme(&self, window: &mut Window, cx: &mut App) -> Section {
        use preferences::ColorMode;
        let mode = cx.global::<Preferences>().color_mode;
        let modes = [ColorMode::Light, ColorMode::Dark, ColorMode::System];
        let custom = self
            .lazy_row(
                "settings.custom_theme_color",
                crate::tr!("settings.primary_color_used_by_the_custom_source"),
                |_, _| self.custom_color.clone(),
                cx,
                window,
            )
            .child_of(
                "settings.theme_color_source",
                SettingVisibility::CustomTheme,
            );
        self.section(
            "settings.theme",
            [
                self.lazy_row(
                    "settings.theme_mode",
                    crate::tr!("settings.application_color_theme"),
                    |_window, _cx| {
                        crate::select_field::SelectField::new(
                            "theme-mode",
                            crate::tr!("settings.theme_mode"),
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
                self.lazy_row(
                    "settings.theme_color_source",
                    crate::tr!("settings.how_the_theme_color_is_determined"),
                    |_window, cx| {
                        crate::select_field::SelectField::new(
                            "theme-source",
                            crate::tr!("settings.theme_color_source"),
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
                    (
                        "settings.global_tint",
                        crate::tr!("settings.apply_theme_color_tint_to_the_entire_interface"),
                    ),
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
            [self.lazy_row(
                "settings.font_settings",
                crate::tr!(
                    "settings.configure_fonts_for_the_app_lyrics_and_external_lyric_windows"
                ),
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
                self.lazy_row(
                    "settings.song_list_style",
                    crate::tr!("settings.display_density_of_song_lists"),
                    |_window, cx| {
                        crate::select_field::SelectField::new(
                            "track-density",
                            crate::tr!("settings.song_list_style"),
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
                    (
                        "settings.collapse_sidebar",
                        crate::tr!("settings.collapse_the_sidebar_to_icon_only_mode"),
                    ),
                    |p| p.collapsed_sidebar,
                    |p, v| p.collapsed_sidebar = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "sidebar-playlist-cover",
                    (
                        "settings.show_playlist_covers",
                        crate::tr!(
                            "settings.show_playlist_covers_instead_of_default_icons_in_the_sidebar"
                        ),
                    ),
                    |p| p.sidebar_playlist_cover,
                    |p, v| p.sidebar_playlist_cover = v,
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
            (
                "settings.reduce_motion",
                crate::tr!("settings.reduce_interface_motion_and_resource_usage"),
            ),
            |p| p.reduce_motion,
            |p, v| p.reduce_motion = v,
            window,
            cx,
        );
        let fade = cx.global::<Preferences>().route_fade;
        let route = self.lazy_row(
            "settings.page_transition",
            crate::tr!("settings.animation_effect_when_switching_pages"),
            |_window, _cx| {
                crate::select_field::SelectField::new(
                    "route-transition",
                    crate::tr!("settings.page_transition"),
                    &[crate::tr!("settings.none"), crate::tr!("settings.fade")],
                    usize::from(fade),
                )
                .scaled(self.scale)
                .on_change(|index, _, cx| preferences::change(cx, |p| p.route_fade = index == 1))
            },
            cx,
            window,
        );
        self.section("settings.transitions_animations", [reduce, route], cx)
    }

    fn appearance_bar(&self, window: &mut Window, cx: &mut App) -> Section {
        let time = self.lazy_row(
            "settings.time_display_format",
            crate::tr!("settings.how_to_display_time_in_the_player_bar_and_full_player_click_to"),
            |_window, cx| {
                crate::select_field::SelectField::new(
                    "time-format",
                    crate::tr!("settings.time_display_format"),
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
        let progress_lyrics = self
            .toggle(
                "progress-lyrics",
                (
                    "settings.show_lyric_in_tooltip",
                    crate::tr!("settings.display_the_current_lyric_line_in_the_progress_tooltip"),
                ),
                |p| p.progress_lyrics,
                |p, v| p.progress_lyrics = v,
                window,
                cx,
            )
            .child_of(
                "settings.show_progress_tooltip",
                SettingVisibility::ProgressTooltip,
            );
        self.section(
            "settings.player_bar",
            [
                self.toggle(
                    "bar-lyrics",
                    ("settings.show_lyric_while_playing", crate::tr!("settings.replace_artist_name_with_current_lyric_in_the_bottom_player_ba")),
                    |p| p.bar_lyrics,
                    |p, v| p.bar_lyrics = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "progress-tooltip",
                    ("settings.show_progress_tooltip", crate::tr!("settings.show_a_tooltip_when_dragging_the_progress_bar")),
                    |p| p.progress_tooltip,
                    |p, v| p.progress_tooltip = v,
                    window,
                    cx,
                ),
                progress_lyrics,
                self.toggle(
                    "snap-to-lyric",
                    ("settings.snap_to_nearest_lyric", crate::tr!("settings.automatically_snap_to_the_nearest_lyric_line_when_adjusting_pr")),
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
        let ratio = self.lazy_row(
            "settings.cover_lyrics_ratio",
            crate::tr!("settings.width_ratio_of_artwork_and_lyrics_in_the_player"),
            |_window, _cx| {
                super::slider::SettingSlider::new(
                    &self.ratio.state,
                    crate::tr!("settings.cover_lyrics_ratio"),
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
                self.lazy_row(
                    "settings.player_background",
                    crate::tr!("settings.background_type_of_the_full_screen_player"),
                    |_window, cx| {
                        crate::select_field::SelectField::new(
                            "player-background",
                            crate::tr!("settings.player_background"),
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
                self.lazy_row(
                    "settings.artwork_layout",
                    crate::tr!("settings.how_artwork_appears_in_the_full_player"),
                    |_window, cx| {
                        crate::select_field::SelectField::new(
                            "cover-layout",
                            crate::tr!("settings.artwork_layout"),
                            &[
                                crate::tr!("collections.default"),
                                crate::tr!("settings.fullscreen_cover"),
                            ],
                            usize::from(cx.global::<Preferences>().fullscreen_cover),
                        )
                        .scaled(self.scale)
                        .on_change(|index, _, cx| {
                            preferences::change(cx, |p| p.fullscreen_cover = index == 1)
                        })
                    },
                    cx,
                    window,
                ),
                ratio,
                self.toggle(
                    "auto-center",
                    (
                        "settings.auto_center_cover",
                        crate::tr!(
                            "settings.center_cover_and_hide_lyric_area_when_no_lyrics_available"
                        ),
                    ),
                    |p| p.auto_center_cover,
                    |p, v| p.auto_center_cover = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "follow-cover-color",
                    (
                        "settings.follow_cover_color",
                        crate::tr!("settings.lyric_color_follows_the_current_cover_art"),
                    ),
                    |p| p.follow_cover_color,
                    |p, v| p.follow_cover_color = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "auto-immersive",
                    (
                        "settings.auto_immersive_mode",
                        crate::tr!(
                            "settings.hide_top_bottom_bars_and_the_cursor_when_the_mouse_is_idle_or"
                        ),
                    ),
                    |p| p.auto_immersive,
                    |p, v| p.auto_immersive = v,
                    window,
                    cx,
                ),
            ],
            cx,
        )
    }
}
