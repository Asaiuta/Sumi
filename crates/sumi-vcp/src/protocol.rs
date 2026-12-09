use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use url::{Host, Url};

pub const FRAME_LIMIT: usize = 256 * 1024;

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Grants {
    pub control: bool,
    pub replace: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    pub endpoint: String,
    pub key: String,
    pub node_name: String,
    pub tool_name: String,
    pub grants: Grants,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Disabled,
    Starting,
    Connecting,
    Registered,
    Retrying,
    Rejected,
    Failed,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum HostMessage {
    Start {
        setup: Setup,
    },
    Finished {
        call: u64,
        result: Result<Value, String>,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NodeMessage {
    Phase { phase: Phase },
    Invoke { call: u64, arguments: Value },
}

pub async fn read_frame<T: DeserializeOwned>(
    input: &mut (impl AsyncBufRead + Unpin),
    buffer: &mut Vec<u8>,
) -> Result<Option<T>> {
    // The caller owns the partial frame so a select! cancellation loses no bytes.
    loop {
        let available = input.fill_buf().await?;
        if available.is_empty() {
            ensure!(buffer.is_empty(), "Incomplete node frame");
            return Ok(None);
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let count = newline.map_or(available.len(), |index| index + 1);
        ensure!(
            buffer.len() + count <= FRAME_LIMIT,
            "Node frame exceeds its limit"
        );
        buffer.extend_from_slice(&available[..count]);
        input.consume(count);
        if newline.is_some() {
            let value =
                serde_json::from_slice(buffer).map_err(|_| anyhow!("Invalid node frame"))?;
            buffer.clear();
            return Ok(Some(value));
        }
    }
}

pub async fn write_frame(
    output: &mut (impl AsyncWrite + Unpin),
    message: &impl Serialize,
) -> Result<()> {
    let mut bytes = serde_json::to_vec(message)?;
    ensure!(bytes.len() < FRAME_LIMIT, "Node frame exceeds its limit");
    bytes.push(b'\n');
    output.write_all(&bytes).await?;
    output.flush().await?;
    Ok(())
}

pub fn validate_endpoint(endpoint: &str) -> Result<Url> {
    ensure!(endpoint.len() <= 512, "Toolbox address is too long");
    let mut url = Url::parse(endpoint).map_err(|_| anyhow!("Invalid Toolbox address"))?;
    let valid_scheme = match url.scheme() {
        "http" | "ws" => "ws",
        "https" | "wss" => "wss",
        _ => return Err(anyhow!("Use HTTP or WebSocket for the Toolbox address")),
    };
    let loopback = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(name)) => name == "localhost",
        None => return Err(anyhow!("Toolbox address requires a host")),
    };
    ensure!(
        valid_scheme == "wss" || loopback,
        "Use HTTPS or WSS for a remote Toolbox"
    );
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Toolbox address cannot contain credentials, query, or fragment"
    );
    url.set_scheme(valid_scheme)
        .map_err(|_| anyhow!("Invalid Toolbox scheme"))?;
    Ok(url)
}

pub fn validate_key(key: &str) -> Result<()> {
    // Toolbox compares the raw path token, so accept characters that arrive unchanged.
    ensure!(
        !key.is_empty()
            && key.len() <= 256
            && key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._~-!$&'()*+,;=:@".contains(&byte)),
        "VCP key must contain 1–256 URL path characters"
    );
    Ok(())
}

pub fn validate_names(node_name: &str, tool_name: &str) -> Result<()> {
    ensure!(
        !node_name.trim().is_empty()
            && node_name.chars().count() <= 48
            && !node_name.chars().any(char::is_control),
        "Invalid node name"
    );
    ensure!(
        tool_name.starts_with(crate::DEFAULT_TOOL)
            && tool_name.len() <= 60
            && tool_name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
        "Use SumiMusicController with an optional device suffix"
    );
    Ok(())
}
