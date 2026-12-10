use super::*;
use crate::controls::ActionButton;
use crate::theme::tokens;
use preferences::maintenance::{self, Action};

enum Pending {
    Reset,
    Restore(Box<preferences::backup::Backup>),
    Clear,
    ConfirmClear,
    ChangeCache,
    DefaultCache,
}
pub(super) struct DataSettings {
    services: sumi_application::application::AppServices,
    pending: Option<Pending>,
    task: Option<Task<()>>,
    focus: FocusHandle,
    restore_focus: crate::modal::FocusRestore,
}
impl DataSettings {
    pub fn new(
        services: sumi_application::application::AppServices,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            services,
            pending: None,
            task: None,
            focus: cx.focus_handle(),
            restore_focus: crate::modal::FocusRestore::default(),
        }
    }
    fn confirm(&mut self, pending: Pending, window: &mut Window, cx: &mut Context<Self>) {
        self.pending = Some(pending);
        self.restore_focus.capture(window, cx);
        self.focus.focus(window, cx);
        cx.notify();
    }
    fn export(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let Ok(directory) = crate::runtime::data_directory() else {
            return;
        };
        let prompt = cx.prompt_for_new_path(&directory, Some("Sumi-settings.json"));
        let preferences = cx.global::<Preferences>().clone();
        let history = cx
            .global::<crate::search::history::HistoryStore>()
            .values()
            .to_vec();
        let services = self.services.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let Some(path) = prompt.await?? else {
                    return Ok(false);
                };
                let (audio, online) = services.settings().backup_settings()?.result().await?;
                cx.background_executor()
                    .spawn(async move {
                        preferences::backup::Backup::capture(preferences, audio, online, history)?
                            .save(&path)
                    })
                    .await?;
                anyhow::Ok(true)
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                match result {
                    Ok(true) => crate::feedback::show(
                        crate::tm!("settings.settings_backup_saved"),
                        false,
                        cx,
                    ),
                    Ok(false) => {}
                    Err(error) => crate::feedback::show(
                        crate::i18n::error(&error).context("settings.backup_failed", "error"),
                        true,
                        cx,
                    ),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let handle = window.window_handle();
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(crate::tr!("settings.choose_settings_backup").into()),
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let Some(path) = prompt.await??.and_then(|mut paths| paths.pop()) else {
                    return Ok(None);
                };
                let preferences = cx
                    .background_executor()
                    .spawn(async move { preferences::backup::load(&path) })
                    .await?;
                anyhow::Ok(Some(preferences))
            }
            .await;
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.task = None;
                    match result {
                        Ok(Some(preferences)) => {
                            this.confirm(Pending::Restore(Box::new(preferences)), window, cx)
                        }
                        Ok(None) => {}
                        Err(error) => crate::feedback::show(
                            crate::i18n::error(&error).context("settings.restore_failed", "error"),
                            true,
                            cx,
                        ),
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    pub(super) fn cache_directory(
        &mut self,
        default: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.task.is_none() {
            self.confirm(
                if default {
                    Pending::DefaultCache
                } else {
                    Pending::ChangeCache
                },
                window,
                cx,
            );
        }
    }

    fn apply(&mut self, pending: Pending, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(pending, Pending::Clear) {
            self.confirm(Pending::ConfirmClear, window, cx);
            return;
        }
        let picker = matches!(pending, Pending::ChangeCache).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(crate::tr!("settings.choose_an_empty_folder").into()),
            })
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let action = match pending {
                    Pending::Clear => unreachable!(),
                    Pending::ConfirmClear => Action::ClearData,
                    Pending::Restore(backup) => Action::Restore(backup),
                    Pending::Reset => Action::ResetSettings,
                    Pending::DefaultCache => Action::ChangeCache(None),
                    Pending::ChangeCache => {
                        let Some(path) = picker.unwrap().await??.and_then(|mut paths| paths.pop())
                        else {
                            return Ok(false);
                        };
                        Action::ChangeCache(Some(path))
                    }
                };
                cx.background_executor()
                        .spawn(async move {
                            maintenance::stage(&crate::runtime::data_directory()?, action)
                        })
                        .await?;
                anyhow::Ok(true)
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                match result {
                    Ok(true) => cx.restart(),
                    Err(error) => crate::feedback::show(
                        crate::i18n::error(&error).context("settings.operation_failed", "error"),
                        true,
                        cx,
                    ),
                    Ok(false) => (),
                }
                cx.notify();
            });
        }));
    }
}
impl Render for DataSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.entity().downgrade();
        let (title, message) = match self.pending {
            Some(Pending::Restore(_)) => (
                crate::tr!("settings.restore_settings_and_relaunch"),
                crate::tr!(
                    "settings.the_backup_will_replace_your_settings_after_restart_playlists"
                ),
            ),
            Some(Pending::Clear) => (
                crate::tr!("settings.clear_all_data"),
                crate::tr!(
                    "settings.playlists_sign_in_state_caches_and_settings_will_be_cleared_th"
                ),
            ),
            Some(Pending::ConfirmClear) => (
                crate::tr!("settings.clear_data_and_restart"),
                crate::tr!(
                    "settings.application_data_will_be_permanently_cleared_after_restart_ori"
                ),
            ),
            Some(Pending::ChangeCache) => (
                crate::tr!("settings.switch_cache_directory"),
                crate::tr!(
                    "settings.choose_an_empty_folder_after_restart_old_file_caches_will_be_c"
                ),
            ),
            Some(Pending::DefaultCache) => (
                crate::tr!("settings.reset_to_default_cache_directory"),
                crate::tr!(
                    "settings.after_restart_current_file_caches_will_be_cleared_and_the_defa"
                ),
            ),
            _ => (
                crate::tr!("settings.reset_settings_and_restart"),
                crate::tr!(
                    "settings.desktop_audio_and_online_settings_will_return_to_defaults_play"
                ),
            ),
        };
        let prompt = crate::confirmation::Confirmation::new(
            "preference-confirm",
            self.pending.is_some(),
            title,
            message,
            self.focus.clone(),
            move |confirmed, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    if let Some(pending) = this.pending.take() {
                        this.restore_focus
                            .restore_if_owned_by(&this.focus, window, cx);
                        if confirmed {
                            this.apply(pending, window, cx);
                        }
                        cx.notify();
                    }
                });
            },
        )
        .layer(1, true);
        if matches!(self.pending, Some(Pending::Clear | Pending::ConfirmClear)) {
            prompt
        } else {
            prompt.warning()
        }
    }
}
impl SettingsView {
    pub(super) fn general(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let data = self.data_settings.clone();
        let busy = data.read(cx).task.is_some();
        let export = data.clone();
        let import = data.clone();
        let clear = data.clone();
        vec![
            self.section(
                "settings.language",
                [self.row(
                    settings::INTERFACE_LANGUAGE,
                    |_window, cx| {
                        crate::select_field::SelectField::new(
                            "language",
                            crate::i18n::text(settings::INTERFACE_LANGUAGE.key),
                            &crate::i18n::Locale::NAMES,
                            cx.global::<Preferences>().locale.index(),
                        )
                        .scaled(self.scale)
                        .on_change(|index, _, cx| {
                            preferences::change(cx, |p| p.locale = crate::i18n::Locale::ALL[index]);
                        })
                    },
                    cx,
                    window,
                )],
                cx,
            ),
            self.section(
                "settings.system_883",
                [
                    self.row(
                        settings::REMEMBER_WINDOW_STATE,
                        |window, cx| {
                            crate::controls::toggle_scaled(
                                "remember-window-state",
                                crate::i18n::text(settings::REMEMBER_WINDOW_STATE.key),
                                cx.global::<Preferences>().remember_window_state,
                                self.scale,
                                window,
                                cx,
                            )
                            .on_change(|value, _, window, cx| {
                                preferences::change(cx, |p| p.remember_window_state = value);
                                if value {
                                    crate::window_state::WindowState::capture(window, cx);
                                }
                            })
                        },
                        cx,
                        window,
                    ),
                    #[cfg(windows)]
                    self.toggle(
                        "taskbar-progress",
                        settings::TASKBAR_PROGRESS,
                        |p| p.taskbar_progress,
                        |p, enabled| p.taskbar_progress = enabled,
                        window,
                        cx,
                    ),
                    #[cfg(windows)]
                    self.toggle(
                        "taskbar-cover-preview",
                        settings::TASKBAR_COVER_PREVIEW,
                        |p| p.taskbar_cover_preview,
                        |p, enabled| p.taskbar_cover_preview = enabled,
                        window,
                        cx,
                    ),
                    #[cfg(windows)]
                    self.row(
                        settings::ORPHEUS_PROTOCOL,
                        |window, cx| {
                            crate::controls::toggle_scaled(
                                "orpheus-protocol",
                                crate::i18n::text(settings::ORPHEUS_PROTOCOL.key),
                                cx.global::<Preferences>().orpheus_protocol_enabled,
                                self.scale,
                                window,
                                cx,
                            )
                            .on_change(|enabled, _, _, cx| {
                                match crate::platform::set_orpheus_protocol_enabled(enabled) {
                                    Ok(()) => preferences::change(cx, |p| {
                                        p.orpheus_protocol_enabled = enabled
                                    }),
                                    Err(error) => {
                                        crate::feedback::show(crate::i18n::error(&error), true, cx)
                                    }
                                }
                            })
                        },
                        cx,
                        window,
                    ),
                    self.row(
                        settings::CLOSE_BUTTON_ACTION,
                        |_window, cx| {
                            crate::select_field::SelectField::new(
                                "close-action",
                                crate::i18n::text(settings::CLOSE_BUTTON_ACTION.key),
                                &preferences::CloseAction::labels(),
                                cx.global::<Preferences>().close_action.index(),
                            )
                            .scaled(self.scale)
                            .on_change(|index, _, cx| {
                                preferences::change(cx, |p| {
                                    p.close_action = preferences::CloseAction::ALL[index]
                                });
                            })
                        },
                        cx,
                        window,
                    ),
                    self.row(
                        settings::REMEMBER_CLOSE_CHOICE,
                        |window, cx| {
                            crate::controls::toggle_scaled(
                                "remember-close-choice",
                                crate::i18n::text(settings::REMEMBER_CLOSE_CHOICE.key),
                                cx.global::<Preferences>().remember_close_choice,
                                self.scale,
                                window,
                                cx,
                            )
                            .on_change(|value, _, _, cx| {
                                preferences::change(cx, |p| p.remember_close_choice = value);
                            })
                        },
                        cx,
                        window,
                    ),
                ],
                cx,
            ),
            self.section(
                "settings.group_perf",
                [self.toggle(
                    "show-performance-monitor",
                    settings::PERFORMANCE_MONITOR,
                    |p| p.show_performance_monitor,
                    |p, value| p.show_performance_monitor = value,
                    window,
                    cx,
                )],
                cx,
            ),
            self.section(
                "settings.backup_reset",
                [
                    self.row(
                        settings::BACKUP_SETTINGS,
                        |_window, _cx| {
                            ActionButton::labeled(
                                "export-preferences",
                                crate::tr!("settings.backup"),
                                32.,
                            )
                            .scaled(self.scale)
                            .disabled(busy)
                            .on_click(move |_, _, cx| export.update(cx, |data, cx| data.export(cx)))
                        },
                        cx,
                        window,
                    ),
                    self.row(
                        settings::RESTORE_SETTINGS,
                        |_window, _cx| {
                            ActionButton::labeled(
                                "import-preferences",
                                crate::tr!("settings.restore"),
                                32.,
                            )
                            .scaled(self.scale)
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                import.update(cx, |data, cx| data.import(window, cx))
                            })
                        },
                        cx,
                        window,
                    ),
                    self.row(
                        settings::RESET_SETTINGS,
                        |_window, _cx| {
                            ActionButton::labeled(
                                "reset-preferences",
                                crate::tr!("assets.reset"),
                                32.,
                            )
                            .scaled(self.scale)
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                data.update(cx, |data, cx| data.confirm(Pending::Reset, window, cx))
                            })
                        },
                        cx,
                        window,
                    ),
                    self.row(
                        settings::CLEAR_ALL_DATA,
                        |_window, _cx| {
                            ActionButton::labeled("clear-all-data", crate::tr!("player.clear"), 32.)
                                .tonal(tokens::ERROR)
                                .scaled(self.scale)
                                .disabled(busy)
                                .on_click(move |_, window, cx| {
                                    clear.update(cx, |data, cx| {
                                        data.confirm(Pending::Clear, window, cx)
                                    })
                                })
                        },
                        cx,
                        window,
                    ),
                ],
                cx,
            ),
        ]
    }
}

describe_settings! {
    PERFORMANCE_MONITOR = Setting::text(Category::General, "settings.option_show_performance_monitor", "settings.performance_monitor_help");
    INTERFACE_LANGUAGE = Setting::text(
        Category::General,
        "settings.interface_language",
        "settings.application_display_language",
    );
    REMEMBER_WINDOW_STATE = Setting::text(
        Category::General,
        "settings.remember_window_state",
        "settings.restore_window_size_position_and_maximized_state_on_next_launc",
    );
    TASKBAR_PROGRESS = Setting::text(
        Category::General,
        "settings.taskbar_progress",
        "settings.show_playback_progress_on_the_taskbar_icon",
    ).when(windows_only);
    TASKBAR_COVER_PREVIEW = Setting::text(
        Category::General,
        "settings.taskbar_cover_preview",
        "settings.show_current_artwork_in_the_taskbar_hover_preview",
    ).when(windows_only);
    ORPHEUS_PROTOCOL = Setting::text(
        Category::General,
        "settings.option_orpheus_protocol",
        "settings.orpheus_protocol_help",
    ).when(windows_only);
    CLOSE_BUTTON_ACTION = Setting::text(
        Category::General,
        "settings.close_button_action",
        "settings.what_to_do_when_the_title_bar_close_button_is_clicked",
    );
    REMEMBER_CLOSE_CHOICE = Setting::text(
        Category::General,
        "settings.remember_close_choice",
        "settings.when_off_asks_every_time_the_close_button_is_clicked",
    );
    BACKUP_SETTINGS = Setting::text(
        Category::General,
        "settings.backup_settings",
        "settings.export_desktop_audio_online_settings_and_search_history_to_a_b",
    );
    RESTORE_SETTINGS = Setting::text(
        Category::General,
        "settings.restore_settings",
        "settings.import_settings_from_a_backup_file_current_settings_will_be_ov",
    );
    RESET_SETTINGS = Setting::text(
        Category::General,
        "settings.reset_settings",
        "settings.restore_all_settings_to_defaults_playlists_and_local_library_a",
    );
    CLEAR_ALL_DATA = Setting::text(
        Category::General,
        "settings.clear_all_data_903",
        "settings.wipe_all_playlists_sign_in_state_and_caches_then_reset_setting",
    );
}

fn windows_only(_: &SettingsView, _: &App) -> bool {
    cfg!(windows)
}
