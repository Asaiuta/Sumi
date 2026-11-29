use crate::application::AppError;
use reqwest::Url;

#[derive(Clone, Copy)]
pub(super) enum StreamProvider {
    Qq,
    Kugou,
}

impl StreamProvider {
    fn label(self) -> &'static str {
        match self {
            Self::Qq => "QQ Music",
            Self::Kugou => "Kugou",
        }
    }

    fn allows(self, host: &str) -> bool {
        match self {
            Self::Qq => domain_matches(host, "qqmusic.qq.com") || domain_matches(host, "tc.qq.com"),
            Self::Kugou => ["kugou.com", "kugou.net", "qbox.me", "kuwo.cn"]
                .iter()
                .any(|domain| domain_matches(host, domain)),
        }
    }
}

pub(super) fn secure_provider_url(raw: &str, provider: StreamProvider) -> Result<String, AppError> {
    let mut url = Url::parse(raw).map_err(|_| {
        AppError::Upstream(format!(
            "{} returned an invalid stream URL",
            provider.label()
        ))
    })?;
    if url.scheme() == "http" {
        url.set_scheme("https").map_err(|_| {
            AppError::Upstream(format!(
                "{} returned an unsafe stream URL",
                provider.label()
            ))
        })?;
    }
    let host = normalized_host(&url);
    if !secure_https(&url) || !provider.allows(&host) {
        return Err(AppError::Upstream(format!(
            "{} returned an unsupported stream destination",
            provider.label()
        )));
    }
    Ok(url.into())
}

pub(crate) fn validate_stream_cdn_url(url: &Url) -> Result<(), String> {
    let host = normalized_host(url);
    let allowed = domain_matches(&host, "music.126.net")
        || [
            "qqmusic.qq.com",
            "tc.qq.com",
            "kugou.com",
            "kugou.net",
            "qbox.me",
            "kuwo.cn",
        ]
        .iter()
        .any(|domain| domain_matches(&host, domain));
    if !secure_https(url) || !allowed {
        return Err(format!(
            "Online audio CDN destination is not supported: {host}"
        ));
    }
    Ok(())
}

fn secure_https(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
}

fn normalized_host(url: &Url) -> String {
    url.host_str()
        .unwrap_or_default()
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

fn domain_matches(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}
