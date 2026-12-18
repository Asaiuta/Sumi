//! Last.fm authorization lifecycle and protected profile-local session storage.

use crate::{
    application::lastfm_api::{
        AuthorizationToken, LastFmApi, LastFmCredentials, LastFmError, LastFmSession, Scrobble,
        ScrobbleResult, TrackMetadata,
    },
    atomic_file,
    credential_protection::{protect, unprotect},
};
use parking_lot::Mutex;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::watch,
    time::{Instant, sleep, sleep_until, timeout, timeout_at},
};

const SESSION_FILE_NAME: &str = "lastfm-session.json";
const SESSION_FILE_VERSION: u32 = 1;
const OUTBOX_FILE_NAME: &str = "lastfm-outbox.json";
const OUTBOX_FILE_VERSION: u32 = 2;
const MAX_OUTBOX_BYTES: usize = 512 * 1024;
const MAX_OUTBOX_ENTRIES: usize = 256;
const MAX_RETRY_DELAY_SECS: u64 = 3_600;
const MAX_LOVE_OPERATION_KEYS: usize = 256;
const MAX_SESSION_FILE_BYTES: usize = 64 * 1024;
const STATUS_USERNAME_MAX_BYTES: usize = 128;
const TOKEN_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const AUTHORIZATION_TIMEOUT: Duration = Duration::from_secs(120);
const AUTHORIZATION_POLL_INTERVAL: Duration = Duration::from_secs(3);
const MAX_AUTHORIZATION_POLLS: usize = 40;

/// Bounded, nonsensitive state for application and UI consumers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LastFmStatus {
    Disconnected,
    Authorizing { generation: u64 },
    Connected { username: String },
    Error(LastFmStatusError),
}

/// Fixed status categories; messages never contain API payloads or credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastFmStatusError {
    MissingCredentials,
    AuthorizationFailed,
    TimedOut,
    StorageFailed,
}

/// Browser authorization URL and the generation that owns the request.
pub struct AuthorizationRequest {
    pub url: Url,
    pub generation: u64,
}

impl std::fmt::Debug for AuthorizationRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AuthorizationRequest")
            .field("url", &"[authorization URL redacted]")
            .field("generation", &self.generation)
            .finish()
    }
}

/// Errors deliberately omit paths, response bodies, tokens, and session keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LastFmIntegrationError {
    #[error("Last.fm API credentials are unavailable")]
    MissingCredentials,
    #[error("Last.fm API request failed: {0}")]
    Api(LastFmError),
    #[error("Last.fm authorization was cancelled")]
    Cancelled,
    #[error("Last.fm authorization generation is stale")]
    StaleGeneration,
    #[error("Last.fm authorization is not ready to complete")]
    AuthorizationNotReady,
    #[error("Last.fm authorization timed out")]
    TimedOut,
    #[error("Last.fm session storage failed")]
    Storage,
    #[error("Stored Last.fm session data is invalid")]
    InvalidStoredData,
    #[error("Stored Last.fm session data exceeds its size limit")]
    StoredDataTooLarge,
    #[error("Last.fm authorization generation space is exhausted")]
    GenerationExhausted,
    #[error("Last.fm scrobble outbox is full")]
    OutboxFull,
}

type IntegrationResult<T> = Result<T, LastFmIntegrationError>;

/// Owns one authorization lifecycle and its encrypted profile-local session.
///
/// `profile_dir` is the application's profile directory. The session file is
/// always stored separately as `lastfm-session.json` beneath that directory.
pub struct LastFmIntegration {
    api: Option<Arc<LastFmApi>>,
    credentials: Option<Arc<LastFmCredentials>>,
    session_path: PathBuf,
    outbox_path: PathBuf,
    outbox: Mutex<Vec<PendingScrobble>>,
    outbox_flush: tokio::sync::Mutex<()>,
    scrobbling_enabled: Mutex<bool>,
    scrobble_revision: watch::Sender<u64>,
    love_sync_enabled: AtomicBool,
    love_revision: watch::Sender<u64>,
    love_operations: Mutex<HashMap<String, LoveOperationSlot>>,
    inner: Mutex<Inner>,
    generation_changed: watch::Sender<u64>,
}

struct LoveOperationSlot {
    revision: u64,
    lock: Arc<tokio::sync::Mutex<()>>,
}

pub(crate) struct LoveOperation {
    key: String,
    revision: u64,
    love_generation: u64,
    account_generation: u64,
    lock: Arc<tokio::sync::Mutex<()>>,
}

struct Inner {
    generation: u64,
    phase: Phase,
    session: Option<LastFmSession>,
}

enum Phase {
    Disconnected,
    Authorizing {
        generation: u64,
        token: Option<Arc<AuthorizationToken>>,
    },
    Connected,
    Error(LastFmStatusError),
}

impl Inner {
    fn is_authorizing(&self, generation: u64) -> bool {
        matches!(
            &self.phase,
            Phase::Authorizing {
                generation: current,
                ..
            } if *current == generation
        )
    }

    fn status(&self) -> LastFmStatus {
        match &self.phase {
            Phase::Disconnected => LastFmStatus::Disconnected,
            Phase::Authorizing { generation, .. } => LastFmStatus::Authorizing {
                generation: *generation,
            },
            Phase::Connected => self
                .session
                .as_ref()
                .map(|session| LastFmStatus::Connected {
                    username: bounded_username(session.name()),
                })
                .unwrap_or(LastFmStatus::Disconnected),
            Phase::Error(error) => LastFmStatus::Error(*error),
        }
    }

    fn idle_phase(&self) -> Phase {
        if self.session.is_some() {
            Phase::Connected
        } else {
            Phase::Disconnected
        }
    }
}

impl LastFmIntegration {
    /// Creates the integration without loading disk state. Call `load_session`
    /// or use `load` when the profile should be restored immediately.
    pub fn new(
        profile_dir: impl Into<PathBuf>,
        api: Option<Arc<LastFmApi>>,
        credentials: Option<Arc<LastFmCredentials>>,
    ) -> Self {
        let profile_dir = profile_dir.into();
        let (generation_changed, _) = watch::channel(0);
        let (scrobble_revision, _) = watch::channel(0);
        let (love_revision, _) = watch::channel(0);
        Self {
            api,
            credentials,
            session_path: profile_dir.join(SESSION_FILE_NAME),
            outbox_path: profile_dir.join(OUTBOX_FILE_NAME),
            outbox: Mutex::new(Vec::new()),
            outbox_flush: tokio::sync::Mutex::new(()),
            scrobbling_enabled: Mutex::new(false),
            scrobble_revision,
            love_sync_enabled: AtomicBool::new(false),
            love_revision,
            love_operations: Mutex::new(HashMap::new()),
            inner: Mutex::new(Inner {
                generation: 0,
                phase: Phase::Disconnected,
                session: None,
            }),
            generation_changed,
        }
    }

    /// Creates the integration and restores its saved session if present.
    pub fn load(
        profile_dir: impl Into<PathBuf>,
        api: Option<Arc<LastFmApi>>,
        credentials: Option<Arc<LastFmCredentials>>,
    ) -> IntegrationResult<Self> {
        let integration = Self::new(profile_dir, api, credentials);
        integration.load_session()?;
        Ok(integration)
    }

    /// Reads the profile-local protected session. Missing files leave a clear
    /// disconnected state, including when API credentials were not injected.
    pub fn load_session(&self) -> IntegrationResult<LastFmStatus> {
        let mut inner = self.inner.lock();
        self.advance_generation(&mut inner)?;

        match read_session(&self.session_path) {
            Ok(session) => {
                inner.session = session;
                inner.phase = if self.api.is_some() && self.credentials.is_some() {
                    inner.idle_phase()
                } else {
                    Phase::Error(LastFmStatusError::MissingCredentials)
                };
            }
            Err(error) => {
                inner.session = None;
                inner.phase = Phase::Error(LastFmStatusError::StorageFailed);
                return Err(error);
            }
        }
        match read_outbox(&self.outbox_path) {
            Ok(outbox) => *self.outbox.lock() = outbox,
            Err(error) => {
                inner.phase = Phase::Error(LastFmStatusError::StorageFailed);
                return Err(error);
            }
        }
        Ok(inner.status())
    }

    pub fn status(&self) -> LastFmStatus {
        self.inner.lock().status()
    }

    /// Returns the active account generation only while connected to a session.
    pub fn connected_generation(&self) -> Option<u64> {
        let inner = self.inner.lock();
        (matches!(inner.phase, Phase::Connected) && inner.session.is_some())
            .then_some(inner.generation)
    }

    pub fn can_flush_pending(&self) -> bool {
        if !*self.scrobbling_enabled.lock() {
            return false;
        }
        let inner = self.inner.lock();
        matches!(inner.phase, Phase::Connected)
            && inner.session.is_some()
            && self.api.is_some()
            && self.credentials.is_some()
    }

    pub fn set_scrobbling_enabled(&self, enabled: bool) {
        let mut current = self.scrobbling_enabled.lock();
        if *current != enabled {
            *current = enabled;
            self.scrobble_revision.send_modify(|revision| {
                *revision = revision.saturating_add(1);
            });
        }
    }

    pub fn set_love_sync_enabled(&self, enabled: bool) {
        if self.love_sync_enabled.swap(enabled, Ordering::AcqRel) != enabled {
            self.love_revision.send_modify(|revision| {
                *revision = revision.saturating_add(1);
            });
        }
    }

    pub(crate) fn reserve_love_operation(&self, track: &TrackMetadata) -> Option<LoveOperation> {
        if !self.love_sync_enabled.load(Ordering::Acquire) {
            return None;
        }
        let account_generation = self.connected_generation()?;
        let key = format!(
            "{}:{}{}:{}",
            track.artist.len(),
            track.artist,
            track.track.len(),
            track.track
        );
        let mut operations = self.love_operations.lock();
        if !operations.contains_key(&key) && operations.len() >= MAX_LOVE_OPERATION_KEYS {
            let idle_key = operations
                .iter()
                .find_map(|(key, slot)| (Arc::strong_count(&slot.lock) == 1).then(|| key.clone()));
            if let Some(idle_key) = idle_key {
                operations.remove(&idle_key);
            }
        }
        if !operations.contains_key(&key) && operations.len() >= MAX_LOVE_OPERATION_KEYS {
            return None;
        }
        let slot = operations
            .entry(key.clone())
            .or_insert_with(|| LoveOperationSlot {
                revision: 0,
                lock: Arc::new(tokio::sync::Mutex::new(())),
            });
        slot.revision = slot.revision.checked_add(1)?;
        Some(LoveOperation {
            key,
            revision: slot.revision,
            love_generation: *self.love_revision.borrow(),
            account_generation,
            lock: Arc::clone(&slot.lock),
        })
    }

    /// Fetches a token and returns a URL for the user's browser. A new request
    /// invalidates every earlier authorization generation.
    pub async fn request_authorization(&self) -> IntegrationResult<AuthorizationRequest> {
        let (generation, api, api_key, mut cancellation) = {
            let mut inner = self.inner.lock();
            let generation = self.advance_generation(&mut inner)?;
            inner.phase = Phase::Authorizing {
                generation,
                token: None,
            };
            if let Err(error) = self.clear_outbox() {
                inner.phase = Phase::Error(LastFmStatusError::StorageFailed);
                return Err(error);
            }

            let Some(api) = self.api.as_ref().cloned() else {
                inner.phase = Phase::Error(LastFmStatusError::MissingCredentials);
                return Err(LastFmIntegrationError::MissingCredentials);
            };
            let Some(credentials) = self.credentials.as_ref() else {
                inner.phase = Phase::Error(LastFmStatusError::MissingCredentials);
                return Err(LastFmIntegrationError::MissingCredentials);
            };
            (
                generation,
                api,
                credentials.api_key().to_owned(),
                self.generation_changed.subscribe(),
            )
        };

        let token_result = tokio::select! {
            biased;
            changed = cancellation.changed() => {
                let _ = changed;
                return Err(LastFmIntegrationError::Cancelled);
            }
            result = timeout(TOKEN_REQUEST_TIMEOUT, api.get_token()) => result,
        };

        let token = match token_result {
            Ok(Ok(token)) => Arc::new(token),
            Ok(Err(error)) => {
                if !self.set_error_if_current(generation, LastFmStatusError::AuthorizationFailed) {
                    return Err(LastFmIntegrationError::Cancelled);
                }
                return Err(LastFmIntegrationError::Api(error));
            }
            Err(_) => {
                if !self.set_error_if_current(generation, LastFmStatusError::TimedOut) {
                    return Err(LastFmIntegrationError::Cancelled);
                }
                return Err(LastFmIntegrationError::TimedOut);
            }
        };

        let mut url = Url::parse("https://www.last.fm/api/auth/")
            .expect("Last.fm authorization URL is valid");
        url.query_pairs_mut()
            .append_pair("api_key", &api_key)
            .append_pair("token", token.as_str());

        let mut inner = self.inner.lock();
        if !inner.is_authorizing(generation) {
            return Err(LastFmIntegrationError::Cancelled);
        }
        inner.phase = Phase::Authorizing {
            generation,
            token: Some(token),
        };
        Ok(AuthorizationRequest { url, generation })
    }

    /// Explicitly completes authorization. Only the documented not-authorized
    /// response is polled at three-second intervals for at most 120 seconds;
    /// transport and permanent API failures stop immediately.
    pub async fn complete_authorization(&self, generation: u64) -> IntegrationResult<LastFmStatus> {
        let (api, token, mut cancellation) = {
            let inner = self.inner.lock();
            if inner.generation != generation {
                return Err(LastFmIntegrationError::StaleGeneration);
            }
            let Phase::Authorizing {
                generation: current,
                token: Some(token),
            } = &inner.phase
            else {
                return Err(LastFmIntegrationError::AuthorizationNotReady);
            };
            if *current != generation {
                return Err(LastFmIntegrationError::StaleGeneration);
            }
            let Some(api) = self.api.as_ref().cloned() else {
                return Err(LastFmIntegrationError::MissingCredentials);
            };
            (api, Arc::clone(token), self.generation_changed.subscribe())
        };

        let deadline = Instant::now() + AUTHORIZATION_TIMEOUT;
        let mut polls = 0;
        loop {
            if polls >= MAX_AUTHORIZATION_POLLS {
                return self.timeout_if_current(generation);
            }
            polls += 1;

            let response = tokio::select! {
                biased;
                changed = cancellation.changed() => {
                    let _ = changed;
                    return Err(LastFmIntegrationError::Cancelled);
                }
                response = timeout_at(deadline, api.get_session(token.as_ref())) => response,
            };

            match response {
                Err(_) => return self.timeout_if_current(generation),
                Ok(Ok(session)) => {
                    let status = self.commit_session(generation, session)?;
                    let _ = self.flush_pending().await;
                    return Ok(status);
                }
                Ok(Err(LastFmError::ApiError(Some(14)))) => {
                    if polls >= MAX_AUTHORIZATION_POLLS {
                        return self.timeout_if_current(generation);
                    }
                    let wait = tokio::select! {
                        biased;
                        changed = cancellation.changed() => {
                            let _ = changed;
                            return Err(LastFmIntegrationError::Cancelled);
                        }
                        _ = sleep_until(deadline) => false,
                        _ = sleep(AUTHORIZATION_POLL_INTERVAL) => true,
                    };
                    if !wait {
                        return self.timeout_if_current(generation);
                    }
                }
                Ok(Err(error)) => {
                    if !self
                        .set_error_if_current(generation, LastFmStatusError::AuthorizationFailed)
                    {
                        return Err(LastFmIntegrationError::Cancelled);
                    }
                    return Err(LastFmIntegrationError::Api(error));
                }
            }
        }
    }

    /// Posts a now-playing update only if `expected_generation` is still connected.
    pub async fn update_now_playing(
        &self,
        expected_generation: u64,
        track: &TrackMetadata,
    ) -> IntegrationResult<()> {
        let (generation, api, session, mut generation_changed) = {
            let inner = self.inner.lock();
            if inner.generation != expected_generation {
                return Err(LastFmIntegrationError::StaleGeneration);
            }
            if !matches!(inner.phase, Phase::Connected) {
                return Err(LastFmIntegrationError::MissingCredentials);
            }
            let session = inner
                .session
                .as_ref()
                .ok_or(LastFmIntegrationError::MissingCredentials)?;
            let api = self
                .api
                .as_ref()
                .cloned()
                .ok_or(LastFmIntegrationError::MissingCredentials)?;
            (
                inner.generation,
                api,
                LastFmSession::from_stored(
                    session.name().to_owned(),
                    session.session_key().to_owned(),
                )
                .map_err(LastFmIntegrationError::Api)?,
                self.generation_changed.subscribe(),
            )
        };
        track.validate().map_err(LastFmIntegrationError::Api)?;
        let result = tokio::select! {
            biased;
            changed = generation_changed.changed() => {
                let _ = changed;
                return Err(LastFmIntegrationError::Cancelled);
            }
            result = tokio::time::timeout(
                Duration::from_secs(12),
                api.update_now_playing(&session, track),
            ) => result.map_err(|_| LastFmIntegrationError::TimedOut)?,
        };
        match result {
            Err(LastFmError::ApiError(Some(9))) => {
                self.set_connected_error_if_current(
                    generation,
                    LastFmStatusError::AuthorizationFailed,
                );
                return Err(LastFmIntegrationError::Api(LastFmError::ApiError(Some(9))));
            }
            Err(error) => return Err(LastFmIntegrationError::Api(error)),
            Ok(()) => {}
        }
        self.ensure_connected_generation(generation)
    }

    /// Sends a local favorite transition when Love Sync is enabled.
    ///
    /// The operation token orders changes for the same artist and track. Local
    /// library state remains authoritative when the request fails or is canceled.
    pub(crate) async fn set_loved(
        &self,
        operation: LoveOperation,
        track: &TrackMetadata,
        loved: bool,
    ) -> IntegrationResult<()> {
        if self.connected_generation() != Some(operation.account_generation) {
            return Err(LastFmIntegrationError::StaleGeneration);
        }
        let _serial = operation.lock.lock().await;
        if !self.love_sync_enabled.load(Ordering::Acquire)
            || *self.love_revision.borrow() != operation.love_generation
            || !self.love_operation_is_current(&operation)
        {
            return Ok(());
        }
        let mut generation_changed = self.generation_changed.subscribe();
        let mut love_revision_changed = self.love_revision.subscribe();
        if !self.love_sync_enabled.load(Ordering::Acquire)
            || *love_revision_changed.borrow() != operation.love_generation
            || !self.love_operation_is_current(&operation)
        {
            return Ok(());
        }
        let (generation, api, session) = {
            let inner = self.inner.lock();
            if inner.generation != operation.account_generation {
                return Err(LastFmIntegrationError::StaleGeneration);
            }
            if !matches!(inner.phase, Phase::Connected) {
                return Err(LastFmIntegrationError::MissingCredentials);
            }
            let session = inner
                .session
                .as_ref()
                .ok_or(LastFmIntegrationError::MissingCredentials)?;
            let api = self
                .api
                .as_ref()
                .cloned()
                .ok_or(LastFmIntegrationError::MissingCredentials)?;
            (
                inner.generation,
                api,
                LastFmSession::from_stored(
                    session.name().to_owned(),
                    session.session_key().to_owned(),
                )
                .map_err(LastFmIntegrationError::Api)?,
            )
        };
        track.validate().map_err(LastFmIntegrationError::Api)?;
        let request = async {
            if loved {
                api.love(&session, &track.artist, &track.track).await
            } else {
                api.unlove(&session, &track.artist, &track.track).await
            }
        };
        let result = tokio::select! {
            biased;
            changed = generation_changed.changed() => {
                let _ = changed;
                return Err(LastFmIntegrationError::Cancelled);
            }
            changed = love_revision_changed.changed() => {
                let _ = changed;
                return Err(LastFmIntegrationError::Cancelled);
            }
            result = timeout(Duration::from_secs(12), request) => match result {
                Ok(result) => result,
                Err(_) => return Err(LastFmIntegrationError::TimedOut),
            }
        };
        match result {
            Err(LastFmError::ApiError(Some(9))) => {
                self.set_connected_error_if_current(
                    generation,
                    LastFmStatusError::AuthorizationFailed,
                );
                Err(LastFmIntegrationError::Api(LastFmError::ApiError(Some(9))))
            }
            Err(error) => Err(LastFmIntegrationError::Api(error)),
            Ok(()) => self.ensure_connected_generation(generation),
        }
    }

    fn love_operation_is_current(&self, operation: &LoveOperation) -> bool {
        self.love_operations
            .lock()
            .get(&operation.key)
            .is_some_and(|slot| slot.revision == operation.revision)
    }

    /// Adds one thresholded playback session to the bounded durable outbox if
    /// `expected_generation` is still the connected account generation.
    /// The queue is scoped by username and never stores credentials.
    pub async fn scrobble(
        &self,
        expected_generation: u64,
        playback_session_id: i64,
        scrobble: &Scrobble,
    ) -> IntegrationResult<ScrobbleResult> {
        scrobble
            .track
            .validate()
            .map_err(LastFmIntegrationError::Api)?;
        if scrobble.timestamp < 0 {
            return Err(LastFmIntegrationError::Api(LastFmError::InvalidInput));
        }
        {
            let scrobbling_enabled = self.scrobbling_enabled.lock();
            if !*scrobbling_enabled {
                return Ok(ScrobbleResult {
                    accepted: 0,
                    ignored: 0,
                });
            }
            // Keep the account state lock while admitting the durable record.
            // Disconnect/new authorization take the same lock before clearing the
            // outbox, so an in-flight admission cannot resurrect stale work or
            // attach an earlier playback round to a newly connected account.
            let inner = self.inner.lock();
            if inner.generation != expected_generation {
                return Err(LastFmIntegrationError::StaleGeneration);
            }
            if !matches!(inner.phase, Phase::Connected) {
                return Err(LastFmIntegrationError::MissingCredentials);
            }
            let username = inner
                .session
                .as_ref()
                .ok_or(LastFmIntegrationError::MissingCredentials)?
                .name()
                .to_owned();
            if username.len() > STATUS_USERNAME_MAX_BYTES {
                return Err(LastFmIntegrationError::InvalidStoredData);
            }
            let mut outbox = self.outbox.lock();
            if !outbox.iter().any(|item| {
                item.username == username && item.playback_session_id == playback_session_id
            }) {
                if outbox.len() >= MAX_OUTBOX_ENTRIES {
                    return Err(LastFmIntegrationError::OutboxFull);
                }
                let mut next = outbox.clone();
                next.push(PendingScrobble {
                    username,
                    playback_session_id,
                    scrobble: scrobble.clone(),
                    retry_attempts: 0,
                    next_attempt_at_unix_secs: 0,
                });
                write_outbox(&self.outbox_path, &next)?;
                *outbox = next;
            }
        }
        self.flush_pending().await
    }

    /// Retries queued records for the currently connected account in FIFO order.
    /// Ambiguous network completion is at-least-once because Last.fm has no
    /// idempotency key; ordinary accepted requests are removed atomically.
    pub async fn flush_pending(&self) -> IntegrationResult<ScrobbleResult> {
        if !*self.scrobbling_enabled.lock() {
            return Ok(ScrobbleResult {
                accepted: 0,
                ignored: 0,
            });
        }
        let Ok(_flush) = self.outbox_flush.try_lock() else {
            return Ok(ScrobbleResult {
                accepted: 0,
                ignored: 0,
            });
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut aggregate = ScrobbleResult {
            accepted: 0,
            ignored: 0,
        };
        loop {
            if !*self.scrobbling_enabled.lock() {
                return Ok(aggregate);
            }
            let mut scrobble_revision = self.scrobble_revision.subscribe();
            let mut generation_changed = self.generation_changed.subscribe();
            let (generation, username, api, session) = {
                let inner = self.inner.lock();
                if !matches!(inner.phase, Phase::Connected) {
                    return Err(LastFmIntegrationError::MissingCredentials);
                }
                let session = inner
                    .session
                    .as_ref()
                    .ok_or(LastFmIntegrationError::MissingCredentials)?;
                let api = self
                    .api
                    .as_ref()
                    .cloned()
                    .ok_or(LastFmIntegrationError::MissingCredentials)?;
                (
                    inner.generation,
                    session.name().to_owned(),
                    api,
                    LastFmSession::from_stored(
                        session.name().to_owned(),
                        session.session_key().to_owned(),
                    )
                    .map_err(LastFmIntegrationError::Api)?,
                )
            };
            let pending = self
                .outbox
                .lock()
                .iter()
                .find(|item| item.username == username)
                .cloned();
            let Some(pending) = pending else {
                return Ok(aggregate);
            };
            if pending.next_attempt_at_unix_secs > unix_epoch_secs() {
                return Ok(aggregate);
            }
            if !*self.scrobbling_enabled.lock() {
                return Ok(aggregate);
            }
            let result = tokio::select! {
                biased;
                changed = generation_changed.changed() => {
                    let _ = changed;
                    return Ok(aggregate);
                }
                changed = scrobble_revision.changed() => {
                    let _ = changed;
                    return Ok(aggregate);
                }
                result = timeout_at(deadline, api.scrobble(&session, &pending.scrobble)) => result
            };
            let result = match result {
                Err(_) => return Err(LastFmIntegrationError::TimedOut),
                Ok(Ok(result)) => result,
                Ok(Err(error)) => {
                    if error == LastFmError::ApiError(Some(9)) {
                        self.set_connected_error_if_current(
                            generation,
                            LastFmStatusError::AuthorizationFailed,
                        );
                        return Err(LastFmIntegrationError::Api(error));
                    }
                    let Some(delay) = self.persist_retry_schedule(&pending, &error)? else {
                        return Err(LastFmIntegrationError::Api(error));
                    };
                    self.ensure_connected_generation(generation)?;
                    if Instant::now() + delay >= deadline {
                        return Err(LastFmIntegrationError::Api(error));
                    }
                    tokio::select! {
                        biased;
                        changed = generation_changed.changed() => {
                            let _ = changed;
                            return Ok(aggregate);
                        }
                        changed = scrobble_revision.changed() => {
                            let _ = changed;
                            return Ok(aggregate);
                        }
                        _ = sleep(delay) => {}
                    }
                    continue;
                }
            };
            self.ensure_connected_generation(generation)?;
            let mut outbox = self.outbox.lock();
            let Some(index) = outbox.iter().position(|item| {
                item.username == pending.username
                    && item.playback_session_id == pending.playback_session_id
            }) else {
                continue;
            };
            let mut next = outbox.clone();
            next.remove(index);
            write_outbox(&self.outbox_path, &next)?;
            *outbox = next;
            aggregate.accepted = aggregate.accepted.saturating_add(result.accepted);
            aggregate.ignored = aggregate.ignored.saturating_add(result.ignored);
        }
    }

    pub fn authorization_generation(&self) -> u64 {
        self.inner.lock().generation
    }

    fn ensure_connected_generation(&self, generation: u64) -> IntegrationResult<()> {
        let inner = self.inner.lock();
        if inner.generation != generation || !matches!(inner.phase, Phase::Connected) {
            return Err(LastFmIntegrationError::StaleGeneration);
        }
        Ok(())
    }

    fn persist_retry_schedule(
        &self,
        pending: &PendingScrobble,
        error: &LastFmError,
    ) -> IntegrationResult<Option<Duration>> {
        let Some(delay) = retry_delay(error, pending.retry_attempts) else {
            return Ok(None);
        };
        let mut outbox = self.outbox.lock();
        let Some(index) = outbox.iter().position(|item| {
            item.username == pending.username
                && item.playback_session_id == pending.playback_session_id
        }) else {
            return Ok(None);
        };
        let mut next = outbox.clone();
        let retry = &mut next[index];
        retry.retry_attempts = retry.retry_attempts.saturating_add(1);
        retry.next_attempt_at_unix_secs = unix_epoch_secs().saturating_add(delay.as_secs());
        write_outbox(&self.outbox_path, &next)?;
        *outbox = next;
        Ok(Some(delay))
    }

    fn clear_outbox(&self) -> IntegrationResult<()> {
        let mut outbox = self.outbox.lock();
        let next = Vec::new();
        write_outbox(&self.outbox_path, &next)?;
        outbox.clear();
        Ok(())
    }

    /// cancel a newer authorization attempt.
    pub fn cancel_authorization(&self, generation: u64) -> IntegrationResult<()> {
        let mut inner = self.inner.lock();
        if inner.generation != generation || !inner.is_authorizing(generation) {
            return Err(LastFmIntegrationError::StaleGeneration);
        }
        self.advance_generation(&mut inner)?;
        inner.phase = inner.idle_phase();
        Ok(())
    }

    /// Invalidates pending work during application shutdown while retaining a
    /// successfully saved session for the next launch.
    pub fn shutdown(&self) -> IntegrationResult<()> {
        let mut inner = self.inner.lock();
        self.advance_generation(&mut inner)?;
        inner.phase = inner.idle_phase();
        Ok(())
    }

    /// Invalidates pending work and removes the saved account session.
    pub fn disconnect(&self) -> IntegrationResult<()> {
        let mut inner = self.inner.lock();
        self.advance_generation(&mut inner)?;
        if let Err(error) = self.clear_outbox() {
            inner.phase = Phase::Error(LastFmStatusError::StorageFailed);
            return Err(error);
        }
        match fs::remove_file(&self.session_path) {
            Ok(()) => {
                inner.phase = Phase::Disconnected;
                inner.session = None;
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                inner.phase = Phase::Disconnected;
                inner.session = None;
                Ok(())
            }
            Err(_) => {
                inner.phase = Phase::Error(LastFmStatusError::StorageFailed);
                Err(LastFmIntegrationError::Storage)
            }
        }
    }

    fn advance_generation(&self, inner: &mut Inner) -> IntegrationResult<u64> {
        let Some(generation) = inner.generation.checked_add(1) else {
            inner.phase = inner.idle_phase();
            self.generation_changed.send_replace(inner.generation);
            return Err(LastFmIntegrationError::GenerationExhausted);
        };
        inner.generation = generation;
        self.generation_changed.send_replace(generation);
        Ok(generation)
    }

    fn set_error_if_current(&self, generation: u64, error: LastFmStatusError) -> bool {
        let mut inner = self.inner.lock();
        if !inner.is_authorizing(generation) || inner.generation != generation {
            return false;
        }
        inner.phase = Phase::Error(error);
        true
    }

    fn set_connected_error_if_current(&self, generation: u64, error: LastFmStatusError) -> bool {
        let mut inner = self.inner.lock();
        if inner.generation != generation
            || !matches!(inner.phase, Phase::Connected)
            || inner.session.is_none()
        {
            return false;
        }
        inner.phase = Phase::Error(error);
        self.generation_changed.send_modify(|_| {});
        true
    }

    fn timeout_if_current(&self, generation: u64) -> IntegrationResult<LastFmStatus> {
        if !self.set_error_if_current(generation, LastFmStatusError::TimedOut) {
            return Err(LastFmIntegrationError::Cancelled);
        }
        Err(LastFmIntegrationError::TimedOut)
    }

    fn commit_session(
        &self,
        generation: u64,
        session: LastFmSession,
    ) -> IntegrationResult<LastFmStatus> {
        let mut inner = self.inner.lock();
        if inner.generation != generation || !inner.is_authorizing(generation) {
            return Err(LastFmIntegrationError::Cancelled);
        }
        if let Err(error) = write_session(&self.session_path, &session) {
            inner.phase = Phase::Error(LastFmStatusError::StorageFailed);
            return Err(error);
        }
        inner.session = Some(session);
        inner.phase = Phase::Connected;
        Ok(inner.status())
    }

    #[cfg(test)]
    pub(crate) fn set_test_connected_session(&self, username: &str, session_key: &str) -> u64 {
        let mut inner = self.inner.lock();
        let generation = self.advance_generation(&mut inner).unwrap();
        inner.session =
            Some(LastFmSession::from_stored(username.to_owned(), session_key.to_owned()).unwrap());
        inner.phase = Phase::Connected;
        generation
    }

    #[cfg(test)]
    pub(crate) fn set_test_authorizing(&self) -> u64 {
        let mut inner = self.inner.lock();
        let generation = self.advance_generation(&mut inner).unwrap();
        inner.phase = Phase::Authorizing {
            generation,
            token: None,
        };
        generation
    }

    #[cfg(test)]
    pub(crate) fn test_outbox_entries(&self) -> Vec<(String, i64, Scrobble)> {
        self.outbox
            .lock()
            .iter()
            .map(|item| {
                (
                    item.username.clone(),
                    item.playback_session_id,
                    item.scrobble.clone(),
                )
            })
            .collect()
    }
}

fn retry_delay(error: &LastFmError, retry_attempts: u32) -> Option<Duration> {
    let fallback_secs = 2u64
        .saturating_pow(retry_attempts.min(12))
        .min(MAX_RETRY_DELAY_SECS);
    let delay_secs = match error {
        LastFmError::HttpStatus {
            status: 429,
            retry_after_secs,
        } => retry_after_secs
            .unwrap_or(fallback_secs)
            .clamp(1, MAX_RETRY_DELAY_SECS),
        LastFmError::ApiError(Some(9)) | LastFmError::InvalidInput => return None,
        _ => fallback_secs,
    };
    Some(Duration::from_secs(delay_secs))
}

fn unix_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingScrobble {
    username: String,
    playback_session_id: i64,
    scrobble: Scrobble,
    #[serde(default)]
    retry_attempts: u32,
    #[serde(default)]
    next_attempt_at_unix_secs: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredOutbox {
    version: u32,
    items: Vec<PendingScrobble>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredSession {
    version: u32,
    name: String,
    session_key_ciphertext: Vec<u8>,
}

fn write_session(path: &Path, session: &LastFmSession) -> IntegrationResult<()> {
    let parent = path.parent().ok_or(LastFmIntegrationError::Storage)?;
    fs::create_dir_all(parent).map_err(|_| LastFmIntegrationError::Storage)?;

    let encrypted_key =
        protect(session.session_key().as_bytes()).map_err(|_| LastFmIntegrationError::Storage)?;
    let record = StoredSession {
        version: SESSION_FILE_VERSION,
        name: session.name().to_owned(),
        session_key_ciphertext: encrypted_key,
    };
    let contents = serde_json::to_vec(&record).map_err(|_| LastFmIntegrationError::Storage)?;
    if contents.len() > MAX_SESSION_FILE_BYTES {
        return Err(LastFmIntegrationError::StoredDataTooLarge);
    }
    atomic_file::write(path, &contents).map_err(|_| LastFmIntegrationError::Storage)
}

fn read_session(path: &Path) -> IntegrationResult<Option<LastFmSession>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(LastFmIntegrationError::Storage),
    };
    if file
        .metadata()
        .map_err(|_| LastFmIntegrationError::Storage)?
        .len()
        > MAX_SESSION_FILE_BYTES as u64
    {
        return Err(LastFmIntegrationError::StoredDataTooLarge);
    }

    let mut contents = Vec::with_capacity(MAX_SESSION_FILE_BYTES.min(4096));
    file.by_ref()
        .take((MAX_SESSION_FILE_BYTES + 1) as u64)
        .read_to_end(&mut contents)
        .map_err(|_| LastFmIntegrationError::Storage)?;
    if contents.len() > MAX_SESSION_FILE_BYTES {
        return Err(LastFmIntegrationError::StoredDataTooLarge);
    }

    let record: StoredSession =
        serde_json::from_slice(&contents).map_err(|_| LastFmIntegrationError::InvalidStoredData)?;
    if record.version != SESSION_FILE_VERSION {
        return Err(LastFmIntegrationError::InvalidStoredData);
    }
    let key =
        unprotect(&record.session_key_ciphertext).map_err(|_| LastFmIntegrationError::Storage)?;
    let key = String::from_utf8(key).map_err(|_| LastFmIntegrationError::InvalidStoredData)?;
    let session = LastFmSession::from_stored(record.name, key)
        .map_err(|_| LastFmIntegrationError::InvalidStoredData)?;
    Ok(Some(session))
}

fn write_outbox(path: &Path, items: &[PendingScrobble]) -> IntegrationResult<()> {
    let contents = serde_json::to_vec(&StoredOutbox {
        version: OUTBOX_FILE_VERSION,
        items: items.to_vec(),
    })
    .map_err(|_| LastFmIntegrationError::Storage)?;
    if contents.len() > MAX_OUTBOX_BYTES {
        return Err(LastFmIntegrationError::OutboxFull);
    }
    atomic_file::write(path, &contents).map_err(|_| LastFmIntegrationError::Storage)
}

fn read_outbox(path: &Path) -> IntegrationResult<Vec<PendingScrobble>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(LastFmIntegrationError::Storage),
    };
    if file
        .metadata()
        .map_err(|_| LastFmIntegrationError::Storage)?
        .len()
        > MAX_OUTBOX_BYTES as u64
    {
        return Err(LastFmIntegrationError::StoredDataTooLarge);
    }
    let mut contents = Vec::with_capacity(MAX_OUTBOX_BYTES.min(4096));
    file.by_ref()
        .take((MAX_OUTBOX_BYTES + 1) as u64)
        .read_to_end(&mut contents)
        .map_err(|_| LastFmIntegrationError::Storage)?;
    if contents.len() > MAX_OUTBOX_BYTES {
        return Err(LastFmIntegrationError::StoredDataTooLarge);
    }
    let stored: StoredOutbox =
        serde_json::from_slice(&contents).map_err(|_| LastFmIntegrationError::InvalidStoredData)?;
    if !matches!(stored.version, 1 | OUTBOX_FILE_VERSION) || stored.items.len() > MAX_OUTBOX_ENTRIES
    {
        return Err(LastFmIntegrationError::InvalidStoredData);
    }
    for item in &stored.items {
        if item.username.trim().is_empty()
            || item.username.len() > STATUS_USERNAME_MAX_BYTES
            || item.playback_session_id <= 0
            || item.scrobble.timestamp < 0
        {
            return Err(LastFmIntegrationError::InvalidStoredData);
        }
        item.scrobble
            .track
            .validate()
            .map_err(|_| LastFmIntegrationError::InvalidStoredData)?;
    }
    Ok(stored.items)
}

fn bounded_username(name: &str) -> String {
    if name.len() <= STATUS_USERNAME_MAX_BYTES {
        return name.to_owned();
    }
    let mut boundary = STATUS_USERNAME_MAX_BYTES - '…'.len_utf8();
    while !name.is_char_boundary(boundary) {
        boundary -= 1;
    }
    format!("{}…", &name[..boundary])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn love_operations_are_latest_wins_per_track_and_bound_to_account_generation() {
        let integration = LastFmIntegration::new(
            std::env::temp_dir().join(format!("sumi-lastfm-love-{}", rand::random::<u64>())),
            None,
            None,
        );
        integration.set_love_sync_enabled(true);
        let track = TrackMetadata::new("Artist", "Track");
        assert!(integration.reserve_love_operation(&track).is_none());
        integration.set_test_authorizing();
        assert!(integration.reserve_love_operation(&track).is_none());

        let alice_gen = integration.set_test_connected_session("alice", "alice-key");
        let first = integration.reserve_love_operation(&track).unwrap();
        let latest = integration.reserve_love_operation(&track).unwrap();
        let other = integration
            .reserve_love_operation(&TrackMetadata::new("Artist", "Other Track"))
            .unwrap();

        assert_eq!(latest.account_generation, alice_gen);
        assert!(!integration.love_operation_is_current(&first));
        assert!(integration.love_operation_is_current(&latest));
        assert!(integration.love_operation_is_current(&other));

        // Switching accounts rejects a queued love operation reserved under alice.
        let bob_gen = integration.set_test_connected_session("bob", "bob-key");
        assert_ne!(alice_gen, bob_gen);
        assert_eq!(
            integration.set_loved(latest, &track, true).await,
            Err(LastFmIntegrationError::StaleGeneration)
        );

        let bob_op = integration.reserve_love_operation(&track).unwrap();
        assert_eq!(bob_op.account_generation, bob_gen);
        let enabled_generation = bob_op.love_generation;
        integration.set_love_sync_enabled(false);
        assert!(!integration.love_sync_enabled.load(Ordering::Acquire));
        assert_ne!(*integration.love_revision.borrow(), enabled_generation);
        assert_eq!(integration.set_loved(bob_op, &track, true).await, Ok(()));
    }

    #[test]
    fn retry_delay_handles_http_and_json_api_errors_with_a_cap() {
        assert_eq!(
            retry_delay(
                &LastFmError::HttpStatus {
                    status: 429,
                    retry_after_secs: Some(23),
                },
                4,
            ),
            Some(Duration::from_secs(23))
        );
        assert_eq!(
            retry_delay(&LastFmError::ApiError(Some(29)), 3),
            Some(Duration::from_secs(8))
        );
        assert_eq!(retry_delay(&LastFmError::ApiError(Some(9)), 0), None);
        assert_eq!(
            retry_delay(&LastFmError::Transport, u32::MAX),
            Some(Duration::from_secs(MAX_RETRY_DELAY_SECS))
        );
    }

    #[test]
    fn connected_status_bounds_name_and_never_contains_session_key() {
        let secret_key = "session-key-must-not-appear";
        let session = LastFmSession::from_stored("名".repeat(100), secret_key.to_owned()).unwrap();
        let inner = Inner {
            generation: 7,
            phase: Phase::Connected,
            session: Some(session),
        };

        let status = inner.status();
        let LastFmStatus::Connected { username } = &status else {
            panic!("expected connected status");
        };
        assert!(username.len() <= STATUS_USERNAME_MAX_BYTES);
        assert!(username.ends_with('…'));
        assert!(!format!("{status:?}").contains(secret_key));
    }

    #[test]
    fn invalid_session_error_disables_connected_account_and_rejects_stale_generation() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-lastfm-invalid-session-{}",
            rand::random::<u64>()
        ));
        let integration = LastFmIntegration::new(&directory, None, None);
        {
            let mut inner = integration.inner.lock();
            inner.generation = 7;
            inner.session = Some(
                LastFmSession::from_stored("fixture-user".into(), "fixture-key".into()).unwrap(),
            );
            inner.phase = Phase::Connected;
        }
        let generation_changed = integration.generation_changed.subscribe();

        assert!(
            !integration.set_connected_error_if_current(6, LastFmStatusError::AuthorizationFailed)
        );
        assert!(
            integration.set_connected_error_if_current(7, LastFmStatusError::AuthorizationFailed)
        );
        assert_eq!(
            integration.status(),
            LastFmStatus::Error(LastFmStatusError::AuthorizationFailed)
        );
        assert!(generation_changed.has_changed().unwrap());
        assert!(!integration.can_flush_pending());
    }

    #[test]
    fn restored_session_without_build_credentials_reports_missing_credentials() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-lastfm-missing-creds-{}",
            rand::random::<u64>()
        ));
        fs::create_dir_all(&directory).unwrap();
        let session =
            LastFmSession::from_stored("fixture-user".into(), "fixture-key".into()).unwrap();
        write_session(&directory.join(SESSION_FILE_NAME), &session).unwrap();
        write_outbox(&directory.join(OUTBOX_FILE_NAME), &[]).unwrap();

        let integration = LastFmIntegration::new(&directory, None, None);
        let status = integration.load_session().unwrap();
        assert_eq!(
            status,
            LastFmStatus::Error(LastFmStatusError::MissingCredentials)
        );
        assert!(!integration.can_flush_pending());

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn session_record_serializes_only_the_ciphertext_bytes() {
        let secret_key = b"session-key-must-not-appear";
        let record = StoredSession {
            version: SESSION_FILE_VERSION,
            name: "fixture-user".to_owned(),
            session_key_ciphertext: vec![0x31, 0xA2, 0xD4],
        };
        let serialized = serde_json::to_vec(&record).unwrap();

        assert!(
            !serialized
                .windows(secret_key.len())
                .any(|window| window == secret_key)
        );
        assert!(
            String::from_utf8(serialized)
                .unwrap()
                .contains("session_key_ciphertext")
        );
    }

    #[test]
    fn disconnect_keeps_the_session_when_protected_file_removal_fails() {
        let directory =
            std::env::temp_dir().join(format!("sumi-lastfm-disconnect-{}", rand::random::<u64>()));
        fs::create_dir_all(&directory).unwrap();
        let session_path = directory.join(SESSION_FILE_NAME);
        fs::create_dir(&session_path).unwrap();
        let integration = LastFmIntegration::new(&directory, None, None);
        {
            let mut inner = integration.inner.lock();
            inner.session = Some(
                LastFmSession::from_stored("fixture-user".into(), "fixture-key".into()).unwrap(),
            );
            inner.phase = Phase::Connected;
        }
        let generation = integration.authorization_generation();

        assert_eq!(
            integration.disconnect(),
            Err(LastFmIntegrationError::Storage)
        );
        assert_eq!(integration.authorization_generation(), generation + 1);
        assert!(matches!(
            integration.status(),
            LastFmStatus::Error(LastFmStatusError::StorageFailed)
        ));
        assert!(integration.inner.lock().session.is_some());

        fs::remove_dir(session_path).unwrap();
        fs::remove_file(directory.join(OUTBOX_FILE_NAME)).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[tokio::test]
    async fn oversized_username_is_rejected_before_outbox_admission() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-lastfm-oversized-username-{}",
            rand::random::<u64>()
        ));
        fs::create_dir_all(&directory).unwrap();
        let integration = LastFmIntegration::new(&directory, None, None);
        {
            let mut inner = integration.inner.lock();
            inner.session =
                Some(LastFmSession::from_stored("名".repeat(100), "fixture-key".into()).unwrap());
            inner.phase = Phase::Connected;
        }
        integration.set_scrobbling_enabled(true);
        let generation = integration.connected_generation().unwrap();
        let result = integration
            .scrobble(
                generation,
                42,
                &Scrobble {
                    track: TrackMetadata::new("Fixture Artist", "Fixture Track"),
                    timestamp: 1_700_000_000,
                },
            )
            .await;
        assert_eq!(result, Err(LastFmIntegrationError::InvalidStoredData));
        assert!(!directory.join(OUTBOX_FILE_NAME).exists());
        fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn new_authorization_clears_stale_outbox_before_checking_credentials() {
        let directory =
            std::env::temp_dir().join(format!("sumi-lastfm-auth-clear-{}", rand::random::<u64>()));
        fs::create_dir_all(&directory).unwrap();
        let integration = LastFmIntegration::new(&directory, None, None);
        let pending = PendingScrobble {
            username: "old-user".into(),
            playback_session_id: 7,
            scrobble: Scrobble {
                track: TrackMetadata::new("Fixture Artist", "Fixture Track"),
                timestamp: 1_700_000_000,
            },
            retry_attempts: 0,
            next_attempt_at_unix_secs: 0,
        };
        *integration.outbox.lock() = vec![pending.clone()];
        write_outbox(&integration.outbox_path, &[pending]).unwrap();

        assert!(matches!(
            integration.request_authorization().await,
            Err(LastFmIntegrationError::MissingCredentials)
        ));
        assert!(integration.outbox.lock().is_empty());
        assert!(read_outbox(&integration.outbox_path).unwrap().is_empty());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn disconnect_clears_pending_outbox_before_removing_session() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-lastfm-disconnect-clear-{}",
            rand::random::<u64>()
        ));
        fs::create_dir_all(&directory).unwrap();
        let integration = LastFmIntegration::new(&directory, None, None);
        let pending = PendingScrobble {
            username: "old-user".into(),
            playback_session_id: 8,
            scrobble: Scrobble {
                track: TrackMetadata::new("Fixture Artist", "Fixture Track"),
                timestamp: 1_700_000_001,
            },
            retry_attempts: 0,
            next_attempt_at_unix_secs: 0,
        };
        *integration.outbox.lock() = vec![pending.clone()];
        write_outbox(&integration.outbox_path, &[pending]).unwrap();
        {
            let mut inner = integration.inner.lock();
            inner.session =
                Some(LastFmSession::from_stored("old-user".into(), "fixture-key".into()).unwrap());
            inner.phase = Phase::Connected;
        }

        integration.disconnect().unwrap();
        assert!(integration.outbox.lock().is_empty());
        assert!(read_outbox(&integration.outbox_path).unwrap().is_empty());
        assert!(matches!(integration.status(), LastFmStatus::Disconnected));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn durable_outbox_roundtrips_account_scoped_records_without_credentials() {
        let items = vec![PendingScrobble {
            username: "fixture-user".into(),
            playback_session_id: 42,
            scrobble: Scrobble {
                track: TrackMetadata::new("Fixture Artist", "Fixture Track"),
                timestamp: 1_700_000_000,
            },
            retry_attempts: 4,
            next_attempt_at_unix_secs: 1_700_000_050,
        }];
        let directory =
            std::env::temp_dir().join(format!("sumi-lastfm-outbox-{}", rand::random::<u64>()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join(OUTBOX_FILE_NAME);
        write_outbox(&path, &items).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(bytes.len() < MAX_OUTBOX_BYTES);
        assert!(
            !String::from_utf8(bytes.clone())
                .unwrap()
                .contains("session-key")
        );
        let stored: StoredOutbox = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(stored.version, OUTBOX_FILE_VERSION);
        let decoded = read_outbox(&path).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].username, "fixture-user");
        assert_eq!(decoded[0].playback_session_id, 42);
        assert_eq!(decoded[0].scrobble, items[0].scrobble);
        assert_eq!(decoded[0].retry_attempts, 4);
        assert_eq!(decoded[0].next_attempt_at_unix_secs, 1_700_000_050);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn version_one_outbox_defaults_retry_state_and_migrates_on_write() {
        let directory =
            std::env::temp_dir().join(format!("sumi-lastfm-outbox-v1-{}", rand::random::<u64>()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join(OUTBOX_FILE_NAME);
        let legacy = serde_json::json!({
            "version": 1,
            "items": [{
                "username": "legacy-user",
                "playback_session_id": 3,
                "scrobble": {
                    "track": TrackMetadata::new("Fixture Artist", "Fixture Track"),
                    "timestamp": 1_700_000_000,
                }
            }]
        });
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();

        let mut items = read_outbox(&path).unwrap();
        assert_eq!(items[0].retry_attempts, 0);
        assert_eq!(items[0].next_attempt_at_unix_secs, 0);
        items[0].retry_attempts = 2;
        items[0].next_attempt_at_unix_secs = 1_700_000_060;
        write_outbox(&path, &items).unwrap();
        let stored: StoredOutbox = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(stored.version, OUTBOX_FILE_VERSION);
        assert_eq!(stored.items[0].retry_attempts, 2);
        assert_eq!(stored.items[0].next_attempt_at_unix_secs, 1_700_000_060);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn json_rate_limit_persists_attempt_count_and_next_attempt_time() {
        let directory =
            std::env::temp_dir().join(format!("sumi-lastfm-retry-state-{}", rand::random::<u64>()));
        fs::create_dir(&directory).unwrap();
        let integration = LastFmIntegration::new(&directory, None, None);
        let pending = PendingScrobble {
            username: "fixture-user".into(),
            playback_session_id: 4,
            scrobble: Scrobble {
                track: TrackMetadata::new("Fixture Artist", "Fixture Track"),
                timestamp: 1_700_000_000,
            },
            retry_attempts: 0,
            next_attempt_at_unix_secs: 0,
        };
        *integration.outbox.lock() = vec![pending.clone()];
        write_outbox(&integration.outbox_path, std::slice::from_ref(&pending)).unwrap();
        let before = unix_epoch_secs();

        assert_eq!(
            integration
                .persist_retry_schedule(&pending, &LastFmError::ApiError(Some(29)))
                .unwrap(),
            Some(Duration::from_secs(1))
        );
        let stored = read_outbox(&integration.outbox_path).unwrap();
        assert_eq!(stored[0].retry_attempts, 1);
        assert!(stored[0].next_attempt_at_unix_secs > before);
        assert!(stored[0].next_attempt_at_unix_secs <= before + 2);
        fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn disabled_scrobbling_does_not_admit_or_persist_a_track() {
        let directory =
            std::env::temp_dir().join(format!("sumi-lastfm-disabled-{}", rand::random::<u64>()));
        fs::create_dir_all(&directory).unwrap();
        let integration = LastFmIntegration::new(&directory, None, None);
        let scrobble = Scrobble {
            track: TrackMetadata::new("Fixture Artist", "Fixture Track"),
            timestamp: 1_700_000_000,
        };

        let result = integration.scrobble(0, 1, &scrobble).await.unwrap();

        assert_eq!(
            result,
            ScrobbleResult {
                accepted: 0,
                ignored: 0
            }
        );
        assert!(!integration.outbox_path.exists());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn authorization_debug_redacts_token_bearing_url() {
        let request = AuthorizationRequest {
            url: Url::parse("https://www.last.fm/api/auth/?token=secret-token").unwrap(),
            generation: 9,
        };

        let debug = format!("{request:?}");
        assert!(!debug.contains("secret-token"));
        assert!(debug.contains("generation: 9"));
    }

    #[test]
    fn connected_generation_tracks_only_connected_sessions() {
        let directory =
            std::env::temp_dir().join(format!("sumi-lastfm-conn-gen-{}", rand::random::<u64>()));
        let integration = LastFmIntegration::new(&directory, None, None);
        assert_eq!(integration.connected_generation(), None);

        let auth_gen = integration.set_test_authorizing();
        assert_eq!(integration.connected_generation(), None);
        assert_eq!(integration.authorization_generation(), auth_gen);

        let first = integration.set_test_connected_session("alice", "alice-key");
        assert_eq!(integration.connected_generation(), Some(first));
        assert!(first > auth_gen);

        assert!(
            integration
                .set_connected_error_if_current(first, LastFmStatusError::AuthorizationFailed)
        );
        assert_eq!(integration.connected_generation(), None);

        let second = integration.set_test_connected_session("bob", "bob-key");
        assert_eq!(integration.connected_generation(), Some(second));
        assert!(second > first);

        let _ = fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn scrobble_and_now_playing_reject_stale_account_generation() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-lastfm-stale-account-{}",
            rand::random::<u64>()
        ));
        fs::create_dir_all(&directory).unwrap();
        let integration = LastFmIntegration::new(&directory, None, None);
        integration.set_scrobbling_enabled(true);
        let alice_gen = integration.set_test_connected_session("alice", "alice-key");
        let bob_gen = integration.set_test_connected_session("bob", "bob-key");
        assert_ne!(alice_gen, bob_gen);

        let track = TrackMetadata::new("Fixture Artist", "Fixture Track");
        let scrobble = Scrobble {
            track: track.clone(),
            timestamp: 1_700_000_000,
        };
        assert_eq!(
            integration.update_now_playing(alice_gen, &track).await,
            Err(LastFmIntegrationError::StaleGeneration)
        );
        assert_eq!(
            integration.scrobble(alice_gen, 11, &scrobble).await,
            Err(LastFmIntegrationError::StaleGeneration)
        );
        assert!(integration.outbox.lock().is_empty());
        assert!(!integration.outbox_path.exists());

        // Matching generation admits into bob's outbox before hitting MissingCredentials on flush.
        assert_eq!(
            integration.scrobble(bob_gen, 12, &scrobble).await,
            Err(LastFmIntegrationError::MissingCredentials)
        );
        assert_eq!(
            integration.test_outbox_entries(),
            vec![("bob".to_owned(), 12, scrobble)]
        );
        fs::remove_dir_all(directory).unwrap();
    }
}
