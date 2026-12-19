use super::{AppError, AppServices, jobs::Ticket};
use crate::http_policy;
use reqwest::{Client, Proxy, Url, blocking::Client as BlockingClient};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};

const PROXY_TEST_URL: &str = "https://www.baidu.com";
const PROXY_TEST_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyProtocol {
    #[default]
    Off,
    Http,
    Https,
    Socks5,
}

impl ProxyProtocol {
    const fn scheme(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Http => Some("http"),
            Self::Https => Some("https"),
            Self::Socks5 => Some("socks5"),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NetworkSettings {
    pub proxy_protocol: ProxyProtocol,
    pub proxy_host: String,
    pub proxy_port: u16,
    pub netease_real_ip: bool,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            proxy_protocol: ProxyProtocol::Off,
            proxy_host: "127.0.0.1".into(),
            proxy_port: 7890,
            netease_real_ip: false,
        }
    }
}

impl NetworkSettings {
    pub fn validate(&self) -> Result<(), AppError> {
        self.proxy_url().map(|_| ())
    }

    fn proxy_url(&self) -> Result<Option<String>, AppError> {
        let Some(scheme) = self.proxy_protocol.scheme() else {
            return Ok(None);
        };
        let host = self.proxy_host.trim();
        if host.is_empty() || self.proxy_port == 0 {
            return Err(AppError::InvalidInput(
                "Proxy host and port are required".into(),
            ));
        }
        let authority = if host.parse::<std::net::Ipv6Addr>().is_ok() {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        let value = format!("{scheme}://{authority}:{}", self.proxy_port);
        let url = Url::parse(&value)
            .map_err(|_| AppError::InvalidInput("Invalid proxy address".into()))?;
        if !url.username().is_empty()
            || url.password().is_some()
            || !matches!(url.path(), "" | "/")
            || url.query().is_some()
            || url.fragment().is_some()
            || url.host_str().is_none()
        {
            return Err(AppError::InvalidInput(
                "Proxy address must be a hostname or IP literal without credentials or a path"
                    .into(),
            ));
        }
        Ok(Some(value))
    }
}

pub(crate) struct NetworkHttpClients {
    pub provider: Client,
    /// Authenticated provider login/exchange client (no automatic redirects so
    /// cookies and redirect locations are strictly host-validated per hop).
    pub provider_auth: Client,
    /// Signed Last.fm requests never follow redirects, preventing a signature
    /// or session key from being replayed to another origin.
    pub lastfm: Client,
    pub download: Client,
    pub upload: Client,
    pub artwork: Client,
    pub motion: Client,
    pub ncm: Client,
    pub audio_cache: BlockingClient,
    pub updater: BlockingClient,
}

impl NetworkHttpClients {
    pub(crate) fn build(settings: &NetworkSettings) -> Result<Self, AppError> {
        settings.validate()?;

        let provider = build_provider_client(settings)?;
        let provider_auth = with_proxy(public_client_builder(settings), settings)?
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|error| AppError::Failed(format!("Create provider-auth client: {error}")))?;
        let download = with_proxy(public_client_builder(settings), settings)?
            .redirect(super::transfer_client::cdn_redirects())
            .build()
            .map_err(|error| AppError::Failed(format!("Create download client: {error}")))?;
        let upload = with_proxy(public_client_builder(settings), settings)?
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| AppError::Failed(format!("Create upload client: {error}")))?;
        let artwork = with_proxy(public_client_builder(settings), settings)?
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|error| AppError::Failed(format!("Create artwork client: {error}")))?;
        let motion = with_proxy(public_client_builder(settings), settings)?
            .redirect(super::assets::motion::apple::redirect_policy())
            .build()
            .map_err(|error| AppError::Failed(format!("Create motion-artwork client: {error}")))?;
        let ncm = with_proxy(Client::builder(), settings)?
            .redirect(sumi_ncm_api::ncm_redirect_policy())
            .build()
            .map_err(|error| AppError::Failed(format!("Create NCM client: {error}")))?;
        let lastfm = with_proxy(public_client_builder(settings), settings)?
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|error| AppError::Failed(format!("Create Last.fm client: {error}")))?;
        let audio_cache = with_blocking_proxy(blocking_stream_builder(settings), settings)?
            .redirect(super::transfer_client::cdn_redirects())
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|error| AppError::Failed(format!("Create audio-cache client: {error}")))?;
        let updater_builder = if settings.proxy_protocol == ProxyProtocol::Off {
            http_policy::blocking_builder()
        } else {
            BlockingClient::builder().connect_timeout(Duration::from_secs(5))
        };
        let updater = with_blocking_proxy(updater_builder, settings)?
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| AppError::Failed(format!("Create update client: {error}")))?;

        Ok(Self {
            provider,
            provider_auth,
            lastfm,
            download,
            upload,
            artwork,
            motion,
            ncm,
            audio_cache,
            updater,
        })
    }
}

fn build_provider_client(settings: &NetworkSettings) -> Result<Client, AppError> {
    with_proxy(public_client_builder(settings), settings)?
        .redirect(http_policy::public_redirects())
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|error| AppError::Failed(format!("Create provider client: {error}")))
}

fn public_client_builder(settings: &NetworkSettings) -> reqwest::ClientBuilder {
    if settings.proxy_protocol == ProxyProtocol::Off {
        http_policy::builder()
    } else {
        http_policy::proxied_builder()
    }
}

fn blocking_stream_builder(settings: &NetworkSettings) -> reqwest::blocking::ClientBuilder {
    if settings.proxy_protocol == ProxyProtocol::Off {
        http_policy::blocking_builder()
    } else {
        BlockingClient::builder()
            .connect_timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
    }
}

fn with_proxy(
    builder: reqwest::ClientBuilder,
    settings: &NetworkSettings,
) -> Result<reqwest::ClientBuilder, AppError> {
    match settings.proxy_url()? {
        Some(url) => Ok(builder.proxy(Proxy::all(url).map_err(|error| {
            AppError::InvalidInput(format!("Invalid proxy configuration: {error}"))
        })?)),
        None => Ok(builder.no_proxy()),
    }
}

fn with_blocking_proxy(
    builder: reqwest::blocking::ClientBuilder,
    settings: &NetworkSettings,
) -> Result<reqwest::blocking::ClientBuilder, AppError> {
    match settings.proxy_url()? {
        Some(url) => Ok(builder.proxy(Proxy::all(url).map_err(|error| {
            AppError::InvalidInput(format!("Invalid proxy configuration: {error}"))
        })?)),
        None => Ok(builder.no_proxy()),
    }
}

#[derive(Clone)]
pub struct NetworkService(AppServices);

impl NetworkService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn settings(&self) -> Result<Ticket<NetworkSettings>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state
            .control
            .submit(move || Ok(owned.network.settings.get()))
    }

    pub fn save_settings(
        &self,
        settings: NetworkSettings,
    ) -> Result<Ticket<NetworkSettings>, AppError> {
        settings.validate()?;
        let prepared = Arc::new(NetworkHttpClients::build(&settings)?);
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let saved = owned
                .network
                .settings
                .change(
                    |current| {
                        *current = settings;
                        Ok(())
                    },
                    |settings| {
                        owned.network.clients.store(Arc::clone(&prepared));
                        owned
                            .online
                            .ncm_client
                            .set_http_client(prepared.ncm.clone());
                        owned
                            .online
                            .ncm_client
                            .set_real_ip_enabled(settings.netease_real_ip);
                        owned
                            .online
                            .ncm_audio_cache
                            .set_client(prepared.audio_cache.clone());
                    },
                )
                .map_err(AppError::Failed)?;
            owned.changes.publish(&[super::changes::Domain::Providers]);
            Ok(saved)
        })
    }

    pub fn test_proxy(&self, settings: NetworkSettings) -> Result<Ticket<()>, AppError> {
        let Some(proxy_url) = settings.proxy_url()? else {
            return Err(AppError::InvalidInput(
                "Enable a proxy before testing it".into(),
            ));
        };
        let client = BlockingClient::builder()
            .no_proxy()
            .proxy(Proxy::all(proxy_url).map_err(|error| {
                AppError::InvalidInput(format!("Invalid proxy configuration: {error}"))
            })?)
            .timeout(PROXY_TEST_TIMEOUT)
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| AppError::Failed(format!("Create proxy test client: {error}")))?;
        let state = self.0.state()?;
        state.online.jobs.spawn_blocking(move |cancel| {
            cancel.check()?;
            client
                .get(PROXY_TEST_URL)
                .send()
                .and_then(reqwest::blocking::Response::error_for_status)
                .map(|_| ())
                .map_err(|error| AppError::Upstream(format!("Proxy test failed: {error}")))
        })
    }

    pub fn updater_client(&self) -> Result<BlockingClient, AppError> {
        Ok(self.0.state()?.network.clients.load().updater.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::{NetworkHttpClients, NetworkSettings, ProxyProtocol, build_provider_client};
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    #[test]
    fn network_settings_validate_manual_proxy_authority_and_defaults() {
        assert_eq!(
            NetworkSettings::default().proxy_protocol,
            ProxyProtocol::Off
        );
        assert!(!NetworkSettings::default().netease_real_ip);

        for host in ["proxy.example.test", "127.0.0.1", "::1", "[::1]"] {
            let settings = NetworkSettings {
                proxy_protocol: ProxyProtocol::Socks5,
                proxy_host: host.into(),
                proxy_port: 7890,
                netease_real_ip: false,
            };
            assert!(settings.validate().is_ok(), "{host}");
            assert!(NetworkHttpClients::build(&settings).is_ok(), "{host}");
        }

        for host in ["", "proxy.example.test/path", "user@proxy.example.test"] {
            let settings = NetworkSettings {
                proxy_protocol: ProxyProtocol::Http,
                proxy_host: host.into(),
                proxy_port: 7890,
                netease_real_ip: false,
            };
            assert!(settings.validate().is_err(), "{host}");
        }
        let missing_port = NetworkSettings {
            proxy_protocol: ProxyProtocol::Http,
            proxy_host: "proxy.example.test".into(),
            proxy_port: 0,
            netease_real_ip: false,
        };
        assert!(missing_port.validate().is_err());
    }

    #[test]
    fn proxy_address_supports_localhost_aliases() {
        let settings = NetworkSettings {
            proxy_protocol: ProxyProtocol::Http,
            proxy_host: "localhost".into(),
            proxy_port: 3128,
            netease_real_ip: false,
        };
        assert!(settings.validate().is_ok());
        assert!(NetworkHttpClients::build(&settings).is_ok());
    }

    #[test]
    fn network_settings_round_trip_through_the_settings_store() {
        let path = std::env::temp_dir().join(format!(
            "sumi-network-settings-{}.json",
            rand::random::<u64>()
        ));
        let store =
            super::super::settings_file::SettingsFile::<NetworkSettings>::load(path.clone());
        let settings = NetworkSettings {
            proxy_protocol: ProxyProtocol::Socks5,
            proxy_host: "localhost".into(),
            proxy_port: 1080,
            netease_real_ip: true,
        };
        store
            .change(
                |current| {
                    *current = settings.clone();
                    Ok(())
                },
                |_| {},
            )
            .unwrap();

        assert_eq!(
            super::super::settings_file::SettingsFile::<NetworkSettings>::load(path.clone()).get(),
            settings
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn manual_http_proxy_receives_absolute_target_without_local_origin_dns() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let proxy = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            reader.read_line(&mut request_line).unwrap();
            let mut header = String::new();
            loop {
                header.clear();
                reader.read_line(&mut header).unwrap();
                if header == "\r\n" || header.is_empty() {
                    break;
                }
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .unwrap();
            request_line
        });
        let settings = NetworkSettings {
            proxy_protocol: ProxyProtocol::Http,
            proxy_host: address.ip().to_string(),
            proxy_port: address.port(),
            netease_real_ip: false,
        };
        let client = build_provider_client(&settings).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let response = runtime.block_on(async {
            client
                .get("http://does-not-resolve.invalid/probe")
                .send()
                .await
        });
        let response = response.unwrap();

        assert!(response.status().is_success());
        assert_eq!(
            proxy.join().unwrap().trim_end(),
            "GET http://does-not-resolve.invalid/probe HTTP/1.1"
        );
        drop(runtime);
    }

    #[test]
    fn direct_upload_client_rejects_private_targets_before_connecting() {
        let clients = NetworkHttpClients::build(&NetworkSettings::default()).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = runtime.block_on(clients.upload.post("http://127.0.0.1:9/upload").send());
        assert!(result.is_err());
        drop(runtime);
    }
}
