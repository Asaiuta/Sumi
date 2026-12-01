//! Facts shared by NetEase song responses. Output projections decide which
//! facts are required and how they are displayed; collections are not songs.
use serde_json::Value;

pub(super) struct SongFacts<'a> {
    pub id: Option<u64>,
    pub title: Option<&'a str>,
    pub alias: Option<&'a str>,
    pub artists: Vec<ArtistCredit<'a>>,
    pub album: SongAlbum<'a>,
    pub artwork: Option<&'a str>,
    pub duration_secs: Option<f64>,
    pub quality: Option<SongQuality>,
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
        Self {
            id: value.get("id").and_then(positive_id),
            title: value.get("name").and_then(non_empty_text),
            alias: ["alia", "alias", "transNames", "tns"]
                .into_iter()
                .filter_map(|key| value.get(key))
                .find_map(|value| {
                    non_empty_text(value)
                        .or_else(|| value.as_array()?.iter().find_map(non_empty_text))
                }),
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
            let (fields, level, _) = quality.provider_fields();
            let has_audio = fields
                .into_iter()
                .any(|field| value.get(field).is_some_and(has_positive_bitrate));
            let has_level = matches_level(value.get("level"), level);
            let privilege = value.get("privilege");
            let has_privilege = PRIVILEGE_LEVELS.into_iter().any(|key| {
                matches_level(privilege.and_then(|privilege| privilege.get(key)), level)
            });
            has_audio || has_level || has_privilege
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

fn has_positive_bitrate(format: &Value) -> bool {
    ["br", "bitrate"].into_iter().any(|key| {
        format
            .get(key)
            .and_then(Value::as_u64)
            .is_some_and(|bitrate| bitrate > 0)
    })
}

fn matches_level(value: Option<&Value>, level: &str) -> bool {
    value
        .and_then(non_empty_text)
        .is_some_and(|value| value.eq_ignore_ascii_case(level))
}
