use super::*;
use audio::Change;

impl SettingsView {
    pub(super) fn playback(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let audio = self.audio.read(cx);
        let busy = audio.busy();
        let disabled = audio.disabled();
        let failed = audio.error.is_some();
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
        let normalization = values.is_some_and(|v| v.loudness_enabled);
        let prefetch = values.is_some_and(|v| v.use_next_prefetch);
        let description = |field: &str, text: &str| {
            snapshot.map_or_else(|| text.to_owned(), |s| audio::description(s, field, text))
        };
        let mut sections = Vec::new();
        if failed {
            let model = self.audio.clone();
            sections.push(self.section(
                "settings.audio_settings",
                [self.lazy_row(
                    "settings.settings_could_not_be_updated",
                    crate::tr!("settings.your_last_confirmed_settings_have_been_kept_try_again"),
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
            [self.lazy_row(
                "settings.loudness_normalization",
                description(
                    "loudness_enabled",
                    crate::tr!("settings.automatically_balance_volume_levels_between_tracks"),
                ),
                |window, cx| {
                    toggle(
                        "audio-normalization",
                        crate::tr!("settings.loudness_normalization"),
                        normalization,
                        Change::Loudness,
                        window,
                        cx,
                    )
                },
                cx,
                window,
            )],
            cx,
        ));
        let mut sources = self.online_rows(window, cx);
        sources.push(self.lazy_row(
            "settings.preload_next_track",
            description(
                "use_next_prefetch",
                crate::tr!(
                    "settings.cache_and_decode_the_next_track_in_advance_which_may_increase"
                ),
            ),
            |window, cx| {
                toggle(
                    "audio-prefetch",
                    crate::tr!("settings.preload_next_track"),
                    prefetch,
                    Change::Prefetch,
                    window,
                    cx,
                )
            },
            cx,
            window,
        ));
        sections.push(self.section("settings.audio_source", sources, cx));
        let width = cx.global::<Preferences>().spectrum_bar_width as f32;
        if !self.search_metadata_only.get() {
            slider::sync(&self.spectrum_width.state, width, window, cx);
        }
        let mut spectrum = self.section(
            "settings.music_spectrum",
            [
                self.toggle(
                    "spectrum-enabled",
                    (
                        "settings.enable_spectrum",
                        crate::tr!("settings.real_time_spectrum_analysis_adds_some_cpu_load_consider_disabl"),
                    ),
                    |p| p.spectrum_enabled,
                    |p, value| p.spectrum_enabled = value,
                    window,
                    cx,
                ),
                self.lazy_row(
                    "settings.bar_width",
                    crate::tr!("settings.smaller_values_give_thinner_denser_bars"),
                    |_window, _cx| { super::slider::SettingSlider::new(
                        &self.spectrum_width.state,
                        crate::tr!("settings.bar_width"),
                        &[1., 4., 8., 12.],
                    )
                    .scaled(self.scale) },
                    cx,
                    window,
                )
                .child_of("settings.enable_spectrum", SettingVisibility::SpectrumEnabled),
                self.toggle(
                    "spectrum-reverse",
                    ("settings.reverse_spectrum", crate::tr!("settings.when_enabled_the_frequency_of_the_bars_decreases_from_the_cent")),
                    |p| p.spectrum_reverse,
                    |p, value| p.spectrum_reverse = value,
                    window,
                    cx,
                )
                .child_of("settings.enable_spectrum", SettingVisibility::SpectrumEnabled),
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
                self.lazy_row(
                    "player.output_device",
                    description(
                        "device_id",
                        crate::tr!("settings.select_audio_output_device"),
                    ),
                    move |_window, _cx| {
                        crate::select_field::SelectField::new(
                            "audio-device",
                            crate::tr!("player.output_device"),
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
                self.lazy_row(
                    "settings.audio_output_mode",
                    description(
                        "exclusive_mode",
                        crate::tr!("settings.select_the_current_windows_wasapi_audio_output_mode"),
                    ),
                    move |_window, _cx| {
                        crate::select_field::SelectField::new(
                            "audio-output-mode",
                            crate::tr!("settings.audio_output_mode"),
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
                                    this.audio_restore_focus = window.focused(cx);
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
            ],
            cx,
        ));
        sections
    }

    fn online_rows(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<SettingRow> {
        let online = self.online.read(cx);
        let disabled = online.disabled();
        let busy = online.busy();
        let failed = online.error.is_some();
        let value = online.value.clone();
        let current = value.as_ref();
        let level = current.map(|v| v.default_level.as_str());
        let mut labels: Vec<String> = online::labels().iter().map(|v| (*v).to_owned()).collect();
        let selected = online::LEVELS
            .iter()
            .position(|v| Some(*v) == level)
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
        let mut rows = vec![
            self.lazy_row(
                "settings.online_audio_quality",
                crate::tr!(
                    "settings.preferred_quality_for_online_tracks_the_actual_level_depends_o"
                ),
                |_window, _cx| {
                    crate::select_field::SelectField::new(
                        "online-quality",
                        crate::tr!("settings.online_audio_quality"),
                        &labels,
                        selected,
                    )
                    .scaled(self.scale)
                    .disabled(disabled)
                    .on_change(move |index, _, cx| {
                        if let Some(level) = online::LEVELS.get(index) {
                            quality_model
                                .update(cx, |m, cx| m.change(online::Change::Quality(level), cx));
                        }
                    })
                },
                cx,
                window,
            ),
            self.lazy_row(
                "settings.allow_trial_playback",
                crate::tr!(
                    "settings.play_trial_clips_returned_by_the_platform_only_when_full_sourc"
                ),
                |window, cx| {
                    crate::controls::toggle_scaled(
                        "online-trial",
                        crate::tr!("settings.allow_trial_playback"),
                        current.is_some_and(|v| v.allow_trial_playback),
                        self.scale,
                        window,
                        cx,
                    )
                    .disabled(disabled)
                    .when(disabled, |el| el.opacity(0.5))
                    .on_change(move |value, _, _, cx| {
                        trial_model.update(cx, |m, cx| m.change(online::Change::Trial(value), cx));
                    })
                },
                cx,
                window,
            ),
        ];
        if failed {
            let model = self.online.clone();
            rows.push(self.lazy_row(
                "settings.audio_source_settings_could_not_be_updated",
                crate::tr!("settings.your_last_confirmed_settings_have_been_kept_try_again"),
                |_window, _cx| {
                    crate::controls::ActionButton::labeled(
                        "online-retry",
                        crate::tr!("cloud.retry"),
                        32.,
                    )
                    .scaled(self.scale)
                    .disabled(busy)
                    .on_click(move |_, _, cx| model.update(cx, |m, cx| m.refresh(cx)))
                },
                cx,
                window,
            ));
        }
        rows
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
                    if let Some(focus) = this.audio_restore_focus.take() {
                        focus.focus(window, cx);
                    }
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
