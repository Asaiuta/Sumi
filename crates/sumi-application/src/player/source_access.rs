use crate::decoder::{HttpCredentials, MediaLocation};
use crate::loudness_db::LoudnessSourceIdentity;

#[derive(Clone, Debug)]
pub struct MediaSourceAccess {
    credentials: Option<HttpCredentials>,
    request_auth: Option<crate::decoder::HttpRequestAuth>,
    http_policy: crate::decoder::HttpAccessPolicy,
    configured_source: bool,
}

impl Default for MediaSourceAccess {
    fn default() -> Self {
        Self::public_only()
    }
}

impl MediaSourceAccess {
    pub fn public_only() -> Self {
        Self {
            credentials: None,
            request_auth: None,
            http_policy: crate::decoder::HttpAccessPolicy::public_only(),
            configured_source: false,
        }
    }

    pub(crate) fn trusted_source(
        source_url: &str,
        credentials: Option<HttpCredentials>,
    ) -> Result<Self, String> {
        let location = crate::decoder::HttpMediaLocation::parse(source_url)
            .map_err(|error| format!("Invalid trusted media source: {error}"))?;
        if !location.url().username().is_empty()
            || location.url().password().is_some()
            || location.url().query().is_some()
            || location.url().fragment().is_some()
        {
            return Err("Invalid trusted media source URL".into());
        }
        Ok(Self {
            credentials,
            request_auth: None,
            http_policy: crate::decoder::HttpAccessPolicy::configured_source(&location),
            configured_source: true,
        })
    }

    /// Create a configured server source with opaque per-request authentication.
    /// The source URL remains credential-free; Core applies auth after policy checks.
    #[allow(
        dead_code,
        reason = "Prepared for server-qualified playback resolver wiring"
    )]
    pub(crate) fn trusted_server_source(
        source_url: &str,
        request_auth: crate::decoder::HttpRequestAuth,
    ) -> Result<Self, String> {
        let location = crate::decoder::HttpMediaLocation::parse(source_url)
            .map_err(|error| format!("Invalid trusted media source: {error}"))?;
        if !location.url().username().is_empty()
            || location.url().password().is_some()
            || location.url().query().is_some()
            || location.url().fragment().is_some()
        {
            return Err("Invalid trusted media source URL".into());
        }
        Ok(Self {
            credentials: None,
            request_auth: Some(request_auth),
            http_policy: crate::decoder::HttpAccessPolicy::configured_source(&location),
            configured_source: true,
        })
    }

    pub(crate) fn credentials(&self) -> Option<&HttpCredentials> {
        self.credentials.as_ref()
    }

    pub(crate) fn request_authentication(&self) -> Option<crate::decoder::HttpRequestAuth> {
        self.request_auth.clone().or_else(|| {
            self.credentials
                .as_ref()
                .map(crate::decoder::HttpRequestAuth::basic)
        })
    }

    pub(crate) fn http_policy(&self) -> &crate::decoder::HttpAccessPolicy {
        &self.http_policy
    }

    pub(crate) fn validate_path(&self, path: &str) -> Result<String, String> {
        if self.configured_source {
            let url = reqwest::Url::parse(path)
                .map_err(|error| format!("Invalid configured media URL: {error}"))?;
            if !matches!(url.scheme(), "http" | "https")
                || !url.username().is_empty()
                || url.password().is_some()
                || url.as_str().contains('\\')
                || url.path_segments().is_some_and(|segments| {
                    segments.into_iter().any(|segment| {
                        percent_encoding::percent_decode_str(segment).decode_utf8_lossy() == ".."
                    })
                })
            {
                return Err("Configured media URL is invalid".into());
            }
            Ok(url.to_string())
        } else {
            crate::source_policy::validate_path(path)
        }
    }

    pub(crate) fn media_location(&self, path: &str) -> Result<MediaLocation, String> {
        if crate::source_policy::looks_like_http_url(path) {
            MediaLocation::http(path).map_err(|error| format!("Invalid remote media URL: {error}"))
        } else {
            Ok(MediaLocation::local(path))
        }
    }

    /// Typed loudness-cache identity for one media path.
    ///
    /// Deliberately not namespaced by `source_key`: the core keys HTTP rows by
    /// URL and treats every HTTP row as stale, and local rows must keep their
    /// pristine path so mtime/size freshness evidence still resolves.
    pub(crate) fn loudness_identity(&self, path: &str) -> Result<LoudnessSourceIdentity, String> {
        Ok(LoudnessSourceIdentity::from_location(
            &self.media_location(path)?,
        ))
    }

    pub(crate) fn has_credentials(&self) -> bool {
        self.credentials.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_access_never_carries_credentials_by_default() {
        let access = MediaSourceAccess::public_only();
        assert!(access.credentials().is_none());
        assert!(!access.has_credentials());
    }

    #[test]
    fn trusted_access_rejects_non_http_origins() {
        assert!(MediaSourceAccess::trusted_source("file:///music", None).is_err());
        assert!(
            MediaSourceAccess::trusted_source("http://user:secret@nas.local/dav", None).is_err()
        );
    }

    #[test]
    fn configured_source_scope_is_available_without_basic_credentials() {
        let access = MediaSourceAccess::trusted_source("http://nas.local:8080/dav", None).unwrap();
        assert!(!access.has_credentials());
        assert!(
            access
                .validate_path("http://nas.local:8080/dav/music/song.flac")
                .is_ok()
        );
        assert!(format!("{access:?}").contains("ConfiguredSource"));
    }

    #[test]
    fn ephemeral_server_auth_is_opaque_and_absent_from_public_access() {
        let secret = "fixture-query-token";
        let auth = crate::decoder::HttpRequestAuth::query_parameters(vec![(
            "token".into(),
            secret.into(),
        )])
        .unwrap();
        let access =
            MediaSourceAccess::trusted_server_source("http://nas.local:8080/music/", auth).unwrap();
        assert!(access.credentials().is_none());
        assert!(access.request_authentication().is_some());
        assert!(!format!("{access:?}").contains(secret));

        let public = MediaSourceAccess::public_only();
        assert!(public.request_authentication().is_none());
        assert!(!public.has_credentials());
    }
}
