use super::*;

impl SettingsView {
    pub(super) fn appearance(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        use preferences::ColorMode;
        let mode = cx.global::<Preferences>().color_mode;
        let modes = [ColorMode::Light, ColorMode::Dark, ColorMode::System];
        let selector = crate::select_field::SelectField::new(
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
        .on_change(move |index, _, cx| preferences::change(cx, |p| p.color_mode = modes[index]));
        let source = crate::select_field::SelectField::new(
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
            preferences::change(cx, |p| p.theme_source = preferences::ThemeSource::ALL[i])
        });
        let custom = self
            .row(
                "settings.custom_theme_color",
                crate::tr!("settings.primary_color_used_by_the_custom_source"),
                self.custom_color.clone(),
                cx,
            )
            .child_of(
                "settings.theme_color_source",
                cx.global::<Preferences>().theme_source == preferences::ThemeSource::Custom,
            );
        let theme = self.section(
            "settings.theme",
            [
                self.row(
                    "settings.theme_mode",
                    crate::tr!("settings.application_color_theme"),
                    selector,
                    cx,
                ),
                self.row(
                    "settings.theme_color_source",
                    crate::tr!("settings.how_the_theme_color_is_determined"),
                    source,
                    cx,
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
        );
        let fonts = self.fonts.clone();
        let font = self.section(
            "settings.fonts",
            [self.row(
                "settings.font_settings",
                crate::tr!(
                    "settings.configure_fonts_for_the_app_lyrics_and_external_lyric_windows"
                ),
                crate::controls::ActionButton::labeled(
                    "configure-fonts",
                    crate::tr!("settings.configure"),
                    "",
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
                }),
                cx,
            )],
            cx,
        );
        let layout = self.section(
            "settings.layout",
            [
                self.row(
                    "settings.song_list_style",
                    crate::tr!("settings.display_density_of_song_lists"),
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
                    }),
                    cx,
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
        );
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
        let select = crate::select_field::SelectField::new(
            "route-transition",
            crate::tr!("settings.page_transition"),
            &[crate::tr!("settings.none"), crate::tr!("settings.fade")],
            usize::from(fade),
        )
        .scaled(self.scale)
        .on_change(|index, _, cx| preferences::change(cx, |p| p.route_fade = index == 1));
        let route = self.row(
            "settings.page_transition",
            crate::tr!("settings.animation_effect_when_switching_pages"),
            select,
            cx,
        );
        let motion = self.section("settings.transitions_animations", [reduce, route], cx);
        let time = self.row(
            "settings.time_display_format",
            crate::tr!("settings.how_to_display_time_in_the_player_bar_and_full_player_click_to"),
            crate::select_field::SelectField::new(
                "time-format",
                crate::tr!("settings.time_display_format"),
                &preferences::TimeFormat::labels(),
                cx.global::<Preferences>().time_format.index(),
            )
            .scaled(self.scale)
            .on_change(|index, _, cx| {
                preferences::change(cx, |p| p.time_format = preferences::TimeFormat::ALL[index])
            }),
            cx,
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
                cx.global::<Preferences>().progress_tooltip,
            );
        let bar = self.section(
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
        );
        let slider = super::slider::SettingSlider::new(
            &self.ratio,
            crate::tr!("settings.cover_lyrics_ratio"),
            &[0.3, 0.45, 0.6],
        )
        .percent()
        .scaled(self.scale);
        let ratio = self.row(
            "settings.cover_lyrics_ratio",
            crate::tr!("settings.width_ratio_of_artwork_and_lyrics_in_the_player"),
            slider,
            cx,
        );
        let full = self.section(
            "settings.player_view",
            [
                self.row(
                    "settings.player_background",
                    crate::tr!("settings.background_type_of_the_full_screen_player"),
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
                    }),
                    cx,
                ),
                self.row(
                    "settings.artwork_layout",
                    crate::tr!("settings.how_artwork_appears_in_the_full_player"),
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
                    }),
                    cx,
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
        );
        vec![theme, font, layout, motion, bar, full]
    }
}
