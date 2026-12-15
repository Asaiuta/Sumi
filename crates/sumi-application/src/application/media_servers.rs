//! Bounded application-service facade for persisted media-server sources.
//!
//! The database owns validation, encryption and revision assignment. This
//! facade owns admission, ordered mutation publication and the public service
//! boundary used by desktop adapters.

use super::{AppError, AppServices, changes::Domain, jobs::Ticket};
use crate::app_database::{
    MediaServerConfig, MediaServerError, MediaServerProtocol, MediaServerRecord, MediaServerUpsert,
};
use std::sync::Arc;

pub use crate::app_database::{
    MediaServerConfig as StoredMediaServerConfig, MediaServerUpsert as SaveMediaServer,
};

#[derive(Clone)]
pub struct MediaServerService(AppServices);

impl MediaServerService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    /// Lists redacted records. Secrets never cross this method's return type.
    pub fn list(&self) -> Result<Ticket<Vec<MediaServerRecord>>, AppError> {
        let state = self.0.state()?;
        state.db_jobs.clone().spawn_blocking(move |cancel| {
            cancel.check()?;
            state.app_db.list_media_servers().map_err(map_error)
        })
    }

    pub fn get(&self, server_id: String) -> Result<Ticket<Option<MediaServerRecord>>, AppError> {
        let state = self.0.state()?;
        state.db_jobs.clone().spawn_blocking(move |cancel| {
            cancel.check()?;
            state.app_db.get_media_server(&server_id).map_err(map_error)
        })
    }

    /// Pings a configured Subsonic/OpenSubsonic server without exposing its
    /// credentials to the caller. Requests use the independent bounded server
    /// lane and a production client with proxies and redirects disabled.
    pub fn ping(&self, server_id: String) -> Result<Ticket<()>, AppError> {
        let state = self.0.state()?;
        let jobs = Arc::clone(&state.media_server_jobs);
        jobs.spawn(async move {
            let config = load_config_ticket(&state, server_id)?
                .result()
                .await?
                .ok_or_else(|| AppError::NotFound("Media server not found".into()))?;
            let api = configured_subsonic_api(&config)?;
            api.ping().await.map_err(map_subsonic_error)
        })
    }

    /// Searches songs on a configured Subsonic/OpenSubsonic server. Only
    /// bounded catalog metadata crosses the service boundary; stream URLs and
    /// authentication tokens are never returned or persisted here.
    pub fn search(
        &self,
        server_id: String,
        query: String,
        count: u32,
        offset: u32,
    ) -> Result<Ticket<Vec<super::subsonic::SubsonicSong>>, AppError> {
        let state = self.0.state()?;
        let jobs = Arc::clone(&state.media_server_jobs);
        jobs.spawn(async move {
            let config = load_config_ticket(&state, server_id)?
                .result()
                .await?
                .ok_or_else(|| AppError::NotFound("Media server not found".into()))?;
            let api = configured_subsonic_api(&config)?;
            api.search3(&query, count, offset)
                .await
                .map_err(map_subsonic_error)
        })
    }

    /// Tests persisted Jellyfin credentials through the bounded media-server
    /// lane. The resulting access token is deliberately discarded here.
    pub fn test_jellyfin(&self, server_id: String) -> Result<Ticket<()>, AppError> {
        let state = self.0.state()?;
        let jobs = Arc::clone(&state.media_server_jobs);
        jobs.spawn(async move {
            let config = load_config_ticket(&state, server_id)?
                .result()
                .await?
                .ok_or_else(|| AppError::NotFound("Media server not found".into()))?;
            let api = configured_jellyfin_api(&config)?;
            let username = config.username.as_deref().ok_or_else(|| {
                AppError::Unauthorized("Media server credentials are missing".into())
            })?;
            let password = config.secret.as_deref().ok_or_else(|| {
                AppError::Unauthorized("Media server credentials are missing".into())
            })?;
            api.authenticate(username, password)
                .await
                .map(|_| ())
                .map_err(map_jellyfin_error)
        })
    }

    /// Tests persisted Emby credentials; no token or session model crosses the
    /// service ticket boundary.
    pub fn test_emby(&self, server_id: String) -> Result<Ticket<()>, AppError> {
        let state = self.0.state()?;
        let jobs = Arc::clone(&state.media_server_jobs);
        jobs.spawn(async move {
            let config = load_config_ticket(&state, server_id)?
                .result()
                .await?
                .ok_or_else(|| AppError::NotFound("Media server not found".into()))?;
            let api = configured_emby_api(&config)?;
            let username = config.username.as_deref().ok_or_else(|| {
                AppError::Unauthorized("Media server credentials are missing".into())
            })?;
            let password = config.secret.as_deref().ok_or_else(|| {
                AppError::Unauthorized("Media server credentials are missing".into())
            })?;
            api.authenticate(username, password)
                .await
                .map(|_| ())
                .map_err(map_emby_error)
        })
    }

    pub fn save(&self, input: MediaServerUpsert) -> Result<Ticket<MediaServerRecord>, AppError> {
        self.mutate(input)
    }

    pub fn upsert(&self, input: MediaServerUpsert) -> Result<Ticket<MediaServerRecord>, AppError> {
        self.mutate(input)
    }

    pub fn set_default(&self, server_id: String) -> Result<Ticket<MediaServerRecord>, AppError> {
        self.mutate_default(server_id)
    }

    pub fn delete(&self, server_id: String) -> Result<Ticket<()>, AppError> {
        let state = self.0.state()?;
        let owner = Arc::clone(&state);
        state.control.submit(move || {
            owner
                .app_db
                .delete_media_server(&server_id)
                .map_err(map_error)?
                .ok_or_else(|| AppError::NotFound("Media server not found".into()))?;
            owner.changes.publish(&[Domain::Providers]);
            Ok(())
        })
    }

    fn mutate(&self, input: MediaServerUpsert) -> Result<Ticket<MediaServerRecord>, AppError> {
        let state = self.0.state()?;
        let owner = Arc::clone(&state);
        state.control.submit(move || {
            let record = owner
                .app_db
                .upsert_media_server(&input)
                .map_err(map_error)?;
            owner.changes.publish(&[Domain::Providers]);
            Ok(record)
        })
    }

    fn mutate_default(&self, server_id: String) -> Result<Ticket<MediaServerRecord>, AppError> {
        let state = self.0.state()?;
        let owner = Arc::clone(&state);
        state.control.submit(move || {
            let record = owner
                .app_db
                .set_default_media_server(&server_id)
                .map_err(map_error)?
                .ok_or_else(|| AppError::NotFound("Media server not found".into()))?;
            owner.changes.publish(&[Domain::Providers]);
            Ok(record)
        })
    }
}

fn load_config_ticket(
    state: &Arc<super::state::AppState>,
    server_id: String,
) -> Result<Ticket<Option<MediaServerConfig>>, AppError> {
    let owner = Arc::clone(state);
    state.db_jobs.clone().spawn_blocking(move |cancel| {
        cancel.check()?;
        owner
            .app_db
            .load_media_server_config(&server_id)
            .map_err(map_error)
    })
}

pub(crate) fn configured_subsonic_api(
    config: &MediaServerConfig,
) -> Result<super::subsonic::SubsonicApi, AppError> {
    if !matches!(
        config.protocol,
        MediaServerProtocol::Subsonic | MediaServerProtocol::Navidrome
    ) {
        return Err(AppError::InvalidInput(
            "This operation requires a Subsonic-compatible server".into(),
        ));
    }
    let username = config
        .username
        .as_deref()
        .ok_or_else(|| AppError::Unauthorized("Media server credentials are missing".into()))?;
    let password = config
        .secret
        .as_deref()
        .ok_or_else(|| AppError::Unauthorized("Media server credentials are missing".into()))?;
    let credentials = super::subsonic::SubsonicCredentials::new(username, password)
        .map_err(map_subsonic_error)?;
    let endpoint = subsonic_endpoint(config)?;
    super::subsonic::SubsonicApi::new(&endpoint, credentials).map_err(map_subsonic_error)
}

pub(crate) fn configured_jellyfin_api(
    config: &MediaServerConfig,
) -> Result<super::jellyfin::JellyfinApi, AppError> {
    if config.protocol != MediaServerProtocol::Jellyfin {
        return Err(AppError::InvalidInput(
            "This operation requires a Jellyfin server".into(),
        ));
    }
    super::jellyfin::JellyfinApi::new(
        &subsonic_endpoint(config)?,
        &config.server_id,
        config.revision,
    )
    .map_err(map_jellyfin_error)
}

pub(crate) fn configured_emby_api(
    config: &MediaServerConfig,
) -> Result<super::emby::EmbyApi, AppError> {
    if config.protocol != MediaServerProtocol::Emby {
        return Err(AppError::InvalidInput(
            "This operation requires an Emby server".into(),
        ));
    }
    super::emby::EmbyApi::new(
        &subsonic_endpoint(config)?,
        &config.server_id,
        config.revision,
    )
    .map_err(map_emby_error)
}

fn map_jellyfin_error(error: super::jellyfin::JellyfinError) -> AppError {
    use super::jellyfin::JellyfinError;
    match error {
        JellyfinError::InvalidEndpoint | JellyfinError::InvalidInput => {
            AppError::InvalidInput("Invalid Jellyfin request".into())
        }
        JellyfinError::InvalidCredentials
        | JellyfinError::HttpStatus(401 | 403)
        | JellyfinError::ServerRejected => {
            AppError::Unauthorized("Jellyfin server rejected the request".into())
        }
        JellyfinError::HttpStatus(429 | 503) => {
            AppError::RateLimited("Jellyfin server is temporarily rate limiting requests".into())
        }
        _ => AppError::Upstream("Jellyfin server request failed".into()),
    }
}

fn map_emby_error(error: super::emby::EmbyError) -> AppError {
    use super::emby::EmbyError;
    match error {
        EmbyError::InvalidEndpoint | EmbyError::InvalidInput => {
            AppError::InvalidInput("Invalid Emby request".into())
        }
        EmbyError::InvalidCredentials
        | EmbyError::HttpStatus(401 | 403)
        | EmbyError::ServerRejected => {
            AppError::Unauthorized("Emby server rejected the request".into())
        }
        EmbyError::HttpStatus(429 | 503) => {
            AppError::RateLimited("Emby server is temporarily rate limiting requests".into())
        }
        _ => AppError::Upstream("Emby server request failed".into()),
    }
}

pub(crate) fn subsonic_endpoint(config: &MediaServerConfig) -> Result<String, AppError> {
    let mut endpoint = reqwest::Url::parse(&config.origin)
        .map_err(|_| AppError::InvalidInput("Invalid media server origin".into()))?;
    if !matches!(endpoint.scheme(), "http" | "https")
        || endpoint.host_str().is_none()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err(AppError::InvalidInput("Invalid media server origin".into()));
    }

    let mut segments = endpoint
        .path_segments_mut()
        .map_err(|_| AppError::InvalidInput("Invalid media server origin".into()))?;
    segments.clear();
    if !config.base_path.is_empty() {
        let base_path = config.base_path.trim_matches('/');
        if base_path.contains(['?', '#', '\\']) {
            return Err(AppError::InvalidInput(
                "Invalid media server base path".into(),
            ));
        }
        for raw_segment in base_path.split('/') {
            let decoded = percent_encoding::percent_decode_str(raw_segment)
                .decode_utf8()
                .map_err(|_| AppError::InvalidInput("Invalid media server base path".into()))?;
            if decoded.is_empty()
                || decoded == "."
                || decoded == ".."
                || decoded.contains('%')
                || decoded.contains(['/', '\\'])
            {
                return Err(AppError::InvalidInput(
                    "Invalid media server base path".into(),
                ));
            }
            segments.push(&decoded);
        }
    }
    segments.push("");
    drop(segments);
    Ok(endpoint.to_string())
}

fn map_subsonic_error(error: super::subsonic::SubsonicError) -> AppError {
    use super::subsonic::SubsonicError;
    match error {
        SubsonicError::InvalidEndpoint => {
            AppError::InvalidInput("Invalid media server endpoint".into())
        }
        SubsonicError::InvalidCredentials => {
            AppError::Unauthorized("Media server credentials are invalid".into())
        }
        SubsonicError::InvalidInput => AppError::InvalidInput("Invalid Subsonic request".into()),
        SubsonicError::HttpStatus(401 | 403) | SubsonicError::ServerRejected => {
            AppError::Unauthorized("Subsonic server rejected the request".into())
        }
        SubsonicError::HttpStatus(429 | 503) => {
            AppError::RateLimited("Subsonic server is temporarily rate limiting requests".into())
        }
        _ => AppError::Upstream("Subsonic server request failed".into()),
    }
}

fn map_error(error: MediaServerError) -> AppError {
    match error {
        MediaServerError::Database(error) => AppError::Database(error),
        MediaServerError::InvalidInput(message) => AppError::InvalidInput(message),
        MediaServerError::Conflict(message) => AppError::Conflict(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(protocol: MediaServerProtocol, base_path: &str) -> MediaServerConfig {
        MediaServerConfig {
            server_id: "navidrome".into(),
            protocol,
            origin: "http://127.0.0.1:4533".into(),
            base_path: base_path.into(),
            display_name: "Fixture".into(),
            username: Some("fixture-user".into()),
            secret: Some("fixture-password".into()),
            is_default: true,
            revision: 1,
        }
    }

    #[test]
    fn endpoint_preserves_configured_base_path_and_encodes_segments() {
        let config = config(MediaServerProtocol::Navidrome, "/navidrome/my%20music/");

        assert_eq!(
            subsonic_endpoint(&config).unwrap(),
            "http://127.0.0.1:4533/navidrome/my%20music/"
        );
    }

    #[test]
    fn endpoint_rejects_non_subsonic_protocols_and_encoded_traversal() {
        let jellyfin = config(MediaServerProtocol::Jellyfin, "");
        assert!(matches!(
            configured_subsonic_api(&jellyfin),
            Err(AppError::InvalidInput(_))
        ));

        let traversal = config(MediaServerProtocol::Navidrome, "/dav/%252e%252e/private");
        assert!(matches!(
            subsonic_endpoint(&traversal),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn credential_errors_do_not_reflect_server_secrets() {
        let mut config = config(MediaServerProtocol::Subsonic, "");
        config.secret = None;
        let error = configured_subsonic_api(&config).unwrap_err();
        let rendered = error.to_string();
        assert!(!rendered.contains("fixture-password"));
        assert!(matches!(error, AppError::Unauthorized(_)));
    }
}
