use super::*;
use audio::Change;

impl SettingsView {
    pub(super) fn playback(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let audio = self.audio.read(cx);
        let busy = audio.busy();
        let disabled = audio.disabled();
        let value = audio.value.clone();
        let snapshot = value.as_ref().map(|v| &v.snapshot);
        let devices = value.as_ref().map_or(&[][..], |v| v.devices.as_slice());
        let values = snapshot.map(|s| &s.desired);
        let mut options = vec![devices.iter().find(|d| d.is_default).map_or_else(
            || crate::tr!("settings.system_default").to_owned(),
            |d| crate::tf!("settings.system_default_994", a0 = d.name),
        )];
        options.extend(devices.iter().map(|d| d.name.clone()));
        let mut ids: Vec<_> = std::iter::once(None)
            .chain(devices.iter().map(|d| Some(d.id)))
            .collect();
        let selected_id = values.and_then(|v| v.device_id);
        let selected = ids
            .iter()
            .position(|id| *id == selected_id)
            .unwrap_or_else(|| {
                // Keep a disconnected device visible instead of falsely claiming that
                // the saved configuration has switched to the system default.
                options.push(crate::tr!("settings.device_unavailable").into());
                ids.push(selected_id);
                ids.len() - 1
            });
        let exclusive = values.is_some_and(|v| v.exclusive_mode);
        let normalization = values.is_some_and(|v| v.loudness.enabled);
        let prefetch = values.is_some_and(|v| v.use_next_prefetch);
        let mut sections = Vec::new();
        if settings::SETTINGS_COULD_NOT_BE_UPDATED.is_available(self, cx) {
            let model = self.audio.clone();
            sections.push(self.section(
                "settings.audio_settings",
                [self.row(
                    settings::SETTINGS_COULD_NOT_BE_UPDATED,
                    |_window, _cx| {
                        crate::controls::ActionButton::labeled(
                            "audio-retry",
                            crate::tr!("cloud.retry"),
                            32.,
                        )
                        .disabled(busy)
                        .scaled(self.scale)
                        .on_click(move |_, _, cx| model.update(cx, |m, cx| m.refresh(cx)))
                    },
                    cx,
                    window,
                )],
                cx,
            ));
        }
        let toggle =
            |id, label, checked, change: fn(bool) -> Change, window: &mut Window, cx: &mut App| {
                let model = self.audio.clone();
                crate::controls::toggle_scaled(id, label, checked, self.scale, window, cx)
                    .disabled(disabled)
                    .when(disabled, |el| el.opacity(0.5))
                    .on_change(move |value, _, _, cx| {
                        model.update(cx, |m, cx| m.change(change(value), cx))
                    })
            };
        sections.push(self.section(
            "settings.playback_control",
            [
                self.toggle(
                    "auto-play-on-startup",
                    settings::AUTO_PLAY,
                    |p| p.auto_play_on_startup,
                    |p, value| p.auto_play_on_startup = value,
                    window,
                    cx,
                ),
                self.toggle(
                    "remember-playback-progress",
                    settings::REMEMBER_PROGRESS,
                    |p| p.remember_playback_progress,
                    |p, value| p.remember_playback_progress = value,
                    window,
                    cx,
                ),
                unavailable::row("settings.option_fade_enabled", self, cx),
                unavailable::row("settings.option_fade_duration", self, cx),
                self.row(
                    settings::LOUDNESS_NORMALIZATION,
                    |window, cx| {
                        toggle(
                            "audio-normalization",
                            crate::i18n::text(settings::LOUDNESS_NORMALIZATION.key),
                            normalization,
                            Change::Loudness,
                            window,
                            cx,
                        )
                    },
                    cx,
                    window,
                ),
            ],
            cx,
        ));
        use preferences::PlayScope;
        let play_scope = |id: &'static str,
                          setting: Setting,
                          read: fn(&Preferences) -> PlayScope,
                          write: fn(&mut Preferences, PlayScope),
                          cx: &mut App| {
            crate::select_field::SelectField::new(
                id,
                crate::i18n::text(setting.key),
                &[
                    crate::tr!("settings.play_current_song"),
                    crate::tr!("settings.play_from_list"),
                ],
                usize::from(read(cx.global::<Preferences>()) == PlayScope::List),
            )
            .scaled(self.scale)
            .on_change(move |index, _, cx| {
                let scope = if index == 0 {
                    PlayScope::Track
                } else {
                    PlayScope::List
                };
                preferences::change(cx, |p| write(p, scope));
            })
        };
        sections.push(self.section(
            "settings.group_transport",
            [
                self.row(
                    settings::SEARCH_PLAY_BEHAVIOR,
                    |_window, cx| {
                        play_scope(
                            "search-play-scope",
                            settings::SEARCH_PLAY_BEHAVIOR,
                            |p| p.search_play_scope,
                            |p, scope| p.search_play_scope = scope,
                            cx,
                        )
                    },
                    cx,
                    window,
                ),
                self.row(
                    settings::SONG_LIST_PLAY_BEHAVIOR,
                    |_window, cx| {
                        play_scope(
                            "song-list-play-scope",
                            settings::SONG_LIST_PLAY_BEHAVIOR,
                            |p| p.song_list_play_scope,
                            |p, scope| p.song_list_play_scope = scope,
                            cx,
                        )
                    },
                    cx,
                    window,
                ),
            ],
            cx,
        ));
        let mut sources = self.online_rows(window, cx);
        sources.push(self.row(
            settings::PRELOAD_NEXT_TRACK,
            |window, cx| {
                toggle(
                    "audio-prefetch",
                    crate::i18n::text(settings::PRELOAD_NEXT_TRACK.key),
                    prefetch,
                    Change::Prefetch,
                    window,
                    cx,
                )
            },
            cx,
            window,
        ));
        if settings::AUDIO_SOURCE_SETTINGS_COULD_NOT_BE_UPDATED.is_available(self, cx) {
            let model = self.online.clone();
            let online_busy = self.online.read(cx).busy();
            sources.push(self.row(
                settings::AUDIO_SOURCE_SETTINGS_COULD_NOT_BE_UPDATED,
                |_window, _cx| {
                    crate::controls::ActionButton::labeled(
                        "online-retry",
                        crate::tr!("cloud.retry"),
                        32.,
                    )
                    .scaled(self.scale)
                    .disabled(online_busy)
                    .on_click(move |_, _, cx| model.update(cx, |m, cx| m.refresh(cx)))
                },
                cx,
                window,
            ));
        }
        sections.push(self.section("settings.audio_source", sources, cx));
        sections.push(unavailable::section("settings.group_mix", self, cx));
        let mut scrobble = self.section(
            "settings.scrobble",
            [
                self.scrobble_row(window, cx),
                unavailable::row("settings.option_netease_scrobble_mode", self, cx),
            ],
            cx,
        );
        scrobble.beta = true;
        sections.push(scrobble);
        let width = cx.global::<Preferences>().spectrum_bar_width as f32;
        slider::sync(&self.spectrum_width.state, width, window, cx);
        let mut spectrum = self.section(
            "settings.music_spectrum",
            [
                self.toggle(
                    "spectrum-enabled",
                    settings::ENABLE_SPECTRUM,
                    |p| p.spectrum_enabled,
                    |p, value| p.spectrum_enabled = value,
                    window,
                    cx,
                ),
                self.row(
                    settings::BAR_WIDTH,
                    |_window, _cx| {
                        super::slider::SettingSlider::new(
                            &self.spectrum_width.state,
                            crate::i18n::text(settings::BAR_WIDTH.key),
                            &[1., 4., 8., 12.],
                        )
                        .scaled(self.scale)
                    },
                    cx,
                    window,
                ),
                self.toggle(
                    "spectrum-reverse",
                    settings::REVERSE_SPECTRUM,
                    |p| p.spectrum_reverse,
                    |p, value| p.spectrum_reverse = value,
                    window,
                    cx,
                ),
            ],
            cx,
        );
        spectrum.beta = true;
        sections.push(spectrum);
        let model = self.audio.clone();
        let owner = cx.entity().downgrade();
        sections.push(self.section(
            "player.output_device",
            [
                self.row(
                    settings::OUTPUT_DEVICE,
                    move |_window, _cx| {
                        crate::select_field::SelectField::new(
                            "audio-device",
                            crate::i18n::text(settings::OUTPUT_DEVICE.key),
                            &options,
                            selected,
                        )
                        .scaled(self.scale)
                        .disabled(disabled)
                        .on_change(move |index, _, cx| {
                            model.update(cx, |m, cx| m.change(Change::Device(ids[index]), cx))
                        })
                    },
                    cx,
                    window,
                ),
                unavailable::row("settings.option_remember_device_volume", self, cx),
                self.row(
                    settings::AUDIO_OUTPUT_MODE,
                    move |_window, _cx| {
                        crate::select_field::SelectField::new(
                            "audio-output-mode",
                            crate::i18n::text(settings::AUDIO_OUTPUT_MODE.key),
                            &[
                                crate::tr!("player.shared_mode"),
                                crate::tr!("settings.wasapi_exclusive_mode"),
                            ],
                            usize::from(exclusive),
                        )
                        .scaled(self.scale)
                        .disabled(disabled)
                        .on_change(move |index, window, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                if index == usize::from(exclusive) {
                                    return;
                                }
                                if index == 1 {
                                    this.audio_restore_focus.capture(window, cx);
                                    this.exclusive_confirm = true;
                                    this.audio_confirm_focus.focus(window, cx);
                                    cx.notify();
                                } else {
                                    this.audio
                                        .update(cx, |m, cx| m.change(Change::Exclusive(false), cx));
                                }
                            });
                        })
                    },
                    cx,
                    window,
                ),
                unavailable::row("settings.option_pause_on_device_switch", self, cx),
            ],
            cx,
        ));
        sections
    }

    fn scrobble_row(&self, window: &mut Window, cx: &mut Context<Self>) -> SettingRow {
        let online = self.online.read(cx);
        let disabled = online.disabled();
        let enabled = online
            .value
            .as_ref()
            .is_some_and(|v| v.ncm_scrobble_enabled);
        let model = self.online.clone();
        self.row(
            settings::NCM_SCROBBLE,
            |window, cx| {
                crate::controls::toggle_scaled(
                    "online-scrobble",
                    crate::i18n::text(settings::NCM_SCROBBLE.key),
                    enabled,
                    self.scale,
                    window,
                    cx,
                )
                .disabled(disabled)
                .when(disabled, |el| el.opacity(0.5))
                .on_change(move |value, _, _, cx| {
                    model.update(cx, |m, cx| m.change(online::Change::Scrobble(value), cx))
                })
            },
            cx,
            window,
        )
    }

    fn online_rows(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<SettingRow> {
        let online = self.online.read(cx);
        let disabled = online.disabled();
        let value = online.value.clone();
        let current = value.as_ref();
        let level = current.map(|v| v.default_level.as_str());
        let mut labels: Vec<String> = online::labels().iter().map(|v| (*v).to_owned()).collect();
        let selected = sumi_application::stream_quality::QualityPreference::COMMON
            .iter()
            .position(|v| Some(v.ncm().code()) == level)
            .unwrap_or_else(|| {
                if let Some(level) = level {
                    // Preserve a service tier not present in this reference's five options.
                    labels.push(crate::tf!("settings.current_quality_1013", level = level));
                    labels.len() - 1
                } else {
                    2
                }
            });
        let quality_model = self.online.clone();
        let trial_model = self.online.clone();

        vec![
            self.row(
                settings::ONLINE_AUDIO_QUALITY,
                |_window, _cx| {
                    crate::select_field::SelectField::new(
                        "online-quality",
                        crate::i18n::text(settings::ONLINE_AUDIO_QUALITY.key),
                        &labels,
                        selected,
                    )
                    .scaled(self.scale)
                    .disabled(disabled)
                    .on_change(move |index, _, cx| {
                        if let Some(level) =
                            sumi_application::stream_quality::QualityPreference::COMMON.get(index)
                        {
                            quality_model.update(cx, |m, cx| {
                                m.change(online::Change::Quality(level.ncm().code()), cx)
                            });
                        }
                    })
                },
                cx,
                window,
            ),
            self.row(
                settings::ALLOW_TRIAL_PLAYBACK,
                |window, cx| {
                    crate::controls::toggle_scaled(
                        "online-trial",
                        crate::i18n::text(settings::ALLOW_TRIAL_PLAYBACK.key),
                        current.is_some_and(|v| v.allow_trial_playback),
                        self.scale,
                        window,
                        cx,
                    )
                    .disabled(disabled)
                    .when(disabled, |el| el.opacity(0.5))
                    .on_change(move |value, _, _, cx| {
                        trial_model.update(cx, |m, cx| m.change(online::Change::Trial(value), cx))
                    })
                },
                cx,
                window,
            ),
        ]
    }

    pub(super) fn audio_confirmation(&self, cx: &Context<Self>) -> impl IntoElement {
        let owner = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "audio-exclusive",
            self.exclusive_confirm,
            crate::tr!("settings.switch_to_exclusive_mode"),
            crate::tr!("settings.exclusive_mode_bypasses_the_system_mixer_player_volume_and_equ"),
            self.audio_confirm_focus.clone(),
            move |confirmed, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.exclusive_confirm = false;
                    this.audio_restore_focus.restore_if_owned_by(
                        &this.audio_confirm_focus,
                        window,
                        cx,
                    );
                    if confirmed {
                        this.audio
                            .update(cx, |m, cx| m.change(Change::Exclusive(true), cx));
                    }
                    cx.notify();
                });
            },
        )
        .warning()
    }
}

describe_settings! {
    AUTO_PLAY = Setting::text(Category::Player, "settings.option_auto_play", "settings.auto_play_on_startup_help");
    REMEMBER_PROGRESS = Setting::text(Category::Player, "settings.option_remember_last_track", "settings.remember_playback_progress_help");
    SEARCH_PLAY_BEHAVIOR = Setting::text(Category::Player, "settings.option_search_play_behavior", "settings.search_play_behavior_help");
    SONG_LIST_PLAY_BEHAVIOR = Setting::text(Category::Player, "settings.option_song_list_play_behavior", "settings.song_list_play_behavior_help");
    NCM_SCROBBLE = Setting::text(Category::Player, "settings.ncm_scrobble", "settings.ncm_scrobble_help").with_status(Status::Beta);

    SETTINGS_COULD_NOT_BE_UPDATED = Setting::text(
        Category::Player,
        "settings.settings_could_not_be_updated",
        "settings.your_last_confirmed_settings_have_been_kept_try_again",
    ).when(audio_failed);
    LOUDNESS_NORMALIZATION = Setting::dynamic(
        Category::Player,
        "settings.loudness_normalization",
        normalization_description,
    );
    ONLINE_AUDIO_QUALITY = Setting::text(
        Category::Player,
        "settings.online_audio_quality",
        "settings.preferred_quality_for_online_tracks_the_actual_level_depends_o",
    );
    ALLOW_TRIAL_PLAYBACK = Setting::text(
        Category::Player,
        "settings.allow_trial_playback",
        "settings.play_trial_clips_returned_by_the_platform_only_when_full_sourc",
    );
    AUDIO_SOURCE_SETTINGS_COULD_NOT_BE_UPDATED = Setting::text(
        Category::Player,
        "settings.audio_source_settings_could_not_be_updated",
        "settings.your_last_confirmed_settings_have_been_kept_try_again",
    ).when(online_failed);
    PRELOAD_NEXT_TRACK = Setting::dynamic(
        Category::Player,
        "settings.preload_next_track",
        prefetch_description,
    );
    ENABLE_SPECTRUM = Setting::text(
        Category::Player,
        "settings.enable_spectrum",
        "settings.real_time_spectrum_analysis_adds_some_cpu_load_consider_disabl",
    );
    BAR_WIDTH = Setting::text(
        Category::Player,
        "settings.bar_width",
        "settings.smaller_values_give_thinner_denser_bars",
    ).child_of(ENABLE_SPECTRUM, SettingVisibility::SpectrumEnabled);
    REVERSE_SPECTRUM = Setting::text(
        Category::Player,
        "settings.reverse_spectrum",
        "settings.when_enabled_the_frequency_of_the_bars_decreases_from_the_cent",
    ).child_of(ENABLE_SPECTRUM, SettingVisibility::SpectrumEnabled);
    OUTPUT_DEVICE = Setting::dynamic(
        Category::Player,
        "player.output_device",
        device_description,
    );
    AUDIO_OUTPUT_MODE = Setting::dynamic(
        Category::Player,
        "settings.audio_output_mode",
        output_mode_description,
    );
}

fn audio_failed(view: &SettingsView, cx: &App) -> bool {
    view.audio.read(cx).error.is_some()
}
fn online_failed(view: &SettingsView, cx: &App) -> bool {
    view.online.read(cx).error.is_some()
}
fn applied_description(
    view: &SettingsView,
    cx: &App,
    field: &str,
    key: &'static str,
) -> SharedString {
    let text = crate::i18n::text(key);
    view.audio
        .read(cx)
        .value
        .as_ref()
        .map_or_else(
            || text.to_owned(),
            |audio| audio::description(&audio.snapshot, field, text),
        )
        .into()
}
fn normalization_description(view: &SettingsView, cx: &App) -> SharedString {
    applied_description(
        view,
        cx,
        "loudness_enabled",
        "settings.automatically_balance_volume_levels_between_tracks",
    )
}
fn prefetch_description(view: &SettingsView, cx: &App) -> SharedString {
    applied_description(
        view,
        cx,
        "use_next_prefetch",
        "settings.cache_and_decode_the_next_track_in_advance_which_may_increase",
    )
}
fn device_description(view: &SettingsView, cx: &App) -> SharedString {
    applied_description(view, cx, "device_id", "settings.select_audio_output_device")
}
fn output_mode_description(view: &SettingsView, cx: &App) -> SharedString {
    applied_description(
        view,
        cx,
        "exclusive_mode",
        "settings.select_the_current_windows_wasapi_audio_output_mode",
    )
}
