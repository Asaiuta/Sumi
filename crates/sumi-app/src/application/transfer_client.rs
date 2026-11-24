use reqwest::{
    dns::{Addrs, Name, Resolve, Resolving},
    Url,
};
use std::{net::IpAddr, sync::Arc, time::Duration};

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

pub(super) fn public(address: IpAddr) -> bool {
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
                    std::io::Error::other("Transfer destination is not a public address").into(),
                );
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

pub(super) fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .dns_resolver(Arc::new(PublicResolver))
}

#[cfg(test)]
mod tests {
    use super::{validate_upload_body, validate_upload_lbs};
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
}
