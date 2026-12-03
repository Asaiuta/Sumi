//! Ordered account identity and bounded provider enrichment.
pub mod login;

use super::{changes::Domain, jobs::Ticket, state::AppState, AppError, AppServices};
use crate::app_database::{NcmAccountError, NcmAccountRecord, NcmAccountUpsert};
use serde::Serialize;
use std::{
    future::Future,
    sync::{atomic::Ordering, Arc},
    time::Duration,
};
use sumi_ncm_api::{NcmApiClient, NcmQuery};

// Credentials remain internal even for clients which never serialize the DTO.
#[derive(Clone, Debug, Serialize)]
pub struct AccountSummary {
    pub user_id: i64,
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
    pub has_cookie: bool,
    pub vip_type: Option<i64>,
    pub level: Option<i64>,
    pub signin_at_ms: Option<i64>,
    pub added_at_ms: i64,
    pub refreshed_at_ms: i64,
}

impl From<NcmAccountRecord> for AccountSummary {
    fn from(value: NcmAccountRecord) -> Self {
        Self {
            user_id: value.user_id,
            nickname: value.nickname,
            avatar_url: value.avatar_url,
            has_cookie: value.has_cookie,
            vip_type: value.vip_type,
            level: value.level,
            signin_at_ms: value.signin_at_ms,
            added_at_ms: value.added_at_ms,
            refreshed_at_ms: value.refreshed_at_ms,
        }
    }
}

impl From<NcmAccountError> for AppError {
    fn from(error: NcmAccountError) -> Self {
        match error {
            NcmAccountError::InvalidUserId => {
                Self::InvalidInput("NCM user id must be positive".into())
            }
            NcmAccountError::NotFound { user_id } => {
                Self::NotFound(format!("NCM account {user_id} not found"))
            }
            NcmAccountError::Database(error) => Self::Database(error),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct AccountSnapshot {
    pub revision: u64,
    pub accounts: Vec<AccountSummary>,
    pub active_user_id: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct NcmProfileSnapshot {
    pub user_id: i64,
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
    pub vip_type: Option<i64>,
    pub level: Option<i64>,
}

#[derive(Clone)]
pub struct AccountService(AppServices);

#[derive(Clone, Copy)]
enum RemoteAction {
    Select(i64),
    Refresh,
    Logout,
    SignIn,
}

#[derive(Default)]
struct RemoteUpdate {
    profile: Option<NcmProfileSnapshot>,
    signed_in: bool,
}

struct Prepared {
    revision: u64,
    account: Option<NcmAccountRecord>,
}

impl AccountService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn snapshot(&self) -> Result<Ticket<AccountSnapshot>, AppError> {
        self.submit(snapshot)
    }

    pub fn save(&self, input: NcmAccountUpsert) -> Result<Ticket<AccountSnapshot>, AppError> {
        if input.user_id <= 0 {
            return Err(AppError::InvalidInput(
                "NCM user id must be positive".into(),
            ));
        }
        self.submit(move |state| {
            guard_pending_foreign_online_entry(state, Some(input.user_id))?;
            state
                .app_db
                .upsert_ncm_account(&input)
                .map_err(AppError::from)?;
            identity_changed(state)?;
            snapshot(state)
        })
    }

    pub fn clear(&self) -> Result<Ticket<AccountSnapshot>, AppError> {
        self.submit(|state| {
            guard_pending_foreign_online_entry(state, None)?;
            state
                .app_db
                .clear_active_ncm_account()
                .map_err(AppError::from)?;
            identity_changed(state)?;
            snapshot(state)
        })
    }

    pub fn delete(&self, user_id: i64) -> Result<Ticket<AccountSnapshot>, AppError> {
        self.submit(move |state| {
            let active = state
                .app_db
                .active_ncm_account()
                .map_err(AppError::from)?
                .is_some_and(|account| account.user_id == user_id);
            if active {
                guard_pending_foreign_online_entry(state, None)?;
            }
            state
                .app_db
                .delete_ncm_account(user_id)
                .map_err(AppError::from)?;
            if active {
                identity_changed(state)?;
            } else {
                state.changes.publish(&[Domain::Accounts]);
            }
            snapshot(state)
        })
    }

    pub fn select(&self, user_id: i64) -> Result<Ticket<AccountSnapshot>, AppError> {
        self.start_with(RemoteAction::Select(user_id), request_update)
    }

    pub fn refresh(&self) -> Result<Ticket<AccountSnapshot>, AppError> {
        self.start_with(RemoteAction::Refresh, request_update)
    }

    pub fn logout(&self) -> Result<Ticket<AccountSnapshot>, AppError> {
        self.start_with(RemoteAction::Logout, request_update)
    }

    pub fn sign_in(&self) -> Result<Ticket<AccountSnapshot>, AppError> {
        self.start_with(RemoteAction::SignIn, request_update)
    }

    fn submit<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Arc<AppState>) -> Result<T, AppError> + Send + 'static,
    ) -> Result<Ticket<T>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || operation(&owned))
    }

    fn start_with<F, Fut>(
        &self,
        action: RemoteAction,
        request: F,
    ) -> Result<Ticket<AccountSnapshot>, AppError>
    where
        F: FnOnce(Arc<NcmApiClient>, Option<NcmAccountRecord>, RemoteAction) -> Fut
            + Send
            + 'static,
        Fut: Future<Output = Result<RemoteUpdate, AppError>> + Send + 'static,
    {
        let state = self.0.state()?;
        let owned = state.clone();
        // Reserve the supervisor before admitting a persistent selection/logout.
        let prepare = state.clone();
        state.online.jobs.spawn_prepared(&state.control, move || {
            let account = match action {
                RemoteAction::Select(user_id) => {
                    guard_pending_foreign_online_entry(&prepare, Some(user_id))?;
                    let account = prepare
                        .app_db
                        .set_active_ncm_account(user_id)
                        .map_err(AppError::from)?;
                    identity_changed(&prepare)?;
                    Some(account)
                }
                RemoteAction::Logout => {
                    guard_pending_foreign_online_entry(&prepare, None)?;
                    let account = prepare
                        .app_db
                        .active_ncm_account()
                        .map_err(AppError::from)?;
                    prepare
                        .app_db
                        .clear_active_ncm_account()
                        .map_err(AppError::from)?;
                    identity_changed(&prepare)?;
                    account
                }
                _ => prepare
                    .app_db
                    .active_ncm_account()
                    .map_err(AppError::from)?,
            };
            Ok(Prepared {
                account,
                revision: prepare.online.account_revision.load(Ordering::Acquire),
            })
        }, move |prepared| async move {
            let prepared = prepared?.result().await?;
            let account_id = prepared.account.as_ref().map(|account| account.user_id);
            let update = tokio::select! {
                biased;
                _ = owned.closing.cancelled() => return Err(AppError::Cancelled),
                update = tokio::time::timeout(Duration::from_secs(12), request(owned.online.ncm_client.clone(), prepared.account, action)) => {
                    update.map_err(|_| AppError::Timeout("Operation timed out".into()))??
                }
            };
            let commit = owned.clone();
            owned.control.submit_wait(move || {
                if commit.closing.is_cancelled() { return Err(AppError::Cancelled); }
                if commit.online.account_revision.load(Ordering::Acquire) != prepared.revision {
                    return Err(AppError::Conflict("NCM account changed while request was running".into()));
                }
                let mut changed = false;
                if let Some(profile) = update.profile {
                    if Some(profile.user_id) != account_id {
                        return Err(AppError::Conflict("NCM profile belongs to another account".into()));
                    }
                    changed |= commit.app_db.update_ncm_account_profile(
                        profile.user_id, profile.nickname.as_deref(), profile.avatar_url.as_deref(),
                        profile.vip_type, profile.level,
                    ).map_err(AppError::from)?.is_some();
                }
                if update.signed_in {
                    if let Some(user_id) = account_id {
                        changed |= commit.app_db.mark_ncm_account_signed_in(user_id).map_err(AppError::from)?.is_some();
                    }
                }
                if changed { commit.changes.publish(&[Domain::Accounts]); }
                snapshot(&commit)
            }).await?.result().await
        })
    }
}

fn snapshot(state: &Arc<AppState>) -> Result<AccountSnapshot, AppError> {
    let (accounts, active_user_id) = state.app_db.list_ncm_accounts().map_err(AppError::from)?;
    Ok(AccountSnapshot {
        revision: state.online.account_revision.load(Ordering::Acquire),
        accounts: accounts.into_iter().map(Into::into).collect(),
        active_user_id,
    })
}

fn guard_pending_foreign_online_entry(
    state: &Arc<AppState>,
    prospective_user: Option<i64>,
) -> Result<(), AppError> {
    let shared = &state.player_shared;
    super::playback::load::release_armed_manual_promote(shared);
    let prospective_user = prospective_user.and_then(|user| u64::try_from(user).ok());
    let pending_entry_id = shared.pending_queue_entry_id();
    let Some(pending_entry_id) = pending_entry_id else {
        return Ok(());
    };
    let pending = state.app_db.queue_entry_by_id("active", pending_entry_id)?;
    if pending.is_some_and(|entry| {
        entry.online_user_id().is_some() && entry.online_user_id() != prospective_user
    }) {
        crate::application::queue::cancel_pending_entry_before_queue_mutation(
            state,
            Some(pending_entry_id),
        )?;
    }
    Ok(())
}

fn identity_changed(state: &Arc<AppState>) -> Result<(), AppError> {
    state.online.account_revision.fetch_add(1, Ordering::AcqRel);
    state.online.uploads.account_changed();
    super::downloads::account_changed(state)?;
    state.playback.intent.fetch_add(1, Ordering::AcqRel);
    super::playback::radio::exit(state);
    state
        .app_db
        .set_heartbeat_user(None)
        .map_err(AppError::Database)?;
    state.playback.heartbeat_user.store(0, Ordering::Release);
    let shared = &state.player_shared;
    let path = shared.track_identity().file_path.clone();
    let online = path
        .as_deref()
        .map(|path| state.app_db.online_track_source_for_path(path))
        .transpose()
        .map_err(AppError::Database)?
        .flatten()
        .is_some();
    if online {
        super::playback::stop_after_queue_removal(state)?;
        state.player.lock().clear_stopped_track();
        super::playback::queue_order::sync_queue_snapshot_from_shared(state, shared);
    }
    let user = state
        .app_db
        .active_ncm_account()
        .map_err(AppError::from)?
        .map(|account| account.user_id as u64);
    state
        .app_db
        .reconcile_online_queue_account(user)
        .map_err(AppError::Database)?;
    super::playback::queue_order::queue_order_changed(state);
    state
        .changes
        .publish(&[Domain::Accounts, Domain::Transport]);
    Ok(())
}

async fn request_update(
    client: Arc<NcmApiClient>,
    account: Option<NcmAccountRecord>,
    action: RemoteAction,
) -> Result<RemoteUpdate, AppError> {
    let Some(account) = account else {
        return Ok(RemoteUpdate::default());
    };
    if account.cookie.trim().is_empty() {
        return Ok(RemoteUpdate::default());
    }
    let query = NcmQuery::new().cookie(account.cookie.trim());
    match action {
        RemoteAction::Logout => {
            if let Err(error) = client.logout(&query).await {
                log::warn!("NCM logout failed for user {}: {error}", account.user_id);
            }
            Ok(RemoteUpdate::default())
        }
        RemoteAction::SignIn => {
            client
                .daily_signin(&query.param("type", "0"))
                .await
                .map_err(AppError::from)?;
            Ok(RemoteUpdate {
                signed_in: true,
                ..Default::default()
            })
        }
        RemoteAction::Refresh | RemoteAction::Select(_) => {
            if matches!(action, RemoteAction::Refresh) {
                if let Err(error) = client.login_refresh(&query).await {
                    log::warn!("NCM refresh failed for user {}: {error}", account.user_id);
                }
            }
            let profile = match client.user_account(&query).await {
                Ok(response) => read_profile_snapshot(&response.body),
                Err(error) => {
                    log::warn!(
                        "NCM profile refresh failed for user {}: {error}",
                        account.user_id
                    );
                    None
                }
            };
            Ok(RemoteUpdate {
                profile,
                ..Default::default()
            })
        }
    }
}

pub(crate) fn read_profile_snapshot(payload: &serde_json::Value) -> Option<NcmProfileSnapshot> {
    let root = payload.as_object()?;
    let data = root
        .get("data")
        .and_then(serde_json::Value::as_object)
        .unwrap_or(root);
    let profile = data.get("profile").and_then(serde_json::Value::as_object);
    let account = data.get("account").and_then(serde_json::Value::as_object);
    let user_id = profile
        .and_then(|value| value.get("userId"))
        .and_then(serde_json::Value::as_i64)
        .or_else(|| {
            account
                .and_then(|value| value.get("id"))
                .and_then(serde_json::Value::as_i64)
        })?;
    Some(NcmProfileSnapshot {
        user_id,
        nickname: profile
            .and_then(|value| value.get("nickname"))
            .and_then(|value| {
                value
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
            })
            .or_else(|| {
                account
                    .and_then(|value| value.get("userName"))
                    .and_then(|value| {
                        value
                            .as_str()
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                            .map(str::to_string)
                    })
            }),
        avatar_url: profile
            .and_then(|value| value.get("avatarUrl"))
            .and_then(|value| {
                value
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
            }),
        vip_type: profile
            .and_then(|value| value.get("vipType"))
            .and_then(serde_json::Value::as_i64)
            .or_else(|| {
                account
                    .and_then(|value| value.get("vipType"))
                    .and_then(serde_json::Value::as_i64)
            }),
        level: data.get("level").and_then(serde_json::Value::as_i64),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{AppOptions, AppRuntime};

    fn input(user_id: i64, cookie: &str) -> NcmAccountUpsert {
        NcmAccountUpsert {
            user_id,
            cookie: cookie.into(),
            nickname: None,
            avatar_url: None,
            vip_type: None,
            level: None,
            signin_at_ms: None,
        }
    }

    #[test]
    fn account_change_retires_loaded_online_identity_and_preserves_local_rows() {
        let directory =
            std::env::temp_dir().join(format!("sumi-account-playback-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        services
            .accounts()
            .save(input(7, "fixture"))
            .unwrap()
            .blocking_result()
            .unwrap();
        let state = services.state().unwrap();
        let path = "https://fixture.invalid/owned.wav";
        state
            .app_db
            .record_online_track_source(path, crate::TrackId::Ncm(10), None)
            .unwrap();
        state
            .app_db
            .replace_queue_entries("active", &["local.wav".into()])
            .unwrap();
        state.player.lock().wait_for_commands();
        let shared = &state.player_shared;
        shared.test_track_identity().file_path = Some(path.into());
        shared.test_track_identity().current_path = Some(path.into());
        shared.test_track_identity().metadata.title = Some("Old account song".into());
        shared.total_frames.store(44100, Ordering::Relaxed);
        shared.streaming.windowed_session_rt.store(Some(Arc::new(
            crate::player::streaming::rt_view::StreamingRtView::new(),
        )));
        services
            .accounts()
            .save(input(8, "fixture"))
            .unwrap()
            .blocking_result()
            .unwrap();
        let snapshot = services
            .playback()
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap();
        assert!(
            snapshot.file_path.is_none() && snapshot.track_id.is_none() && snapshot.title.is_none()
        );
        assert_eq!(snapshot.duration, 0.);
        assert!(!snapshot.is_playing && !snapshot.is_paused);
        // Account metadata clears synchronously; the audio owner retires the RT view.
        state.player.lock().wait_for_commands();
        assert!(shared.streaming.windowed_session_rt.load().is_none());
        assert_eq!(
            services
                .queue()
                .entries()
                .unwrap()
                .blocking_result()
                .unwrap()
                .len(),
            1
        );
        assert!(state
            .app_db
            .get_queue_snapshot()
            .unwrap()
            .unwrap()
            .current_entry_id
            .is_none());
        drop(state);
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn stale_profile_cannot_overwrite_replaced_credentials_or_account() {
        let directory =
            std::env::temp_dir().join(format!("sumi-accounts-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let accounts = services.accounts();
        accounts
            .save(input(42, "old-local-fixture"))
            .unwrap()
            .blocking_result()
            .unwrap();
        let (entered, started) = std::sync::mpsc::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let pending = accounts
            .start_with(RemoteAction::Refresh, move |_, account, _| async move {
                assert_eq!(account.unwrap().cookie, "old-local-fixture");
                entered.send(()).unwrap();
                wait.await.unwrap();
                Ok(RemoteUpdate {
                    profile: Some(NcmProfileSnapshot {
                        user_id: 42,
                        nickname: Some("stale".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                })
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        accounts
            .save(input(42, "new-local-fixture"))
            .unwrap()
            .blocking_result()
            .unwrap();
        release.send(()).unwrap();
        assert!(matches!(
            pending.blocking_result(),
            Err(AppError::Conflict(_))
        ));
        let snapshot = accounts.snapshot().unwrap().blocking_result().unwrap();
        assert_eq!(snapshot.active_user_id, Some(42));
        assert!(snapshot.accounts[0].nickname.is_none());
        assert!(!serde_json::to_string(&snapshot)
            .unwrap()
            .contains("local-fixture"));
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn close_cancels_held_request_and_drains_accepted_identity_mutation() {
        struct OnDrop(std::sync::mpsc::Sender<()>);
        impl Drop for OnDrop {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let directory =
            std::env::temp_dir().join(format!("sumi-account-close-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let accounts = services.accounts();
        accounts
            .save(input(1, "fixture"))
            .unwrap()
            .blocking_result()
            .unwrap();
        let (entered, started) = std::sync::mpsc::channel();
        let (dropped, cancelled) = std::sync::mpsc::channel();
        let pending = accounts
            .start_with(RemoteAction::Logout, move |_, _, _| async move {
                let _drop = OnDrop(dropped);
                entered.send(()).unwrap();
                std::future::pending::<Result<RemoteUpdate, AppError>>().await
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            accounts
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .active_user_id,
            None
        );
        owner.shutdown().unwrap();
        cancelled.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            pending.blocking_result(),
            Err(AppError::Cancelled)
        ));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        assert_eq!(
            services
                .accounts()
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .active_user_id,
            None
        );
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}
