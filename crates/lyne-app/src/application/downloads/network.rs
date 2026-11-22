//! Destination policy for application-owned transfers, separate from decoder I/O.
use super::super::transfer_client;
use reqwest::Url;

pub(crate) fn validate_url(url: &Url) -> Result<(), String> {
    let host = transfer_client::host(url);
    if !transfer_client::https(url) || !host.ends_with(".music.126.net") {
        return Err(format!("下载地址不受支持：{host}"));
    }
    Ok(())
}

pub(crate) fn client() -> Result<reqwest::Client, String> {
    transfer_client::builder()
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("Too many download redirects");
            }
            match validate_url(attempt.url()) {
                Ok(()) => attempt.follow(),
                Err(error) => attempt.error(error),
            }
        }))
        .build()
        .map_err(|error| format!("Create download client: {error}"))
}

#[cfg(test)]
mod tests {
    use super::{transfer_client::public, validate_url};
    #[test]
    fn every_hop_requires_https_label_boundary_and_public_connection_address() {
        for url in [
            "https://m701.music.126.net/a",
            "https://P1.MUSIC.126.NET./cover",
        ] {
            assert!(validate_url(&url.parse().unwrap()).is_ok());
        }
        for url in [
            "http://m701.music.126.net/a",
            "https://music.126.net.evil.test/a",
            "https://badmusic.126.net/a",
            "https://u:p@m701.music.126.net/a",
            "https://m701.music.126.net:444/a",
            "https://127.0.0.1/a",
        ] {
            assert!(validate_url(&url.parse().unwrap()).is_err(), "{url}");
        }
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "100.64.0.1",
            "169.254.1.1",
            "192.0.2.1",
            "198.18.0.1",
            "224.0.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "fc00::1",
            "fe80::1",
            "2001:db8::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        assert!(public("1.1.1.1".parse().unwrap()));
        assert!(public("2606:4700:4700::1111".parse().unwrap()));
    }
}
