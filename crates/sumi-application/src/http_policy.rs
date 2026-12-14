//! Destination primitives shared by public application HTTP transports and URL admission.
use reqwest::{
    Url,
    dns::{Addrs, Name, Resolve, Resolving},
};
use std::{net::IpAddr, sync::Arc, time::Duration};

pub(crate) fn validate_public_url(url: &Url) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("URL must use HTTP(S) without credentials".into());
    }
    let host = url
        .host_str()
        .ok_or("URL must have a host")?
        .trim_end_matches('.');
    if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
        return Err("URL must use a public address".into());
    }
    if let Ok(address) = host.trim_matches(['[', ']']).parse::<IpAddr>()
        && !public_address(address)
    {
        return Err("URL must use a public address".into());
    }
    Ok(())
}

pub(crate) async fn validate_public_destination(url: &Url) -> Result<(), String> {
    validate_public_url(url)?;
    let Some(host) = url.host_str().map(|host| host.trim_matches(['[', ']'])) else {
        return Err("URL must have a host".into());
    };
    if host.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let addresses = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::lookup_host((host, port)),
    )
    .await
    .map_err(|_| "Public destination lookup timed out".to_owned())?
    .map_err(|error| format!("Could not resolve public destination: {error}"))?;
    let mut found = false;
    for address in addresses {
        found = true;
        if !public_address(address.ip()) {
            return Err("URL must resolve only to public addresses".into());
        }
    }
    if !found {
        return Err("URL has no resolved destination address".into());
    }
    Ok(())
}

pub(crate) fn public_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("Too many HTTP redirects");
        }
        match validate_public_url(attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(error) => attempt.error(error),
        }
    })
}

pub(crate) fn blocking_builder() -> reqwest::blocking::ClientBuilder {
    reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(PublicResolver))
}

pub(crate) fn public_address(address: IpAddr) -> bool {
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
                return public_address(ip.into());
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
            if addresses.is_empty()
                || addresses
                    .iter()
                    .any(|address| !public_address(address.ip()))
            {
                return Err(
                    std::io::Error::other("Transfer destination is not a public address").into(),
                );
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

pub(crate) fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(PublicResolver))
}

/// Proxy operators are an explicit trust boundary. Validate each request's
/// public URL before sending it through a proxy; only the proxy hostname itself
/// is resolved by this resolver.
pub(crate) fn proxied_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn public_admission_rejects_literals_and_credentials() {
        for raw in [
            "http://127.1/a",
            "http://2130706433/a",
            "http://[::ffff:127.0.0.1]/a",
            "http://10.0.0.1/a",
            "http://100.64.0.1/a",
            "http://198.18.0.1/a",
            "http://192.0.2.1/a",
            "http://localhost./a",
            "http://a.LOCALHOST/a",
            "https://user:password@example.test/a",
            "file:///x",
        ] {
            assert!(
                validate_public_url(&Url::parse(raw).unwrap()).is_err(),
                "{raw}"
            );
        }
        assert!(validate_public_url(&Url::parse("https://1.1.1.1/a").unwrap()).is_ok());
    }

    #[tokio::test]
    async fn public_resolver_rejects_local_dns_without_connecting() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let client = builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let result = client
            .get(format!(
                "http://localhost:{}/",
                listener.local_addr().unwrap().port()
            ))
            .send()
            .await;
        assert!(result.is_err());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[tokio::test]
    async fn public_redirect_rejects_private_literal_before_second_request() {
        use std::error::Error as _;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let first = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let first_address = first.local_addr().unwrap();
        let second_address = target.local_addr().unwrap();
        let deadline = Duration::from_secs(2);
        let server = async {
            let (socket, _) = first.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut line = Vec::new();
            loop {
                line.clear();
                let read = socket.read_until(b'\n', &mut line).await.unwrap();
                assert!(
                    read > 0,
                    "client closed before sending complete request headers"
                );
                if line == b"\r\n" {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{second_address}/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            socket
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        };
        // Pin only the first fixture host; the redirect still uses production policy.
        let client = builder()
            .no_proxy()
            .redirect(public_redirects())
            .resolve("fixture.test", first_address)
            .timeout(deadline)
            .build()
            .unwrap();
        let request = client
            .get(format!("http://fixture.test:{}/", first_address.port()))
            .send();
        let (served, result) = tokio::join!(tokio::time::timeout(deadline, server), request);
        served.expect("fixture did not serve the redirect");
        let error = result.expect_err("redirect to loopback must be rejected");
        assert!(error.is_redirect(), "{error:?}");
        assert_eq!(
            error.source().map(ToString::to_string).as_deref(),
            Some("URL must use a public address")
        );
        assert_eq!(
            target.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
