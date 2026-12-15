use super::*;
use crate::controls::ActionButton;
use sumi_application::application::{
    AppError, AppServices, LastFmSettings,
    lastfm_integration::{LastFmStatus, LastFmStatusError},
};

pub(super) struct LastFm {
    services: AppServices,
    settings: Option<LastFmSettings>,
    loading: bool,
    saving: bool,
    settings_request: Option<Task<()>>,
    save_request: Option<Task<()>>,
    authorization: Option<Task<()>>,
    authorization_generation: Option<u64>,
    authorization_cancelled: bool,
    status: LastFmStatus,
    confirm_disconnect: bool,
    confirm_focus: FocusHandle,
}

#[derive(Clone, Copy)]
enum SettingField {
    Enabled,
    Scrobble,
    NowPlaying,
    LoveSync,
}

#[derive(Clone, Copy)]
enum AccountAction {
    Connect,
    Cancel(u64),
    Disconnect,
}

#[derive(Clone, Copy)]
struct ToggleSpec {
    setting: Setting,
    id: &'static str,
    value: bool,
    field: SettingField,
}

impl LastFm {
    pub(super) fn new(services: AppServices, cx: &mut Context<Self>) -> Self {
        Self {
            services,
            settings: None,
            loading: false,
            saving: false,
            settings_request: None,
            save_request: None,
            authorization: None,
            authorization_generation: None,
            authorization_cancelled: false,
            status: LastFmStatus::Disconnected,
            confirm_disconnect: false,
            confirm_focus: cx.focus_handle(),
        }
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_status(cx);
        if self.loading || self.saving {
            return;
        }
        let ticket = match self.services.lastfm().settings() {
            Ok(ticket) => ticket,
            Err(error) => {
                crate::feedback::show(crate::i18n::error(&error), true, cx);
                return;
            }
        };
        let work = cx
            .background_executor()
            .spawn(async move { ticket.result().await });
        self.loading = true;
        self.settings_request = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.settings_request = None;
                match result {
                    Ok(settings) => this.settings = Some(settings),
                    Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn refresh_status(&mut self, cx: &mut Context<Self>) {
        match self.services.lastfm().status() {
            Ok(status) => self.status = status,
            Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
        }
    }

    fn change_settings(&mut self, field: SettingField, enabled: bool, cx: &mut Context<Self>) {
        if self.loading || self.saving {
            return;
        }
        let Some(previous) = self.settings.clone() else {
            return;
        };
        let mut next = previous.clone();
        match field {
            SettingField::Enabled => next.enabled = enabled,
            SettingField::Scrobble => next.scrobble_enabled = enabled,
            SettingField::NowPlaying => next.now_playing_enabled = enabled,
            SettingField::LoveSync => next.love_sync_enabled = enabled,
        }
        let ticket = match self.services.lastfm().save_settings(next.clone()) {
            Ok(ticket) => ticket,
            Err(error) => {
                crate::feedback::show(crate::i18n::error(&error), true, cx);
                return;
            }
        };
        let work = cx
            .background_executor()
            .spawn(async move { ticket.result().await });
        self.settings = Some(next);
        self.saving = true;
        self.save_request = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                this.save_request = None;
                match result {
                    Ok(settings) => this.settings = Some(settings),
                    Err(error) => {
                        this.settings = Some(previous);
                        crate::feedback::show(crate::i18n::error(&error), true, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn start_authorization(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.authorization.is_some() {
            return;
        }
        let ticket = match self.services.lastfm().request_authorization() {
            Ok(ticket) => ticket,
            Err(error) => {
                crate::feedback::show(crate::i18n::error(&error), true, cx);
                self.refresh_status(cx);
                return;
            }
        };
        let request_work = cx
            .background_executor()
            .spawn(async move { ticket.result().await });
        let services = self.services.clone();
        let executor = cx.background_executor().clone();
        let window_handle = window.window_handle();
        self.authorization_generation = None;
        self.authorization_cancelled = false;
        self.authorization = Some(cx.spawn(async move |this, cx| match request_work.await {
            Ok(request) => {
                let generation = request.generation;
                let url = request.url.to_string();
                let _ = this.update(cx, |this, cx| {
                    this.authorization_generation = Some(generation);
                    this.status = LastFmStatus::Authorizing { generation };
                    cx.notify();
                });
                if window_handle
                    .update(cx, |_, _, cx| cx.open_url(url.as_str()))
                    .is_err()
                {
                    let _ = services.lastfm().cancel_authorization(generation);
                    let _ = this.update(cx, |this, cx| {
                        this.authorization = None;
                        this.authorization_generation = None;
                        this.authorization_cancelled = false;
                        this.refresh_status(cx);
                        cx.notify();
                    });
                    return;
                }
                let result = match services.lastfm().complete_authorization(generation) {
                    Ok(ticket) => executor.spawn(async move { ticket.result().await }).await,
                    Err(error) => Err(error),
                };
                let _ = this.update(cx, |this, cx| {
                    this.authorization = None;
                    this.authorization_generation = None;
                    this.authorization_cancelled = false;
                    match result {
                        Ok(status) => this.status = status,
                        Err(error) => {
                            this.refresh_status(cx);
                            if !matches!(&error, AppError::Cancelled) {
                                crate::feedback::show(crate::i18n::error(&error), true, cx);
                            }
                        }
                    }
                    cx.notify();
                });
            }
            Err(error) => {
                let _ = this.update(cx, |this, cx| {
                    this.authorization = None;
                    this.authorization_generation = None;
                    this.authorization_cancelled = false;
                    this.refresh_status(cx);
                    if !matches!(&error, AppError::Cancelled) {
                        crate::feedback::show(crate::i18n::error(&error), true, cx);
                    }
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }

    fn cancel_authorization(&mut self, generation: u64, cx: &mut Context<Self>) {
        match self.services.lastfm().cancel_authorization(generation) {
            Ok(()) => {
                self.authorization_generation = None;
                self.authorization_cancelled = true;
                self.refresh_status(cx);
            }
            Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
        }
        cx.notify();
    }

    fn disconnect(&mut self, cx: &mut Context<Self>) {
        match self.services.lastfm().disconnect() {
            Ok(()) => self.refresh_status(cx),
            Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
        }
        cx.notify();
    }

    pub(super) fn is_confirming(&self) -> bool {
        self.confirm_disconnect
    }

    fn status_message(&self) -> SharedString {
        if self.authorization.is_some()
            && self.authorization_generation.is_none()
            && !self.authorization_cancelled
        {
            return crate::tr!("settings.lastfm_authorization_preparing").into();
        }
        match &self.status {
            LastFmStatus::Disconnected => crate::tr!("settings.lastfm_not_connected").into(),
            LastFmStatus::Authorizing { .. } => {
                crate::tr!("settings.lastfm_authorization_waiting").into()
            }
            LastFmStatus::Connected { username } => {
                crate::tf!("settings.lastfm_connected_as", username = username).into()
            }
            LastFmStatus::Error(error) => match error {
                LastFmStatusError::MissingCredentials => {
                    crate::tr!("settings.lastfm_missing_credentials").into()
                }
                LastFmStatusError::AuthorizationFailed => {
                    crate::tr!("settings.lastfm_authorization_failed").into()
                }
                LastFmStatusError::TimedOut => {
                    crate::tr!("settings.lastfm_authorization_timed_out").into()
                }
                LastFmStatusError::StorageFailed => {
                    crate::tr!("settings.lastfm_session_storage_failed").into()
                }
            },
        }
    }

    fn toggle_row(
        &self,
        entity: &Entity<Self>,
        view: &SettingsView,
        toggle: ToggleSpec,
        window: &mut Window,
        cx: &mut App,
    ) -> SettingRow {
        let owner = entity.downgrade();
        let scale = view.scale;
        let disabled = self.loading || self.saving || self.settings.is_none();
        view.row(
            toggle.setting,
            |window, cx| {
                crate::controls::toggle_scaled(
                    toggle.id,
                    crate::i18n::text(toggle.setting.key),
                    toggle.value,
                    scale,
                    window,
                    cx,
                )
                .disabled(disabled)
                .on_change(move |value, _, _, cx| {
                    let _ =
                        owner.update(cx, |this, cx| this.change_settings(toggle.field, value, cx));
                })
            },
            cx,
            window,
        )
    }

    pub(super) fn section(
        &self,
        entity: &Entity<Self>,
        view: &SettingsView,
        window: &mut Window,
        cx: &mut App,
    ) -> Section {
        let current = self.settings.clone().unwrap_or_default();
        let account_action = match &self.status {
            LastFmStatus::Connected { .. } => AccountAction::Disconnect,
            LastFmStatus::Authorizing { generation } => AccountAction::Cancel(*generation),
            LastFmStatus::Disconnected | LastFmStatus::Error(_) => AccountAction::Connect,
        };
        let action_label = match account_action {
            AccountAction::Connect if self.authorization.is_some() => {
                crate::tr!("settings.lastfm_authorization_preparing")
            }
            AccountAction::Connect => crate::tr!("settings.lastfm_connect"),
            AccountAction::Cancel(_) => crate::tr!("settings.lastfm_cancel_authorization"),
            AccountAction::Disconnect => crate::tr!("settings.lastfm_disconnect"),
        };
        let action_disabled = match account_action {
            AccountAction::Connect => self.authorization.is_some(),
            AccountAction::Cancel(_) => self.authorization_cancelled,
            AccountAction::Disconnect => self.authorization.is_some(),
        };
        let status_message = self.status_message();
        let owner = entity.downgrade();
        let scale = view.scale;
        let account = view
            .row_with_detail(
                services::settings::LASTFM_ACCOUNT,
                move |description| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(view.unit(4.))
                        .child(crate::typography::label(status_message))
                        .child(crate::typography::label(description))
                },
                move |_, _| {
                    ActionButton::labeled("lastfm-account-action", action_label, 32.)
                        .scaled(scale)
                        .disabled(action_disabled)
                        .on_click(move |_, window, cx| {
                            let _ = owner.update(cx, |this, cx| match account_action {
                                AccountAction::Connect => this.start_authorization(window, cx),
                                AccountAction::Cancel(generation) => {
                                    this.cancel_authorization(generation, cx)
                                }
                                AccountAction::Disconnect => {
                                    this.confirm_disconnect = true;
                                    cx.notify();
                                }
                            });
                        })
                },
                cx,
                window,
            )
            .control_width(184.);
        let enabled = self.toggle_row(
            entity,
            view,
            ToggleSpec {
                setting: services::settings::LASTFM_ENABLED,
                id: "lastfm-enabled",
                value: current.enabled,
                field: SettingField::Enabled,
            },
            window,
            cx,
        );
        let scrobble = self.toggle_row(
            entity,
            view,
            ToggleSpec {
                setting: services::settings::LASTFM_SCROBBLE,
                id: "lastfm-scrobble",
                value: current.scrobble_enabled,
                field: SettingField::Scrobble,
            },
            window,
            cx,
        );
        let now_playing = self.toggle_row(
            entity,
            view,
            ToggleSpec {
                setting: services::settings::LASTFM_NOW_PLAYING,
                id: "lastfm-now-playing",
                value: current.now_playing_enabled,
                field: SettingField::NowPlaying,
            },
            window,
            cx,
        );
        let love_sync = self.toggle_row(
            entity,
            view,
            ToggleSpec {
                setting: services::settings::LASTFM_LOVE_SYNC,
                id: "lastfm-love-sync",
                value: current.love_sync_enabled,
                field: SettingField::LoveSync,
            },
            window,
            cx,
        );
        view.section(
            "settings.group_lastfm",
            [account, enabled, scrobble, now_playing, love_sync],
            cx,
        )
    }
}

impl Render for LastFm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "lastfm-disconnect-confirm",
            self.confirm_disconnect,
            crate::tr!("settings.lastfm_confirm_disconnect_title"),
            crate::tr!("settings.lastfm_confirm_disconnect_message"),
            self.confirm_focus.clone(),
            move |confirmed, _, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.confirm_disconnect = false;
                    if confirmed {
                        this.disconnect(cx);
                    }
                    cx.notify();
                });
            },
        )
        .warning()
        .layer(4, true)
    }
}
