use crate::app_database::LibraryRootSourceKind;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum LibraryScanRoot {
    Local { path: String },
    WebDav { path: String, source_key: String },
}

impl LibraryScanRoot {
    pub(super) fn path(&self) -> &str {
        match self {
            Self::Local { path } | Self::WebDav { path, .. } => path,
        }
    }

    pub(super) fn source_kind(&self) -> LibraryRootSourceKind {
        match self {
            Self::Local { .. } => LibraryRootSourceKind::Local,
            Self::WebDav { .. } => LibraryRootSourceKind::WebDav,
        }
    }

    pub(super) fn source_key(&self) -> Option<&str> {
        match self {
            Self::Local { .. } => None,
            Self::WebDav { source_key, .. } => Some(source_key),
        }
    }
}

pub(crate) fn classify_library_scan_root(
    requested_path: &str,
    requested_source_key: Option<&str>,
    target_is_windows: bool,
    validate_local_path: impl FnOnce(&str) -> Result<String, String>,
) -> Result<LibraryScanRoot, String> {
    let requested_path = requested_path.trim();
    if let Some(source_key) = requested_source_key
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let source_key = crate::webdav::normalize_source_key(source_key)?;
        let path = if requested_path.is_empty() {
            "/"
        } else {
            requested_path
        };
        crate::webdav::validate_browse_path(path).map_err(|error| error.to_string())?;
        return Ok(LibraryScanRoot::WebDav {
            path: format!("/{}", path.trim_matches('/')),
            source_key,
        });
    }

    if requested_path.is_empty() {
        return Err("Library scan path is required".to_string());
    }
    if is_http_url(requested_path) {
        return Err("HTTP(S) library scan roots require a configured WebDAV source".to_string());
    }
    if target_is_windows && requested_path.starts_with('/') {
        return Err(
            "Leading-slash library scan roots require a configured WebDAV source on Windows"
                .to_string(),
        );
    }

    validate_local_path(requested_path).map(|path| LibraryScanRoot::Local { path })
}

pub(crate) fn is_http_url(value: &str) -> bool {
    value
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
        || value
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
}
