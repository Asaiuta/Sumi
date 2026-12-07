//! Login credentials never cross the application result boundary.
use super::{
    AccountService, AccountSnapshot, NcmProfileSnapshot, identity_changed, read_profile_snapshot,
    snapshot,
};
use crate::app_database::NcmAccountUpsert;
use crate::application::{
    AppError,
    jobs::{Cancellation, Ticket},
};
use serde_json::Value;
use std::{
    future::Future,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use sumi_ncm_api::{NcmApiClient, NcmQuery, has_login_cookie, merge_login_cookie};

#[derive(Clone)]
pub struct QrLoginChallenge {
    key: String,
    revision: u64,
}

impl QrLoginChallenge {
    pub fn login_url(&self) -> String {
        format!(
            "https://music.163.com/login?codekey={}",
            percent_encoding::utf8_percent_encode(&self.key, percent_encoding::NON_ALPHANUMERIC)
        )
    }
}

pub enum LoginResult {
    Challenge(QrLoginChallenge),
    Waiting,
    Scanned,
    Expired,
    SignedIn(AccountSnapshot),
}

enum LoginAction {
    Create,
    Poll(QrLoginChallenge),
    Cookie(String),
}

enum LoginUpdate {
    Key(String),
    Waiting,
    Scanned,
    Expired,
    Verified {
        cookie: String,
        profile: NcmProfileSnapshot,
    },
}

impl AccountService {
    pub fn begin_qr_login(&self, cancel: Cancellation) -> Result<Ticket<LoginResult>, AppError> {
        self.login_with(LoginAction::Create, cancel, request_login)
    }

    pub fn poll_qr_login(
        &self,
        challenge: QrLoginChallenge,
        cancel: Cancellation,
    ) -> Result<Ticket<LoginResult>, AppError> {
        self.login_with(LoginAction::Poll(challenge), cancel, request_login)
    }

    pub fn login_with_cookie(
        &self,
        cookie: String,
        cancel: Cancellation,
    ) -> Result<Ticket<LoginResult>, AppError> {
        validate_cookie(&cookie)?;
        self.login_with(LoginAction::Cookie(cookie), cancel, request_login)
    }

    fn login_with<F, Fut>(
        &self,
        action: LoginAction,
        cancel: Cancellation,
        request: F,
    ) -> Result<Ticket<LoginResult>, AppError>
    where
        F: FnOnce(Arc<NcmApiClient>, LoginAction) -> Fut + Send + 'static,
        Fut: Future<Output = Result<LoginUpdate, AppError>> + Send + 'static,
    {
        cancel.check()?;
        let state = self.0.state()?;
        let owned = state.clone();
        let deadline = Instant::now() + Duration::from_secs(12);
        let preparing_cancel = cancel.clone();
        let expected_revision = match &action {
            LoginAction::Poll(challenge) => Some(challenge.revision),
            _ => None,
        };
        let prepare = state.clone();
        state.online.jobs.spawn_prepared(&state.control, move || {
            preparing_cancel.check()?;
            prepare.closing.check()?;
            if Instant::now() >= deadline {
                return Err(AppError::Timeout("Login timed out".into()));
            }
            let revision = prepare.online.account_revision.load(Ordering::Acquire);
            if expected_revision.is_some_and(|expected| expected != revision) {
                return Err(AppError::Conflict(
                    "Account changed since QR creation".into(),
                ));
            }
            Ok(revision)
        }, move |receive| async move {
            let run = async {
                let revision = receive?.result().await?;
                let update = request(owned.online.ncm_client.clone(), action).await?;
                let commit = owned.clone();
                let cancel_commit = cancel.clone();
                owned.control.submit_wait(move || {
                    commit.closing.check()?;
                    cancel_commit.check()?;
                    if Instant::now() >= deadline { return Err(AppError::Timeout("Login timed out".into())); }
                    if commit.online.account_revision.load(Ordering::Acquire) != revision {
                        return Err(AppError::Conflict("Account changed during login".into()));
                    }
                    match update {
                        LoginUpdate::Key(key) => Ok(LoginResult::Challenge(QrLoginChallenge { key, revision })),
                        LoginUpdate::Waiting => Ok(LoginResult::Waiting),
                        LoginUpdate::Scanned => Ok(LoginResult::Scanned),
                        LoginUpdate::Expired => Ok(LoginResult::Expired),
                        LoginUpdate::Verified { cookie, profile } => {
                            let user_id = profile.user_id;
                            super::guard_pending_foreign_online_entry(&commit, Some(user_id))?;
                            commit.app_db.upsert_ncm_account(&NcmAccountUpsert {
                                user_id, cookie, nickname: profile.nickname, avatar_url: profile.avatar_url,
                                vip_type: profile.vip_type, level: profile.level, signin_at_ms: None,
                            }).map_err(AppError::from)?;
                            identity_changed(&commit)?;
                            Ok(LoginResult::SignedIn(snapshot(&commit)?))
                        }
                    }
                }).await?.result().await
            };
            tokio::select! {
                biased;
                _ = owned.closing.cancelled() => Err(AppError::Cancelled),
                _ = cancel.cancelled() => Err(AppError::Cancelled),
                response = tokio::time::timeout_at(deadline.into(), run) => response.map_err(|_| AppError::Timeout("Login timed out".into()))?,
            }
        })
    }
}

async fn request_login(
    client: Arc<NcmApiClient>,
    action: LoginAction,
) -> Result<LoginUpdate, AppError> {
    match action {
        LoginAction::Create => {
            let response = client.login_qr_key().await?;
            let key = response
                .body
                .get("unikey")
                .and_then(|v| v.as_str())
                .or_else(|| response.body["data"]["unikey"].as_str())
                .filter(|key| !key.is_empty() && key.len() <= 512)
                .ok_or_else(|| AppError::Upstream("Missing QR login key".into()))?;
            Ok(LoginUpdate::Key(key.into()))
        }
        LoginAction::Poll(challenge) => {
            let response = client.login_qr_check(&challenge.key).await?;
            match read_code(&response.body["code"]) {
                Some(800) => Ok(LoginUpdate::Expired),
                Some(801) => Ok(LoginUpdate::Waiting),
                Some(802) => Ok(LoginUpdate::Scanned),
                Some(803) => {
                    let cookie = merge_login_cookie("", &response.cookie)
                        .or_else(|| {
                            response.body["cookie"]
                                .as_str()
                                .filter(|cookie| has_login_cookie(cookie))
                                .map(str::to_owned)
                        })
                        .ok_or_else(|| {
                            AppError::Upstream(
                                "QR confirmation returned no login credential".into(),
                            )
                        })?;
                    verify_cookie(&client, cookie).await
                }
                _ => Err(AppError::Upstream("Unexpected QR login state".into())),
            }
        }
        LoginAction::Cookie(cookie) => verify_cookie(&client, cookie).await,
    }
}

fn validate_cookie(cookie: &str) -> Result<(), AppError> {
    if cookie.len() > 32768 || !has_login_cookie(cookie) {
        Err(AppError::InvalidInput("Invalid login cookie".into()))
    } else {
        Ok(())
    }
}

async fn verify_cookie(client: &NcmApiClient, cookie: String) -> Result<LoginUpdate, AppError> {
    validate_cookie(&cookie)?;
    let profile = session_profile(client, &NcmQuery::new().cookie(cookie.trim()))
        .await?
        .ok_or_else(|| AppError::Unauthorized("Login credentials expired".into()))?;
    Ok(LoginUpdate::Verified { cookie, profile })
}

pub(super) fn read_code(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

pub(super) async fn session_profile(
    client: &NcmApiClient,
    query: &NcmQuery,
) -> Result<Option<NcmProfileSnapshot>, AppError> {
    let mut profile = match client.login_status(query).await {
        Ok(response) => authenticated_profile(&response.body)?,
        Err(error) if error.is_session_expired() => None,
        Err(error) => return Err(error.into()),
    };
    if let Some(profile) = &mut profile {
        // Bound the optional level lookup independently of session verification.
        if let Ok(Ok(response)) =
            tokio::time::timeout(Duration::from_secs(2), client.user_level(query)).await
        {
            profile.level = read_user_level(&response.body).or(profile.level);
        }
    }
    Ok(profile)
}

fn read_user_level(body: &Value) -> Option<i64> {
    (read_code(&body["code"]) == Some(200))
        .then(|| read_code(&body["data"]["level"]).filter(|level| *level >= 0))
        .flatten()
}

/// Only an explicit login-required or guest response yields an expired session.
fn authenticated_profile(body: &Value) -> Result<Option<NcmProfileSnapshot>, AppError> {
    let data = body
        .get("data")
        .filter(|data| data.is_object())
        .unwrap_or(body);
    let code = read_code(&body["code"]).or_else(|| read_code(&data["code"]));
    if code == Some(301) {
        return Ok(None);
    }
    if code != Some(200) {
        return Err(AppError::Upstream(
            "Unrecognized NetEase login status".into(),
        ));
    }
    let account = &data["account"];
    if account["anonimous"].as_bool() == Some(true) {
        return Ok(None);
    }
    let profile_id = data["profile"]["userId"].as_i64();
    let account_id = account["id"].as_i64();
    read_profile_snapshot(body)
        .filter(|profile| {
            account.is_object()
                && profile_id == Some(profile.user_id)
                && profile.user_id > 0
                && account_id.is_none_or(|id| id == profile.user_id)
        })
        .map(Some)
        .ok_or_else(|| {
            AppError::Upstream("Incomplete or inconsistent NetEase login profile".into())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{AppOptions, AppRuntime};

    #[test]
    fn user_level_is_displayed_only_on_a_valid_provider_response() {
        assert_eq!(
            read_user_level(&serde_json::json!({"code":200,"data":{"level":0}})),
            Some(0)
        );
        assert_eq!(
            read_user_level(&serde_json::json!({"code":200,"data":{"level":8}})),
            Some(8)
        );
        assert_eq!(
            read_user_level(&serde_json::json!({"code":200,"data":{}})),
            None
        );
        assert_eq!(
            read_user_level(&serde_json::json!({"code":301,"data":{"level":8}})),
            None
        );
    }

    #[test]
    fn login_status_requires_an_authenticated_profile() {
        let account = serde_json::json!({"id": 42});
        let profile = serde_json::json!({"userId": 42, "nickname": "Test account"});
        let signed_in = serde_json::json!({
            "data": {"code": "200", "account": account, "profile": profile}
        });
        assert_eq!(
            authenticated_profile(&signed_in).unwrap().unwrap().user_id,
            42
        );
        let guest = serde_json::json!({
            "code": 200, "account": {"id": 42, "anonimous": true}, "profile": profile
        });
        assert!(authenticated_profile(&guest).unwrap().is_none());
        assert!(
            authenticated_profile(&serde_json::json!({"code": 301}))
                .unwrap()
                .is_none()
        );

        let without_nickname = serde_json::json!({
            "code": 200, "account": account, "profile": {"userId": 42}
        });
        let profile = authenticated_profile(&without_nickname).unwrap().unwrap();
        assert_eq!(profile.user_id, 42);
        assert!(profile.nickname.is_none());

        for incomplete in [
            serde_json::json!({"code": 200, "account": account, "profile": null}),
            serde_json::json!({"code": 200, "account": account, "profile": {"nickname": "Missing ID"}}),
            serde_json::json!({"code": 200, "account": account, "profile": {"userId": 43}}),
            serde_json::json!({"code": 200}),
        ] {
            assert!(matches!(
                authenticated_profile(&incomplete),
                Err(AppError::Upstream(_))
            ));
        }
        assert!(validate_cookie("MUSIC_A=guest").is_err());
        assert!(validate_cookie("MUSIC_U=token==").is_ok());
    }

    #[test]
    fn cancelled_login_drops_verification_and_does_not_save_credentials() {
        struct DropSignal(std::sync::mpsc::Sender<()>);
        impl Drop for DropSignal {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let directory =
            std::env::temp_dir().join(format!("sumi-login-cancel-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let cancel = Cancellation::default();
        let (entered, started) = std::sync::mpsc::channel();
        let (dropped, observed) = std::sync::mpsc::channel();
        let ticket = services
            .accounts()
            .login_with(
                LoginAction::Cookie("fixture".into()),
                cancel.clone(),
                move |_, _| async move {
                    let _drop = DropSignal(dropped);
                    entered.send(()).unwrap();
                    std::future::pending::<Result<LoginUpdate, AppError>>().await
                },
            )
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        cancel.cancel();
        assert!(matches!(ticket.blocking_result(), Err(AppError::Cancelled)));
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            services
                .accounts()
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .accounts
                .is_empty()
        );
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn verified_login_is_persistent_and_old_challenges_do_not_cross_accounts() {
        let directory =
            std::env::temp_dir().join(format!("sumi-login-save-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let challenge = match services
            .accounts()
            .login_with(LoginAction::Create, Cancellation::default(), |_, _| async {
                Ok(LoginUpdate::Key("fixture key".into()))
            })
            .unwrap()
            .blocking_result()
            .unwrap()
        {
            LoginResult::Challenge(challenge) => challenge,
            _ => panic!("expected challenge"),
        };
        assert!(challenge.login_url().ends_with("fixture%20key"));
        let result = services
            .accounts()
            .login_with(
                LoginAction::Cookie("fixture".into()),
                Cancellation::default(),
                |_, _| async {
                    Ok(LoginUpdate::Verified {
                        cookie: "fixture".into(),
                        profile: NcmProfileSnapshot {
                            user_id: 42,
                            nickname: Some("local account".into()),
                            ..Default::default()
                        },
                    })
                },
            )
            .unwrap()
            .blocking_result()
            .unwrap();
        let LoginResult::SignedIn(snapshot) = result else {
            panic!("expected login")
        };
        assert_eq!(snapshot.active_user_id, Some(42));
        assert!(snapshot.accounts[0].has_cookie);
        let stale = services
            .accounts()
            .login_with(
                LoginAction::Poll(challenge),
                Cancellation::default(),
                |_, _| async {
                    panic!("stale challenge must be rejected before upstream admission")
                },
            )
            .unwrap()
            .blocking_result();
        assert!(matches!(stale, Err(AppError::Conflict(_))));
        owner.shutdown().unwrap();
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let snapshot = services
            .accounts()
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_eq!(snapshot.active_user_id, Some(42));
        assert_eq!(
            snapshot.accounts[0].nickname.as_deref(),
            Some("local account")
        );
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}
