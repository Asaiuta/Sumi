use crate::decoder::{HttpCredentials, MediaLocation};
use crate::loudness_db::LoudnessSourceIdentity;

/// HTTP credentials and destination trust carried as one source-open contract.
#[derive(Clone, Debug, Default)]
pub struct MediaSourceAccess {
    credentials: Option<HttpCredentials>,
}

impl MediaSourceAccess {
    pub fn public_only() -> Self {
        Self::default()
    }

    pub(crate) fn trusted_origin(
        origin: &str,
        credentials: Option<HttpCredentials>,
    ) -> Result<Self, String> {
        let parsed = reqwest::Url::parse(origin)
            .map_err(|error| format!("Invalid trusted media origin: {error}"))?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err("Invalid trusted media origin: expected an HTTP(S) URL with a host".into());
        }
        Ok(Self { credentials })
    }

    pub(crate) fn credentials(&self) -> Option<&HttpCredentials> {
        self.credentials.as_ref()
    }

    pub(crate) fn media_location(&self, path: &str) -> Result<MediaLocation, String> {
        if path.starts_with("http://") || path.starts_with("https://") {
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
        assert!(MediaSourceAccess::trusted_origin("file:///music", None).is_err());
    }
}
