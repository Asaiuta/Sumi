//! Application service for third-party provider accounts (QQ Music & Kugou).
//!
//! Manages DPAPI-protected credentials, provider-scoped revisions, QR login,
//! manual Cookie/Token import, silent refresh, and authenticated stream
//! resolution without widening `PublicCatalogService` or NCM account revisions.

use super::{
    AppError, AppServices,
    catalog::{ResolvedCatalogStream, stream},
    changes::Domain,
    jobs::{Cancellation, Ticket},
    state::AppState,
};
use crate::{
    TrackId,
    app_database::{
        AccountProvider, ProviderAccountError, ProviderAccountRecord, ProviderAccountUpsert,
        StoredProviderAccounts,
    },
    stream_quality::{NcmQuality, QualityPreference},
    track_metadata::ProviderTrackMetadata,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const AUTH_DEADLINE: Duration = Duration::from_secs(15);
const STREAM_DEADLINE: Duration = Duration::from_secs(12);

pub use crate::app_database::ProviderAccountSummary;
pub use sumi_kugou_api::{
    KugouEdition as KugouAccountEdition, auth::KugouQrChallenge as KugouLoginChallenge,
};
use sumi_kugou_api::{
    KugouEdition,
    auth::{self as kugou_auth, KugouAccountSecret, KugouQrChallenge, KugouQrPoll},
};
pub use sumi_qq_api::auth::QqQrChallenge as QqLoginChallenge;
use sumi_qq_api::auth::{self as qq_auth, QqAccountSecret, QqQrChallenge, QqQrPoll};

#[derive(Clone, Debug)]
pub enum ProviderLoginOutcome {
    Waiting,
    Scanned,
    Expired,
    SignedIn(StoredProviderAccounts),
}

impl From<ProviderAccountError> for AppError {
    fn from(error: ProviderAccountError) -> Self {
        match error {
            ProviderAccountError::InvalidAccountId | ProviderAccountError::InvalidEdition => {
                Self::InvalidInput(error.to_string())
            }
            ProviderAccountError::NotFound { .. } => Self::NotFound(error.to_string()),
            ProviderAccountError::Database(db) => Self::Database(db),
        }
    }
}

#[derive(Clone)]
pub struct ProviderAccountService(AppServices);

impl ProviderAccountService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn snapshot(
        &self,
        provider: AccountProvider,
    ) -> Result<Ticket<StoredProviderAccounts>, AppError> {
        let state = self.0.state()?;
        state.db_jobs.clone().spawn_blocking(move |cancel| {
            cancel.check()?;
            state
                .app_db
                .list_provider_accounts(provider)
                .map_err(AppError::from)
        })
    }

    pub fn all_snapshots(&self) -> Result<Ticket<Vec<StoredProviderAccounts>>, AppError> {
        let state = self.0.state()?;
        state.db_jobs.clone().spawn_blocking(move |cancel| {
            cancel.check()?;
            let mut snapshots = Vec::with_capacity(AccountProvider::ALL.len());
            for provider in AccountProvider::ALL {
                snapshots.push(
                    state
                        .app_db
                        .list_provider_accounts(provider)
                        .map_err(AppError::from)?,
                );
            }
            Ok(snapshots)
        })
    }

    pub fn begin_kugou_qr(
        &self,
        edition: KugouEdition,
        cancel: Cancellation,
    ) -> Result<Ticket<KugouQrChallenge>, AppError> {
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let client = state.network.clients.load_full().provider_auth.clone();
        let deadline = Instant::now() + AUTH_DEADLINE;
        state.online.jobs.spawn_drain(async move {
            run_bounded(&owned.closing, &cancel, deadline, async {
                kugou_auth::begin_qr_login(&client, edition)
                    .await
                    .map_err(AppError::from)
            })
            .await
        })
    }

    pub fn poll_kugou_qr(
        &self,
        challenge: KugouQrChallenge,
        cancel: Cancellation,
    ) -> Result<Ticket<ProviderLoginOutcome>, AppError> {
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let client = state.network.clients.load_full().provider_auth.clone();
        let deadline = Instant::now() + AUTH_DEADLINE;
        state.online.jobs.spawn_drain(async move {
            let polled = run_bounded(&owned.closing, &cancel, deadline, async {
                kugou_auth::poll_qr_login(&client, &challenge)
                    .await
                    .map_err(AppError::from)
            })
            .await?;
            match polled {
                KugouQrPoll::Waiting => Ok(ProviderLoginOutcome::Waiting),
                KugouQrPoll::Scanned => Ok(ProviderLoginOutcome::Scanned),
                KugouQrPoll::Expired => Ok(ProviderLoginOutcome::Expired),
                KugouQrPoll::Confirmed {
                    userid,
                    token,
                    mut nickname,
                    mut avatar_url,
                } => {
                    let mut secret = KugouAccountSecret {
                        edition: challenge.edition,
                        userid,
                        token,
                        dfid: challenge.device.dfid,
                        mid: challenge.device.mid,
                        guid: challenge.device.guid,
                        dev: challenge.device.dev,
                        mac: challenge.device.mac,
                        t1: None,
                        vip_token: None,
                    };
                    let mut vip_type = None;
                    if let Ok(refreshed) = kugou_auth::refresh_token(&client, &mut secret).await {
                        nickname = refreshed.nickname.or(nickname);
                        avatar_url = refreshed.avatar_url.or(avatar_url);
                        vip_type = refreshed.vip_type.or(vip_type);
                    }
                    if let Ok(detail) = kugou_auth::fetch_user_detail(&client, &secret).await {
                        nickname = detail.nickname.or(nickname);
                        avatar_url = detail.avatar_url.or(avatar_url);
                        vip_type = detail.vip_type.or(vip_type);
                    }
                    let saved =
                        save_kugou_secret(&owned, secret, nickname, avatar_url, vip_type, true)
                            .await?;
                    Ok(ProviderLoginOutcome::SignedIn(saved))
                }
            }
        })
    }

    pub fn login_kugou_manual(
        &self,
        edition: KugouEdition,
        raw: String,
        cancel: Cancellation,
    ) -> Result<Ticket<StoredProviderAccounts>, AppError> {
        let mut secret = kugou_auth::parse_manual_credentials(edition, &raw)?;
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let client = state.network.clients.load_full().provider_auth.clone();
        let deadline = Instant::now() + AUTH_DEADLINE;
        state.online.jobs.spawn_drain(async move {
            let (nickname, avatar_url, vip_type) =
                run_bounded(&owned.closing, &cancel, deadline, async {
                    if secret.dfid.trim().is_empty() || secret.dfid.trim() == "-" {
                        let device = kugou_auth::KugouDevice {
                            mid: secret.mid.clone(),
                            guid: secret.guid.clone(),
                            dev: secret.dev.clone(),
                            mac: secret.mac.clone(),
                            dfid: "-".into(),
                        };
                        if let Ok(dfid) = kugou_auth::register_dev(
                            &client,
                            edition,
                            &device,
                            Some(&secret.userid),
                            Some(&secret.token),
                        )
                        .await
                        {
                            secret.dfid = dfid;
                        }
                    }
                    let mut nickname = None;
                    let mut avatar_url = None;
                    let mut vip_type = None;
                    if let Ok(detail) = kugou_auth::fetch_user_detail(&client, &secret).await {
                        nickname = detail.nickname;
                        avatar_url = detail.avatar_url;
                        vip_type = detail.vip_type;
                    }
                    Ok::<_, AppError>((nickname, avatar_url, vip_type))
                })
                .await?;
            save_kugou_secret(&owned, secret, nickname, avatar_url, vip_type, true).await
        })
    }

    pub fn refresh_kugou(
        &self,
        cancel: Cancellation,
    ) -> Result<Ticket<StoredProviderAccounts>, AppError> {
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let client = state.network.clients.load_full().provider_auth.clone();
        let deadline = Instant::now() + AUTH_DEADLINE;
        state.online.jobs.spawn_drain(async move {
            let (record, _) = load_active_record(&owned, AccountProvider::Kugou).await?;
            let Some(record) = record.filter(|r| r.summary.has_credentials) else {
                return Err(AppError::Unauthorized("No active Kugou account".into()));
            };
            let mut secret: KugouAccountSecret = serde_json::from_str(&record.secret_json)
                .map_err(|_| {
                    AppError::Unauthorized("Stored Kugou credentials are invalid".into())
                })?;
            let profile = run_bounded(&owned.closing, &cancel, deadline, async {
                let mut profile = kugou_auth::refresh_token(&client, &mut secret).await?;
                if let Ok(detail) = kugou_auth::fetch_user_detail(&client, &secret).await {
                    profile.nickname = detail.nickname.or(profile.nickname);
                    profile.avatar_url = detail.avatar_url.or(profile.avatar_url);
                    profile.vip_type = detail.vip_type.or(profile.vip_type);
                }
                Ok(profile)
            })
            .await?;
            save_kugou_secret(
                &owned,
                secret,
                profile.nickname.or(record.summary.nickname),
                profile.avatar_url.or(record.summary.avatar_url),
                profile.vip_type.or(record.summary.vip_type),
                false,
            )
            .await
        })
    }

    pub fn begin_qq_qr(&self, cancel: Cancellation) -> Result<Ticket<QqQrChallenge>, AppError> {
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let client = state.network.clients.load_full().provider_auth.clone();
        let deadline = Instant::now() + AUTH_DEADLINE;
        state.online.jobs.spawn_drain(async move {
            run_bounded(&owned.closing, &cancel, deadline, async {
                qq_auth::begin_qr_login(&client)
                    .await
                    .map_err(AppError::from)
            })
            .await
        })
    }

    pub fn poll_qq_qr(
        &self,
        challenge: QqQrChallenge,
        cancel: Cancellation,
    ) -> Result<Ticket<ProviderLoginOutcome>, AppError> {
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let client = state.network.clients.load_full().provider_auth.clone();
        let deadline = Instant::now() + AUTH_DEADLINE;
        state.online.jobs.spawn_drain(async move {
            let polled = run_bounded(&owned.closing, &cancel, deadline, async {
                qq_auth::poll_qr_login(&client, &challenge.qrsig)
                    .await
                    .map_err(AppError::from)
            })
            .await?;
            match polled {
                QqQrPoll::Waiting => Ok(ProviderLoginOutcome::Waiting),
                QqQrPoll::Scanned => Ok(ProviderLoginOutcome::Scanned),
                QqQrPoll::Expired => Ok(ProviderLoginOutcome::Expired),
                QqQrPoll::Confirmed { secret, profile } => {
                    let saved = save_qq_secret(&owned, *secret, profile, true).await?;
                    Ok(ProviderLoginOutcome::SignedIn(saved))
                }
            }
        })
    }

    pub fn login_qq_manual(
        &self,
        raw: String,
        _cancel: Cancellation,
    ) -> Result<Ticket<StoredProviderAccounts>, AppError> {
        let secret = qq_auth::parse_manual_credentials(&raw)?;
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        state.online.jobs.spawn_drain(async move {
            save_qq_secret(&owned, secret, qq_auth::QqProfile::default(), true).await
        })
    }

    pub fn refresh_qq(
        &self,
        cancel: Cancellation,
    ) -> Result<Ticket<StoredProviderAccounts>, AppError> {
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let client = state.network.clients.load_full().provider_auth.clone();
        let deadline = Instant::now() + AUTH_DEADLINE;
        state.online.jobs.spawn_drain(async move {
            let (record, _) = load_active_record(&owned, AccountProvider::Qq).await?;
            let Some(record) = record.filter(|r| r.summary.has_credentials) else {
                return Err(AppError::Unauthorized("No active QQ Music account".into()));
            };
            let secret: QqAccountSecret = serde_json::from_str(&record.secret_json)
                .map_err(|_| AppError::Unauthorized("Stored QQ credentials are invalid".into()))?;
            let (next_secret, profile) = run_bounded(&owned.closing, &cancel, deadline, async {
                qq_auth::refresh_credential(&client, &secret)
                    .await
                    .map_err(AppError::from)
            })
            .await?;
            let merged_profile = qq_auth::QqProfile {
                nickname: profile.nickname.or(record.summary.nickname),
                avatar_url: profile.avatar_url.or(record.summary.avatar_url),
                vip_type: profile.vip_type.or(record.summary.vip_type),
            };
            save_qq_secret(&owned, next_secret, merged_profile, false).await
        })
    }

    pub fn logout(
        &self,
        provider: AccountProvider,
    ) -> Result<Ticket<StoredProviderAccounts>, AppError> {
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        state.control.submit(move || {
            let snapshot = owned
                .app_db
                .clear_active_provider_account(provider)
                .map_err(AppError::from)?;
            owned
                .changes
                .publish(&[Domain::Accounts, Domain::Providers]);
            Ok(snapshot)
        })
    }

    pub fn delete(
        &self,
        provider: AccountProvider,
        account_id: String,
    ) -> Result<Ticket<StoredProviderAccounts>, AppError> {
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        state.control.submit(move || {
            let snapshot = owned
                .app_db
                .delete_provider_account(provider, &account_id)
                .map_err(AppError::from)?;
            owned
                .changes
                .publish(&[Domain::Accounts, Domain::Providers]);
            Ok(snapshot)
        })
    }
}

/// Resolves a QQ or Kugou stream for playback or download:
/// 1. Checks verified downloaded local file reuse (when `allow_local_reuse` is true).
/// 2. Uses the active DPAPI-protected provider account when signed in, with one
///    silent token refresh retry on rejection.
/// 3. Falls back to anonymous public catalog resolution when unauthenticated.
pub(crate) async fn resolve_provider_stream(
    state: &Arc<AppState>,
    track_id: TrackId,
    metadata: Option<ProviderTrackMetadata>,
    requested_level: Option<QualityPreference>,
    allow_local_reuse: bool,
    cancel: &Cancellation,
) -> Result<ResolvedCatalogStream, AppError> {
    let provider = match track_id {
        TrackId::Qq(_) => AccountProvider::Qq,
        TrackId::Kugou(_) => AccountProvider::Kugou,
        TrackId::Ncm(_) => {
            return Err(AppError::InvalidInput(
                "NCM streams must use the NCM playback resolver".into(),
            ));
        }
    };
    let effective_level = effective_provider_quality(state, requested_level);

    if allow_local_reuse {
        let db_state = Arc::clone(state);
        let downloaded = state
            .db_jobs
            .clone()
            .spawn_blocking(move |c| {
                c.check()?;
                super::downloaded_files::find_file(&db_state.app_db, track_id, effective_level)
            })?
            .result()
            .await?;
        if let Some(downloaded) = downloaded
            && let Ok(local_path) =
                crate::source_policy::validate_path(&downloaded.path.to_string_lossy())
        {
            state.online.stream_qualities.lock().insert(
                track_id,
                local_path.clone(),
                downloaded.quality,
            );
            return Ok(ResolvedCatalogStream {
                track_id,
                host: String::new(),
                url: local_path,
                quality: downloaded.quality,
            });
        }
    }

    let deadline = Instant::now() + STREAM_DEADLINE;
    let client = state.network.clients.load_full().provider.clone();
    let auth_client = state.network.clients.load_full().provider_auth.clone();
    let (active_record, _) = load_active_record(state, provider).await?;

    let resolved = run_bounded(&state.closing, cancel, deadline, async {
        if let Some(record) = active_record.filter(|r| r.summary.has_credentials) {
            match provider {
                AccountProvider::Kugou => {
                    let mut secret: KugouAccountSecret = serde_json::from_str(&record.secret_json)
                        .map_err(|_| {
                            AppError::Unauthorized(
                                "Stored Kugou credentials are unreadable; please sign in again"
                                    .into(),
                            )
                        })?;
                    match stream::kugou::resolve_authenticated(
                        &client,
                        track_id,
                        metadata.clone(),
                        Some(effective_level),
                        &secret,
                    )
                    .await
                    {
                        Ok(stream) => Ok(stream),
                        Err(AppError::Unauthorized(_)) => {
                            let profile =
                                kugou_auth::refresh_token(&auth_client, &mut secret).await?;
                            let _ = save_kugou_secret(
                                state,
                                secret.clone(),
                                profile.nickname.or(record.summary.nickname),
                                profile.avatar_url.or(record.summary.avatar_url),
                                profile.vip_type.or(record.summary.vip_type),
                                false,
                            )
                            .await;
                            stream::kugou::resolve_authenticated(
                                &client,
                                track_id,
                                metadata,
                                Some(effective_level),
                                &secret,
                            )
                            .await
                        }
                        Err(error) => Err(error),
                    }
                }
                AccountProvider::Qq => {
                    let secret: QqAccountSecret = serde_json::from_str(&record.secret_json)
                        .map_err(|_| {
                            AppError::Unauthorized(
                                "Stored QQ credentials are unreadable; please sign in again".into(),
                            )
                        })?;
                    match stream::qq::resolve_authenticated(
                        &client,
                        track_id,
                        metadata.clone(),
                        Some(effective_level),
                        &secret,
                    )
                    .await
                    {
                        Ok(stream) => Ok(stream),
                        Err(error) if secret.can_refresh() => {
                            match qq_auth::refresh_credential(&auth_client, &secret).await {
                                Ok((next_secret, profile)) => {
                                    let _ = save_qq_secret(
                                        state,
                                        next_secret.clone(),
                                        qq_auth::QqProfile {
                                            nickname: profile.nickname.or(record.summary.nickname),
                                            avatar_url: profile
                                                .avatar_url
                                                .or(record.summary.avatar_url),
                                            vip_type: profile.vip_type.or(record.summary.vip_type),
                                        },
                                        false,
                                    )
                                    .await;
                                    stream::qq::resolve_authenticated(
                                        &client,
                                        track_id,
                                        metadata,
                                        Some(effective_level),
                                        &next_secret,
                                    )
                                    .await
                                }
                                Err(_) => Err(error),
                            }
                        }
                        Err(error) => Err(error),
                    }
                }
            }
        } else {
            // Anonymous fallback when no account is signed in.
            match track_id {
                TrackId::Qq(_) => {
                    stream::qq::resolve(&client, track_id, metadata, Some(effective_level)).await
                }
                TrackId::Kugou(_) => {
                    stream::kugou::resolve(&client, track_id, metadata, Some(effective_level)).await
                }
                TrackId::Ncm(_) => unreachable!(),
            }
        }
    })
    .await?;

    state.online.stream_qualities.lock().insert(
        resolved.track_id,
        resolved.url.clone(),
        resolved.quality,
    );
    Ok(resolved)
}

fn effective_provider_quality(
    state: &AppState,
    requested_level: Option<QualityPreference>,
) -> QualityPreference {
    let pref = requested_level.unwrap_or_else(|| {
        let configured = state.online.online_settings.get().default_level;
        NcmQuality::parse(&configured)
            .map(QualityPreference::from_ncm)
            .unwrap_or(QualityPreference::Exhigh)
    });
    match pref {
        QualityPreference::NcmSurround
        | QualityPreference::NcmSpatial
        | QualityPreference::NcmMaster => QualityPreference::Hires,
        other => other,
    }
}

async fn load_active_record(
    state: &Arc<AppState>,
    provider: AccountProvider,
) -> Result<(Option<ProviderAccountRecord>, u64), AppError> {
    let owned = Arc::clone(state);
    state
        .db_jobs
        .clone()
        .spawn_blocking(move |cancel| {
            cancel.check()?;
            owned
                .app_db
                .active_provider_account(provider)
                .map_err(AppError::from)
        })?
        .result()
        .await
}

async fn save_kugou_secret(
    state: &Arc<AppState>,
    secret: KugouAccountSecret,
    nickname: Option<String>,
    avatar_url: Option<String>,
    vip_type: Option<i64>,
    set_active: bool,
) -> Result<StoredProviderAccounts, AppError> {
    let secret_json = serde_json::to_string(&secret)
        .map_err(|error| AppError::Failed(format!("Serialize Kugou credentials: {error}")))?;
    let upsert = ProviderAccountUpsert {
        provider: AccountProvider::Kugou,
        account_id: secret.userid,
        edition: secret.edition.as_str().to_owned(),
        nickname,
        avatar_url,
        vip_type,
        secret_json,
        expires_at_ms: None,
        set_active,
    };
    commit_upsert(state, upsert).await
}

async fn save_qq_secret(
    state: &Arc<AppState>,
    secret: QqAccountSecret,
    profile: qq_auth::QqProfile,
    set_active: bool,
) -> Result<StoredProviderAccounts, AppError> {
    let expires_at_ms = secret.expires_at_ms();
    let secret_json = serde_json::to_string(&secret)
        .map_err(|error| AppError::Failed(format!("Serialize QQ credentials: {error}")))?;
    let upsert = ProviderAccountUpsert {
        provider: AccountProvider::Qq,
        account_id: secret.musicid,
        edition: "ptlogin".into(),
        nickname: profile.nickname,
        avatar_url: profile.avatar_url,
        vip_type: profile.vip_type,
        secret_json,
        expires_at_ms,
        set_active,
    };
    commit_upsert(state, upsert).await
}

async fn commit_upsert(
    state: &Arc<AppState>,
    upsert: ProviderAccountUpsert,
) -> Result<StoredProviderAccounts, AppError> {
    let owned = Arc::clone(state);
    state
        .control
        .submit_wait(move || {
            let snapshot = owned
                .app_db
                .upsert_provider_account(&upsert)
                .map_err(AppError::from)?;
            owned
                .changes
                .publish(&[Domain::Accounts, Domain::Providers]);
            Ok(snapshot)
        })
        .await?
        .result()
        .await
}

async fn run_bounded<T>(
    closing: &Cancellation,
    cancel: &Cancellation,
    deadline: Instant,
    future: impl std::future::Future<Output = Result<T, AppError>>,
) -> Result<T, AppError> {
    tokio::select! {
        biased;
        _ = closing.cancelled() => Err(AppError::Cancelled),
        _ = cancel.cancelled() => Err(AppError::Cancelled),
        result = tokio::time::timeout_at(deadline.into(), future) => {
            closing.check()?;
            cancel.check()?;
            result.unwrap_or_else(|_| Err(AppError::Timeout("Provider request timed out".into())))
        }
    }
}
