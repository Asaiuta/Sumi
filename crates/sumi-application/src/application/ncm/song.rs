//! Facts shared by NetEase song responses. Output projections decide which
//! facts are required and how they are displayed; collections are not songs.
use serde_json::Value;

pub(super) struct SongFacts<'a> {
    pub id: Option<u64>,
    pub title: Option<&'a str>,
    pub alias: Option<&'a str>,
    pub list_subtitle: Option<&'a str>,
    pub artists: Vec<ArtistCredit<'a>>,
    pub album: SongAlbum<'a>,
    pub artwork: Option<&'a str>,
    pub duration_secs: Option<f64>,
    pub quality: Option<SongQuality>,
    pub list_quality: Option<&'static str>,
}

pub(super) struct ArtistCredit<'a> {
    pub id: Option<u64>,
    pub name: &'a str,
}

pub(super) struct SongAlbum<'a> {
    pub id: Option<u64>,
    pub name: Option<&'a str>,
}

impl<'a> SongFacts<'a> {
    pub fn read(value: &'a Value) -> Self {
        let albums = [value.get("al"), value.get("album")];
        let list_subtitle = song_alias(value, &["alia", "alias"]);
        Self {
            id: value.get("id").and_then(positive_id),
            title: value.get("name").and_then(non_empty_text),
            alias: list_subtitle.or_else(|| song_alias(value, &["transNames", "tns"])),
            list_subtitle,
            artists: song_artists(value),
            album: SongAlbum {
                id: albums
                    .iter()
                    .flatten()
                    .find_map(|album| album.get("id").and_then(positive_id)),
                name: albums
                    .iter()
                    .flatten()
                    .find_map(|album| album.get("name").and_then(non_empty_text))
                    .or_else(|| value.get("album").and_then(non_empty_text)),
            },
            artwork: albums
                .iter()
                .flatten()
                .find_map(|album| artwork(album))
                .or_else(|| artwork(value)),
            duration_secs: ["dt", "duration"].into_iter().find_map(|key| {
                value
                    .get(key)?
                    .as_f64()
                    .filter(|millis| millis.is_finite() && *millis >= 0.0)
                    .map(|millis| millis / 1000.0)
            }),
            quality: SongQuality::read(value),
            list_quality: SongQuality::for_list(value),
        }
    }

    pub fn artist_names(&self, separator: &str) -> Option<String> {
        (!self.artists.is_empty()).then(|| {
            self.artists
                .iter()
                .map(|artist| artist.name)
                .collect::<Vec<_>>()
                .join(separator)
        })
    }
}

fn song_alias<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .filter_map(|key| value.get(*key))
        .find_map(|value| {
            non_empty_text(value).or_else(|| value.as_array()?.iter().find_map(non_empty_text))
        })
}

fn positive_id(value: &Value) -> Option<u64> {
    value.as_u64().filter(|id| *id > 0)
}

fn non_empty_text(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn song_artists(value: &Value) -> Vec<ArtistCredit<'_>> {
    for key in ["ar", "artists"] {
        let artists: Vec<_> = value
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(artist_credit)
            .collect();
        if !artists.is_empty() {
            return artists;
        }
    }
    value
        .get("artist")
        .and_then(artist_credit)
        .into_iter()
        .collect()
}

fn artist_credit(value: &Value) -> Option<ArtistCredit<'_>> {
    Some(ArtistCredit {
        id: value.get("id").and_then(positive_id),
        name: value.get("name").and_then(non_empty_text)?,
    })
}

fn artwork(value: &Value) -> Option<&str> {
    [
        "picUrl",
        "coverUrl",
        "coverImgUrl",
        "blurPicUrl",
        "cover",
        "imgurl",
        "img1v1Url",
    ]
    .into_iter()
    .find_map(|key| value.get(key).and_then(non_empty_text))
}

/// Advertised quality is evidence about the song, not download authorization
/// or the quality of a URL that has already been resolved.
#[derive(Clone, Copy)]
pub(super) enum SongQuality {
    Master,
    Dolby,
    Spatial,
    Surround,
    HiRes,
    Lossless,
    High,
    Medium,
    Low,
}

impl SongQuality {
    fn for_list(value: &Value) -> Option<&'static str> {
        [
            Self::HiRes,
            Self::Lossless,
            Self::High,
            Self::Medium,
            Self::Low,
        ]
        .into_iter()
        .find_map(|quality| {
            let bitrate = quality.bitrate(value)?;
            Some(match quality {
                Self::HiRes | Self::Lossless => quality.label(),
                _ if bitrate >= 320_000 => "HQ",
                _ if bitrate >= 192_000 => "SQ",
                _ => "LQ",
            })
        })
    }

    fn read(value: &Value) -> Option<Self> {
        const PRIVILEGE_LEVELS: [&str; 6] = [
            "playMaxBrLevel",
            "downloadMaxBrLevel",
            "maxBrLevel",
            "flLevel",
            "dlLevel",
            "plLevel",
        ];
        [
            Self::Master,
            Self::Dolby,
            Self::Spatial,
            Self::Surround,
            Self::HiRes,
            Self::Lossless,
            Self::High,
            Self::Medium,
            Self::Low,
        ]
        .into_iter()
        .find(|quality| {
            let (_, level, _) = quality.provider_fields();
            let has_level = matches_level(value.get("level"), level);
            let privilege = value.get("privilege");
            let has_privilege = PRIVILEGE_LEVELS.into_iter().any(|key| {
                matches_level(privilege.and_then(|privilege| privilege.get(key)), level)
            });
            quality.bitrate(value).is_some() || has_level || has_privilege
        })
    }

    fn bitrate(self, value: &Value) -> Option<u64> {
        self.provider_fields()
            .0
            .into_iter()
            .filter_map(|field| value.get(field))
            .find_map(|format| {
                ["br", "bitrate"].into_iter().find_map(|key| {
                    format
                        .get(key)
                        .and_then(Value::as_u64)
                        .filter(|bitrate| *bitrate > 0)
                })
            })
    }

    pub fn label(self) -> &'static str {
        self.provider_fields().2
    }

    fn provider_fields(self) -> ([&'static str; 2], &'static str, &'static str) {
        match self {
            Self::Master => (["jm", "jmMusic"], "jymaster", "Master"),
            Self::Dolby => (["db", "dbMusic"], "dolby", "Dolby"),
            Self::Spatial => (["sk", "skMusic"], "sky", "Spatial"),
            Self::Surround => (["je", "jeMusic"], "jyeffect", "Surround"),
            Self::HiRes => (["hr", "hrMusic"], "hires", "Hi-Res"),
            Self::Lossless => (["sq", "sqMusic"], "lossless", "Lossless"),
            Self::High => (["h", "hMusic"], "exhigh", "HQ"),
            Self::Medium => (["m", "mMusic"], "higher", "MQ"),
            Self::Low => (["l", "lMusic"], "standard", "LQ"),
        }
    }
}

fn matches_level(value: Option<&Value>, level: &str) -> bool {
    value
        .and_then(non_empty_text)
        .is_some_and(|value| value.eq_ignore_ascii_case(level))
}
