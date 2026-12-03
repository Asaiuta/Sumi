//! One bounded UI action owner shared by home, sidebar, transport and FM dialog.
use crate::{account::AccountView, service_adapter::Client};
use gpui_kit::*;
use std::sync::Arc;
use sumi_application::application::ncm::radio::FmOptions;

pub enum Action {
    Heartbeat { toggle: bool },
    Fm(Option<FmOptions>),
    Trash,
}
pub struct Applied {
    pub token: u64,
    pub success: bool,
}
pub struct Actions {
    client: Arc<Client>,
    account: Entity<AccountView>,
    pending: Option<Task<()>>,
    serial: u64,
    _updates: Task<()>,
}
impl EventEmitter<Applied> for Actions {}
struct Owner(Entity<Actions>);
impl Global for Owner {}

pub fn init(client: Arc<Client>, account: Entity<AccountView>, cx: &mut App) {
    let entity = cx.new(|cx: &mut Context<Actions>| {
        let updates = client.updates.subscribe(crate::updates::OUTPUT);
        let task = cx.spawn(async move |this, cx| {
            let mut previous = None;
            while updates.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        let active = this.client.state.snapshot().playback.heartbeat;
                        if previous != Some(active) {
                            previous = Some(active);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Actions {
            client,
            account,
            pending: None,
            serial: 0,
            _updates: task,
        }
    });
    cx.set_global(Owner(entity));
}
pub fn owner(cx: &App) -> Entity<Actions> {
    cx.global::<Owner>().0.clone()
}
pub fn heartbeat_active(cx: &App) -> bool {
    cx.try_global::<Owner>()
        .is_some_and(|owner| owner.0.read(cx).client.state.snapshot().playback.heartbeat)
}
pub fn run(action: Action, cx: &mut App) -> Option<u64> {
    let owner = owner(cx);
    owner.update(cx, |this, cx| this.run(action, cx))
}
impl Actions {
    fn run(&mut self, action: Action, cx: &mut Context<Self>) -> Option<u64> {
        if self.pending.is_some() {
            return None;
        }
        let identity = (
            self.account.read(cx).active_user_id(),
            self.account.read(cx).revision(),
        );
        let Some(user) = identity.0 else {
            crate::feedback::show(
                if matches!(action, Action::Heartbeat { .. }) {
                    crate::tm!("recommendations.sign_in_to_use_heart_mode")
                } else {
                    crate::tm!("recommendations.sign_in_to_use_personal_fm")
                },
                true,
                cx,
            );
            return None;
        };
        let snapshot = self.client.state.snapshot();
        let heartbeat = snapshot.playback.heartbeat;
        if matches!(action, Action::Fm(None)) && snapshot.playback.fm.is_some() {
            crate::feedback::show(
                crate::tm!("recommendations.already_in_personal_fm"),
                false,
                cx,
            );
            return None;
        }
        if heartbeat && matches!(action, Action::Heartbeat { toggle: false }) {
            crate::feedback::show(
                crate::tm!("recommendations.already_in_heart_mode"),
                false,
                cx,
            );
            return None;
        }
        let message = match &action {
            Action::Heartbeat { .. } if heartbeat => {
                crate::tr!("recommendations.exited_heartbeat_mode")
            }
            Action::Heartbeat { .. } => crate::tr!("recommendations.heart_mode_started"),
            Action::Fm(_) => crate::tr!("recommendations.personal_fm_started"),
            Action::Trash => crate::tr!("recommendations.recommendation_reduced"),
        };
        if !heartbeat && matches!(action, Action::Heartbeat { .. }) {
            crate::feedback::show(crate::tm!("recommendations.starting_heart_mode"), false, cx);
        } else if matches!(action, Action::Fm(_)) {
            crate::feedback::show(
                crate::tm!("recommendations.starting_personal_fm"),
                false,
                cx,
            );
        }
        self.client.begin_online_preparation();
        let fm_options = match &action {
            Action::Fm(options) => Some(options.clone().unwrap_or_else(|| {
                cx.global::<crate::preferences::Preferences>()
                    .fm_options
                    .clone()
            })),
            _ => None,
        };
        let applied_options = fm_options.clone();
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            match action {
                Action::Heartbeat { .. } if heartbeat => {
                    app.queue().exit_heartbeat()?.result().await
                }
                Action::Heartbeat { .. } => {
                    app.queue()
                        .start_heartbeat(user, identity.1)?
                        .result()
                        .await
                }
                Action::Fm(_) => {
                    app.playback()
                        .start_fm(user, identity.1, fm_options.unwrap_or_default())?
                        .result()
                        .await
                }
                Action::Trash => app.playback().next_fm(true)?.result().await.map(|_| ()),
            }
        });
        self.serial += 1;
        let token = self.serial;
        self.pending = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                let account = this.account.read(cx);
                let current = (account.active_user_id(), account.revision());
                let success = result.is_ok() && current == identity;
                if success && let Some(options) = applied_options {
                    crate::preferences::change(cx, |preferences| preferences.fm_options = options);
                }
                if current == identity {
                    match result {
                        Ok(()) => crate::feedback::show(message, false, cx),
                        Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                    }
                }
                cx.emit(Applied { token, success });
                cx.notify();
            });
        }));
        Some(token)
    }
}
