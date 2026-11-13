//! Provider-qualified identity of an online track.
//!
//! The canonical text form is `<provider>:<id>` (`ncm:123`, `qq:001qvvgF38HVc4`,
//! `kugou:<32 lowercase hex>`). It is the serde form, the persisted lyric-offset
//! key, and the concatenation of the `provider` and `track_id` source columns.
use std::{fmt, str::FromStr};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackId {
    Ncm(u64),
    /// `songmid`: 14 case-sensitive ASCII alphanumerics.
    Qq([u8; 14]),
    /// Base file hash (MD5), stored as bytes.
    Kugou([u8; 16]),
}

impl TrackId {
    pub const PROVIDERS: [&'static str; 3] = ["ncm", "qq", "kugou"];

    pub fn provider(self) -> &'static str {
        match self {
            Self::Ncm(_) => "ncm",
            Self::Qq(_) => "qq",
            Self::Kugou(_) => "kugou",
        }
    }

    pub fn ncm(self) -> Option<u64> {
        match self {
            Self::Ncm(id) => Some(id),
            _ => None,
        }
    }

    /// Provider-local id, as used in cache file names and the source table.
    pub fn local(self) -> String {
        let mut text = String::new();
        let _ = self.write_local(&mut text);
        text
    }

    pub fn from_parts(provider: &str, id: &str) -> Option<Self> {
        match provider {
            "ncm" => id
                .bytes()
                .all(|digit| digit.is_ascii_digit())
                .then(|| id.parse().ok())
                .flatten()
                .filter(|id| *id > 0)
                .map(Self::Ncm),
            "qq" => {
                let mid: [u8; 14] = id.as_bytes().try_into().ok()?;
                mid.iter()
                    .all(u8::is_ascii_alphanumeric)
                    .then_some(Self::Qq(mid))
            }
            "kugou" => {
                let text: &[u8; 32] = id.as_bytes().try_into().ok()?;
                let mut hash = [0; 16];
                for (index, byte) in hash.iter_mut().enumerate() {
                    *byte = (hex(text[index * 2])? << 4) | hex(text[index * 2 + 1])?;
                }
                Some(Self::Kugou(hash))
            }
            _ => None,
        }
    }

    fn write_local(self, out: &mut impl fmt::Write) -> fmt::Result {
        match self {
            Self::Ncm(id) => write!(out, "{id}"),
            Self::Qq(mid) => out.write_str(std::str::from_utf8(&mid).unwrap_or_default()),
            Self::Kugou(hash) => hash.iter().try_for_each(|byte| write!(out, "{byte:02x}")),
        }
    }
}

fn hex(digit: u8) -> Option<u8> {
    (digit as char).to_digit(16).map(|value| value as u8)
}

impl fmt::Display for TrackId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:", self.provider())?;
        self.write_local(f)
    }
}

impl fmt::Debug for TrackId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for TrackId {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.split_once(':')
            .and_then(|(provider, id)| Self::from_parts(provider, id))
            .ok_or_else(|| format!("Invalid online track id '{text}'"))
    }
}

impl serde::Serialize for TrackId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for TrackId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

impl rusqlite::types::FromSql for TrackId {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        value
            .as_str()?
            .parse()
            .map_err(|error: String| rusqlite::types::FromSqlError::Other(error.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_text_round_trips_and_normalizes_case_only_for_hashes() {
        for text in [
            "ncm:123",
            "qq:001qvvgF38HVc4",
            "kugou:98eb07ad8eaf74bf56dece55518ad63e",
        ] {
            let id: TrackId = text.parse().unwrap();
            assert_eq!(id.to_string(), text);
            assert_eq!(format!("{}:{}", id.provider(), id.local()), text);
            assert_eq!(
                serde_json::to_value(id).unwrap(),
                serde_json::Value::from(text)
            );
            assert_eq!(serde_json::from_value::<TrackId>(text.into()).unwrap(), id);
        }
        assert_eq!(
            "kugou:98EB07AD8EAF74BF56DECE55518AD63E".parse::<TrackId>(),
            "kugou:98eb07ad8eaf74bf56dece55518ad63e".parse()
        );
        assert_ne!(
            "qq:001qvvgF38HVc4".parse::<TrackId>(),
            "qq:001QVVGF38HVC4".parse()
        );
        assert_eq!("ncm:7".parse(), Ok(TrackId::Ncm(7)));
        assert_eq!(std::mem::size_of::<TrackId>(), 24);
    }

    #[test]
    fn malformed_ids_are_rejected() {
        for text in [
            "",
            "123",
            "ncm:",
            "ncm:0",
            "ncm:-1",
            "ncm:+1",
            "ncm:1.5",
            "qq:001qvvgF38HVc",
            "qq:001qvvgF38HVc4x",
            "qq:001qvvgF38HV_4",
            "kugou:98eb07ad8eaf74bf56dece55518ad63",
            "kugou:98eb07ad8eaf74bf56dece55518ad63g",
            "kugou:",
            "local:1",
        ] {
            assert!(text.parse::<TrackId>().is_err(), "{text}");
        }
        assert!(serde_json::from_value::<TrackId>(42.into()).is_err());
    }
}
