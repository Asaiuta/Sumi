use crate::http_policy;
pub(super) use http_policy::builder;
use reqwest::Url;
use std::sync::OnceLock;

pub(super) fn host(url: &Url) -> String {
    url.host_str()
        .unwrap_or_default()
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

pub(super) fn https(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
}

pub(super) fn validate_stream_cdn_url(url: &Url) -> Result<(), String> {
    super::catalog::stream::url_policy::validate_stream_cdn_url(url)
}

pub(super) fn validate_remote_artwork(url: &Url) -> Result<(), String> {
    http_policy::validate_public_url(url)
}

pub(super) fn remote_artwork_client() -> Result<reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(12))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|error| format!("Create artwork client: {error}"))
        })
        .clone()
}

pub(super) fn validate_upload_lbs(url: &Url) -> Result<(), String> {
    let host = host(url);
    if !https(url) || host != "wanproxy.127.net" {
        return Err(format!("Upload lookup destination is not allowed: {host}"));
    }
    Ok(())
}

pub(super) fn validate_upload_body(url: &Url) -> Result<(), String> {
    let host = host(url);
    if !https(url)
        || !host.ends_with(".127.net")
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(format!("Upload destination is not allowed: {host}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{validate_remote_artwork, validate_upload_body, validate_upload_lbs};
    use reqwest::Url;

    #[test]
    fn upload_hosts_are_scoped_by_purpose() {
        assert!(validate_upload_lbs(&Url::parse("https://wanproxy.127.net/lbs").unwrap()).is_ok());
        assert!(validate_upload_lbs(&Url::parse("https://upload.127.net/lbs").unwrap()).is_err());
        assert!(validate_upload_lbs(&Url::parse("http://wanproxy.127.net/lbs").unwrap()).is_err());
        for allowed in ["https://nosup-hz1.127.net/", "https://NOSUP-HZ1.127.NET./"] {
            assert!(validate_upload_body(&Url::parse(allowed).unwrap()).is_ok());
        }
        for denied in [
            "https://127.net/",
            "https://evil127.net/",
            "https://127.net.evil.com/",
            "http://nosup-hz1.127.net/",
            "https://nosup-hz1.127.net:444/",
            "https://nosup-hz1.127.net/?token=secret",
        ] {
            assert!(
                validate_upload_body(&Url::parse(denied).unwrap()).is_err(),
                "{denied}"
            );
        }
    }

    #[test]
    fn remote_artwork_requires_http_and_rejects_private_ip_literals() {
        for allowed in [
            "http://covers.example.test/artwork.jpg",
            "https://covers.example.test/artwork.jpg",
            "https://1.1.1.1/artwork.jpg",
        ] {
            assert!(
                validate_remote_artwork(&Url::parse(allowed).unwrap()).is_ok(),
                "{allowed}"
            );
        }
        for denied in [
            "file:///artwork.jpg",
            "https://user:secret@covers.example.test/artwork.jpg",
            "http://127.0.0.1/artwork.jpg",
            "https://[::1]/artwork.jpg",
        ] {
            assert!(
                validate_remote_artwork(&Url::parse(denied).unwrap()).is_err(),
                "{denied}"
            );
        }
    }
}

pub(super) fn cdn_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("Too many download redirects");
        }
        match validate_stream_cdn_url(attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(error) => attempt.error(error),
        }
    })
}
