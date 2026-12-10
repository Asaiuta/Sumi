//! Pure parsing for the bounded Orpheus activation URL.

use anyhow::{Result, ensure};
use base64::Engine as _;
use serde::Deserialize;
use std::ffi::{OsStr, OsString};

const MAX_URI_BYTES: usize = 2048;
const MAX_PAYLOAD_BYTES: usize = 1536;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Intent {
    PlaySong(u64),
    OpenAlbum(u64),
    OpenPlaylist(u64),
}

/// An activation URL validated and decoded once at its ingress boundary.
/// The original URL remains available for forwarding to an existing process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActivationRequest {
    uri: String,
    intent: Option<Intent>,
}

impl ActivationRequest {
    pub(crate) fn parse(uri: String) -> Result<Self> {
        validate_uri(&uri)?;
        let intent = parse_validated_uri(&uri);
        Ok(Self { uri, intent })
    }

    pub(crate) fn uri(&self) -> &str {
        &self.uri
    }

    pub(crate) fn intent(&self) -> Option<Intent> {
        self.intent
    }
}

#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "type")]
    kind: String,
    id: serde_json::Value,
    #[serde(default)]
    cmd: String,
}

fn parse_validated_uri(uri: &str) -> Option<Intent> {
    let encoded = uri.get("orpheus://".len()..)?;
    let encoded = encoded.strip_suffix('/').unwrap_or(encoded);
    let decoded = percent_decode(encoded)?;
    let mut standard = decoded.replace('-', "+").replace('_', "/");
    let remainder = standard.len() % 4;
    if remainder == 1 {
        return None;
    }
    if remainder > 0 {
        standard.extend(std::iter::repeat_n('=', 4 - remainder));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(standard)
        .ok()?;
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return None;
    }
    let payload: Payload = serde_json::from_slice(&bytes).ok()?;
    let id = match payload.id {
        serde_json::Value::String(value) => value.parse::<u64>().ok()?,
        serde_json::Value::Number(value) => value.as_u64()?,
        _ => return None,
    };
    if id == 0 {
        return None;
    }
    match payload.kind.as_str() {
        "song" if payload.cmd == "play" => Some(Intent::PlaySong(id)),
        "album" => Some(Intent::OpenAlbum(id)),
        "playlist" => Some(Intent::OpenPlaylist(id)),
        _ => None,
    }
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = *bytes.get(index + 1)?;
            let low = *bytes.get(index + 2)?;
            decoded.push((hex(high)? << 4) | hex(low)?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

fn hex(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn activation_argument(
    arguments: impl IntoIterator<Item = OsString>,
) -> Result<Option<ActivationRequest>> {
    let mut arguments = arguments.into_iter();
    let Some(first) = arguments.next() else {
        return Ok(None);
    };
    if first != OsStr::new("--orpheus-uri") {
        return Ok(None);
    }
    let uri = arguments
        .next()
        .ok_or_else(|| anyhow::anyhow!("the Orpheus URI argument is missing"))?
        .into_string()
        .map_err(|_| anyhow::anyhow!("the Orpheus URI is not valid Unicode"))?;
    ensure!(
        arguments.next().is_none(),
        "unexpected extra arguments after the Orpheus URI"
    );
    ActivationRequest::parse(uri).map(Some)
}

fn validate_uri(uri: &str) -> Result<()> {
    ensure!(uri.len() <= MAX_URI_BYTES, "Orpheus URI is too long");
    ensure!(
        uri.get(..10)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("orpheus://")),
        "expected an Orpheus URI"
    );
    ensure!(
        !uri.chars()
            .any(|character| character.is_control() || matches!(character, '"' | '\\')),
        "Orpheus URI contains invalid characters"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ActivationRequest, Intent, activation_argument};
    use base64::Engine as _;
    use std::ffi::OsString;

    fn orpheus(payload: &str) -> String {
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload);
        format!("orpheus://{encoded}")
    }

    #[test]
    fn parses_splayer_song_album_and_playlist_links() {
        assert_eq!(
            ActivationRequest::parse(orpheus(r#"{"type":"song","id":"42","cmd":"play"}"#))
                .unwrap()
                .intent(),
            Some(Intent::PlaySong(42))
        );
        assert_eq!(
            ActivationRequest::parse(orpheus(r#"{"type":"album","id":"73"}"#))
                .unwrap()
                .intent(),
            Some(Intent::OpenAlbum(73))
        );
        assert_eq!(
            ActivationRequest::parse(orpheus(r#"{"type":"playlist","id":"105"}"#))
                .unwrap()
                .intent(),
            Some(Intent::OpenPlaylist(105))
        );
    }

    #[test]
    fn keeps_valid_unknown_actions_as_wake_only_requests() {
        let request =
            ActivationRequest::parse(orpheus(r#"{"type":"song","id":"42","cmd":"pause"}"#))
                .unwrap();
        assert_eq!(request.intent(), None);
    }

    #[test]
    fn parses_percent_escaped_url_safe_base64() {
        let uri = orpheus(r#"{"type":"playlist","id":"105"}"#);
        let path = uri.strip_prefix("orpheus://").unwrap();
        let escaped = format!("orpheus://{}", path.replacen('e', "%65", 1));
        assert_eq!(
            ActivationRequest::parse(escaped).unwrap().intent(),
            Some(Intent::OpenPlaylist(105))
        );
    }

    #[test]
    fn rejects_invalid_or_unbounded_uris_before_creating_a_request() {
        assert!(ActivationRequest::parse("https://example.com".into()).is_err());
        assert!(ActivationRequest::parse("orpheus://song\n/123".into()).is_err());
        assert!(ActivationRequest::parse(format!("orpheus://{}", "x".repeat(2048))).is_err());
        assert!(
            ActivationRequest::parse("orpheus://not-base64".into())
                .unwrap()
                .intent()
                .is_none()
        );
    }

    #[test]
    fn activation_argument_returns_the_validated_request() {
        let request =
            activation_argument(["--orpheus-uri", "orpheus://song/42"].map(OsString::from))
                .unwrap()
                .unwrap();
        assert_eq!(request.uri(), "orpheus://song/42");
        assert_eq!(request.intent(), None);
        assert!(activation_argument(["--orpheus-uri".into()]).is_err());
        assert!(
            activation_argument(
                ["--orpheus-uri", "orpheus://song/42", "extra"].map(OsString::from)
            )
            .is_err()
        );
    }
}
