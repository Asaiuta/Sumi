//! Destination policy for application-owned transfers, separate from decoder I/O.
use reqwest::{
    dns::{Addrs, Name, Resolve, Resolving},
    Url,
};
use std::{net::IpAddr, sync::Arc, time::Duration};

pub(crate) fn validate_url(url: &Url) -> Result<(), String> {
    let host = url
        .host_str()
        .unwrap_or_default()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
        || !host.ends_with(".music.126.net")
    {
        return Err(format!("下载地址不受支持：{host}"));
    }
    Ok(())
}

fn public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_broadcast()
                && !ip.is_documentation()
                && !ip.is_multicast()
                && !ip.is_unspecified()
                && a != 0
                && a < 224
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 192 && b == 0)
                && !(a == 198 && (b == 18 || b == 19))
        }
        IpAddr::V6(ip) => {
            if let Some(ip) = ip.to_ipv4() {
                return public(ip.into());
            }
            let segments = ip.segments();
            !ip.is_loopback()
                && !ip.is_unspecified()
                && !ip.is_multicast()
                && (segments[0] & 0xe000) == 0x2000
                && !(segments[0] == 0x2001 && matches!(segments[1], 0 | 2 | 0xdb8))
        }
    }
}

struct PublicResolver;
impl Resolve for PublicResolver {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let addresses: Vec<_> = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            if addresses.is_empty() || addresses.iter().any(|address| !public(address.ip())) {
                return Err(
                    std::io::Error::other("Download destination is not a public address").into(),
                );
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

pub(crate) fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        // The checked resolver must resolve the actual destination, not a proxy.
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .dns_resolver(Arc::new(PublicResolver))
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
    use super::{public, validate_url};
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
